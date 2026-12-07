//! Per-map aura state, extracted from [`MapState`](super::MapState).
//!
//! The applied-aura book plus the two aura-adjacent tables — each unit's `UNIT_FIELD_AURASTATE`
//! bits and the equip-spell auras each player carries from worn gear — grouped into one owned
//! sub-struct. Pure data grouping; the aura application/removal handlers and the aura-heartbeat tick
//! stay on `MapState`. Byte-identical — the fields and their docs move verbatim. Field-grouping is
//! layout-only, so the very hot per-tick aura reads (`self.aura.book.of(guid)` etc.) keep the same
//! access cost (a local world-tick p50/p99 profiling checkpoint is owed on the spell core; it cannot
//! run headless).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::spell_math::{SimilarAuraHolder, base_resistance_flat};
use super::{
    Instant, MapState, ScriptCtx, SpellMiss, all_amounts, base_resistance_pct, continent,
    crit_percent_versus, curse_of_idiocy_capped, damage_school_immune, healing_taken_mult_from,
    is_stealth_state_of, masked_amounts, percent_mult_product, register_scripted_locations,
    resistance_chain, school_mask_immune, similar_existing_stronger, spell_crit_amount_modded,
    stat_amounts, stat_chain, stealth_strength_of, to_f32_count, to_f32_mod, total_pct_product,
    unregister_scripted_locations, wyvern_sting_dot,
};
use crate::auras::{self, AuraBook};
use crate::entities::{self, Entity};
use crate::outdoor_pvp;
use crate::scripts::{self, PeriodicTriggerAction};
use crate::spells;
use crate::update;

/// `MECHANIC_POLYMORPH` — the mechanic every sheep/pig/turtle/cow carries.
/// upstream: classic/src/game/Spells/SpellDefines.h `MECHANIC_POLYMORPH` (17)
const MECHANIC_POLYMORPH: u32 = 17;

/// "Polymorph Heal Effect": the hidden 1 s periodic heal a polymorphed unit carries for as long as
/// the polymorph holds, healing it for a tenth of its maximum health per tick. Carried as a
/// spell-specific boost of the polymorph aura, not as one of its effects.
/// upstream: classic/src/game/Spells/SpellAuras.cpp
/// `SpellAuraHolder::HandleSpellSpecificBoosts` (:5621-5622)
const POLYMORPH_HEAL: u32 = 12_939;

/// A map's aura state.
#[derive(Default)]
pub(crate) struct AuraState {
    /// Applied auras for every unit on the map.
    pub(crate) book: AuraBook,
    /// Each unit's diminishing-returns counters: how recently — and how often — each crowd-control
    /// group has landed on it, and therefore how much of the next application survives. Written by
    /// the aura-application path and read one cast ahead of it.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::m_Diminishing` (:2613)
    pub(crate) diminishing: auras::DiminishingTable,
    /// Each unit's `UNIT_FIELD_AURASTATE` bits (Revenge's defense window lives here). Fast (non-
    /// `SipHash`) hasher: read per aura-state condition check every tick, a hot `SipHash` site.
    pub(crate) states: HashMap<ObjectGuid, u32, foldhash::fast::RandomState>,
    /// The equip-spell auras (`ITEM_SPELLTRIGGER_ON_EQUIP`) and enchant auras each player currently
    /// carries from worn gear, as `(source item, spell)` — keyed by the ITEM as well as the spell so
    /// two items granting the same spell each hold their own aura, and taking one off removes only
    /// its own. upstream: the item-linked auras tracked by `Player::ApplyItemEquipSpell` /
    /// `Player::ApplyEnchantment`, removed through `RemoveAurasDueToItemSpell`.
    pub(crate) equip: HashMap<ObjectGuid, HashSet<(ObjectGuid, u32)>, foldhash::fast::RandomState>,
    /// Stateful `ItemSet.dbc` membership and threshold spells per player. Unlike [`Self::equip`],
    /// these have no source item, and broken items remain counted.
    /// upstream: classic/src/game/Entities/Item.cpp `AddItemsSetItem` / `RemoveItemsSetItem`.
    pub(crate) item_set:
        HashMap<ObjectGuid, super::item_set::ItemSetState, foldhash::fast::RandomState>,
    /// Where each script-bound aura's holder stood when it was applied, keyed `(holder, spell)` —
    /// the per-aura script storage a leash-style aura measures drift against (Lefty's Five Fat
    /// Finger Exploding Heart Technique anchors here). Only auras that bind an `AuraScript` are
    /// recorded, and the entry is dropped on every removal path, so the map stays as small as the
    /// live scripted-aura population. Read by
    /// [`ScriptCtx::aura_apply_position`](crate::world::ScriptCtx::aura_apply_position).
    /// upstream: `Aura::SetScriptStorage`/`GetScriptStorage`, written from `AuraScript::OnAuraInit`
    /// (`storage->pos = aura->GetTarget()->GetPosition()`).
    pub(crate) apply_positions: HashMap<(ObjectGuid, u32), (f32, f32, f32)>,
    /// Units carrying `UNIT_STAT_ISOLATED` — set by a `MECHANIC_BANISH` school immunity, and the
    /// only thing that reads it is the AREA-AURA propagation: a banished unit's party/pet auras
    /// reach nobody. Upstream toggles a raw state bit (`addUnitState`/`clearUnitState`), NOT a
    /// refcount, so this set is toggled the same way rather than derived from the live auras.
    /// upstream: classic/src/game/Entities/Unit.h `UNIT_STAT_ISOLATED` ("area auras do not affect
    /// other players, `Aura::HandleAuraModSchoolImmunity`")
    pub(crate) isolated: HashSet<ObjectGuid>,
    /// The `SPELL_EFFECT_APPLY_AREA_AURA_PET` copies a pet (or any unit with a master) has pushed
    /// onto its master, keyed `(holder, caster, applied spell)` → the caster's own spell id (the
    /// rank the copy was derived from). Each one is re-validated every aura beat and stripped when
    /// its application rules stop holding. upstream: the non-caster `AreaAura` instances
    /// (`m_originalRankSpellId`) that `AreaAura::Update`'s "aura at non-caster" arm polices.
    pub(crate) pet_area_copies: HashMap<(ObjectGuid, ObjectGuid, u32), u32>,
    /// The heartbeat-resist state of each negative crowd-control holder that rolled a resist
    /// chance, keyed `(holder, spell, caster)`. An entry whose holder has gone is dropped on its
    /// next beat; a re-application replaces it.
    /// upstream: classic/src/game/Spells/SpellAuras.h `SpellAuraHolder::m_heartbeatResistChance` /
    /// `m_heartbeatResistInterval` / `m_heartbeatResistTimer`
    pub(crate) heartbeat_resist: HashMap<(ObjectGuid, u32, ObjectGuid), HeartbeatResist>,
    /// The holders that pay a per-second upkeep (`manaPerSecond` + `manaPerSecondPerLevel` ×
    /// level), keyed `(holder, spell, caster)` → when the next second is due. Only finite holders of
    /// a spell carrying the upkeep are entered, and an entry whose holder is gone is dropped the
    /// next time it comes due. upstream: `SpellAuraHolder::m_timeCla`, run by
    /// `SpellAuraHolder::Update` (SpellAuras.cpp:5683-5712).
    pub(crate) per_second_costs: HashMap<(ObjectGuid, u32, ObjectGuid), std::time::Instant>,
    /// The health-ratio keepers each unit held at its last modifier refresh — see
    /// [`health_ratio_keepers`]. A refresh that finds the set changed rescales current health to
    /// the new maximum instead of only clamping it.
    pub(crate) health_keepers: HashMap<ObjectGuid, Vec<(u32, HealthKeep)>>,
    /// The `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` holders a caster keeps on ITSELF, as
    /// `(caster, spell)` — the live area auras whose party every aura beat re-collects. Dropped once
    /// the caster no longer holds its own copy. upstream: the caster-side `AreaAura` instances.
    pub(crate) party_area_sources: HashSet<(ObjectGuid, u32)>,
    /// The `APPLY_AREA_AURA_PARTY` copies casters have pushed onto other units, keyed
    /// `(holder, caster, applied spell)` → the caster's own spell id (the rank the copy was derived
    /// from). Each is re-validated every aura beat and stripped when its rules stop holding.
    /// upstream: the non-caster `AreaAura` instances (`m_originalRankSpellId`).
    pub(crate) party_area_copies: HashMap<(ObjectGuid, ObjectGuid, u32), u32>,
    /// Transient replacement form `(holder, new_form)` held while `apply_spell_auras` tears down a
    /// non-stacking `AURA_MOD_SHAPESHIFT` aura ahead of applying the incoming one. Keeps direct
    /// stance/form switches (Battle → Defensive Stance, Bear → Cat) from broadcasting an
    /// intermediate `UNIT_FIELD_BYTES_1 = 0` (`FORM_NONE`) packet that trips the 1.12.1 client's
    /// `HideBonusActionBar()` animation race.
    pub(crate) pending_shapeshift_form: Option<(ObjectGuid, u8)>,
    /// The remaining duration an area-aura copy about to land takes from its caster's own aura
    /// (`None` inside: the caster's aura never expires), set by the area-aura collector around its
    /// one `apply_spell_auras` call and consumed by that call. The copy keeps its own maximum. A
    /// ground object's `PersistentAreaAura` rides the same slot with the object's remaining time.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update`
    /// (`holder->SetAuraDuration(GetAuraDuration())`), classic/src/game/Grids/GridNotifiersImpl.h
    /// `DynamicObjectUpdater::VisitHelper` (`holder->SetAuraDuration(i_dynobject.GetDuration())`)
    pub(crate) area_copy_remaining: Option<AreaCopyRemaining>,
    /// The per-slot values the next `apply_spell_auras` call builds its auras from instead of
    /// rolling its own — set by a ground object around its one apply and consumed by that call.
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
    /// (`new PersistentAreaAura(…, &i_dynobject.GetDamage(), …)`)
    pub(crate) pinned_values: Option<[Option<u32>; 3]>,
    /// The units holding an aura keyed on `PROC_FLAG_HEARTBEAT`, each mapped to its next heartbeat.
    /// A unit joins on the first beat of such an aura and leaves on the first beat it no longer
    /// holds one (or has left the map). upstream: classic/src/game/Entities/Unit.h
    /// `Unit::m_hasHeartbeatProcCounter` beside classic/src/game/Entities/Object.h
    /// `WorldObject::m_heartBeatTimer`
    pub(crate) heartbeat_procs: HashMap<ObjectGuid, std::time::Instant>,
}

/// The remaining time of a caster's own area aura, handed to the copy it pushes onto another unit:
/// `None` when the caster's aura never expires (upstream's `-1`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct AreaCopyRemaining(pub(crate) Option<std::time::Duration>);

/// One holder's heartbeat-resist schedule: every `interval` it rolls `chance` percent to break.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::SetHeartbeatResist` (:6000)
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeartbeatResist {
    /// The per-beat break chance, in percent.
    pub(crate) chance: f32,
    /// The time between beats.
    pub(crate) interval: std::time::Duration,
    /// When the next beat rolls.
    pub(crate) next_at: Instant,
}

impl HeartbeatResist {
    /// `SetHeartbeatResist(chance, originalDuration, drLevel)`: the memorised hit-die chance
    /// (`0..=10000`) becomes `0.01 × chance × (1 + drLevel)` percent per beat, and the beat comes
    /// every `max(1000, originalDuration / (2 + drLevel))` ms — so a diminished control breaks
    /// both more often and more readily.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::SetHeartbeatResist`
    /// (:6000-6009)
    #[expect(
        clippy::cast_precision_loss,
        reason = "a 0..=10000 chance and a single-digit level are exact in f32"
    )]
    pub(crate) fn new(chance: u32, original_duration_ms: u32, dr_level: u32, now: Instant) -> Self {
        let interval_ms = (original_duration_ms / (2 + dr_level)).max(1000);
        let interval = std::time::Duration::from_millis(u64::from(interval_ms));
        Self {
            chance: 0.01 * chance as f32 * (1 + dr_level) as f32,
            interval,
            next_at: now + interval,
        }
    }
}

/// How a health-ratio keeper re-derives current health when it comes or goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HealthKeep {
    /// Bear / Dire Bear Form (Passive): `SetHealthPercent(GetHealthPercent())` around the max-health
    /// change. upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
    /// (`case 1178: case 9635:`, :3702-3712)
    Percent,
    /// A stamina `MOD_TOTAL_STAT_PERCENTAGE` from a `SPELL_ATTR_IS_ABILITY` spell (Heart of the Wild,
    /// Demonic Embrace): `max(1, newMax * cur / oldMax)` while alive.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModTotalPercentStat` (:3566-3571)
    Proportional,
    /// Mutate Bug (802): on ARRIVAL only, current health moves by the max-health change
    /// (`ModifyHealth(GetMaxHealth() - oldMaxHealth)`); its departure keeps the plain clamp.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp
    /// `Aura::HandleAuraModIncreaseHealthPercent` (`case 802`)
    GainOnApply,
}

/// The holders on `unit` whose arrival or departure keeps its health ratio rather than its absolute
/// health, as `(spell, how)`, sorted. upstream: the two handler arms named on [`HealthKeep`].
fn health_ratio_keepers(world: &MapState, unit: ObjectGuid) -> Vec<(u32, HealthKeep)> {
    /// `SPELL_AURA_MOD_INCREASE_HEALTH`, `SPELL_AURA_MOD_TOTAL_STAT_PERCENTAGE`.
    const MOD_INCREASE_HEALTH: u32 = 34;
    const MOD_TOTAL_STAT_PERCENTAGE: u32 = 137;
    /// `STAT_STAMINA`.
    const STAT_STAMINA: i32 = 2;
    /// Bear Form (Passive), Dire Bear Form (Passive).
    const BEAR_PASSIVES: [u32; 2] = [1178, 9635];
    /// `SPELL_AURA_MOD_INCREASE_HEALTH_PERCENT`, and Mutate Bug, its one special-cased holder.
    const MOD_INCREASE_HEALTH_PERCENT: u32 = 133;
    const MUTATE_BUG: u32 = 802;
    let is_ability = |spell: u32| {
        world
            .sim
            .spell_store
            .get(spell)
            .is_some_and(|template| template.attributes & spells::SPELL_ATTR_IS_ABILITY != 0)
    };
    let mut keepers: Vec<(u32, HealthKeep)> = world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .filter_map(|aura| {
            let keep = aura.modifiers.iter().find_map(|&(kind, misc, _)| {
                if kind == MOD_INCREASE_HEALTH && BEAR_PASSIVES.contains(&aura.spell) {
                    Some(HealthKeep::Percent)
                } else if kind == MOD_INCREASE_HEALTH_PERCENT && aura.spell == MUTATE_BUG {
                    Some(HealthKeep::GainOnApply)
                } else if kind == MOD_TOTAL_STAT_PERCENTAGE
                    && misc == STAT_STAMINA
                    && is_ability(aura.spell)
                {
                    Some(HealthKeep::Proportional)
                } else {
                    None
                }
            })?;
            Some((aura.spell, keep))
        })
        .collect();
    keepers.sort_unstable_by_key(|&(spell, _)| spell);
    keepers
}

/// Re-derives `unit`'s current health from `(health, max_health)` as they stood BEFORE this
/// modifier refresh, when the health-ratio keepers changed: a Bear Form passive keeps the health
/// percent, a stamina-percent ability scales `max(1, newMax * cur / oldMax)` while alive, and an
/// arriving Mutate Bug adds the max-health change to current health. Any other refresh leaves the
/// clamp the max-vitals recompute already applied.
fn keep_health_ratio(world: &mut MapState, unit: ObjectGuid, before: (u32, u32)) {
    let now = health_ratio_keepers(world, unit);
    let previous = if now.is_empty() {
        world.sim.aura.health_keepers.remove(&unit)
    } else {
        world.sim.aura.health_keepers.insert(unit, now.clone())
    }
    .unwrap_or_default();
    if previous == now {
        return;
    }
    // A keeper of this kind arrived or left (present in exactly one of the two sets).
    let changed = |keep: HealthKeep| {
        now.iter()
            .chain(&previous)
            .filter(|&&(_, how)| how == keep)
            .any(|entry| now.contains(entry) != previous.contains(entry))
    };
    let (old_health, old_max) = before;
    let Some(entity) = world.sim.map.get_mut(unit) else {
        return;
    };
    let new_max = entity.max_health();
    if old_max == 0 || old_health == 0 {
        return;
    }
    let arrived = |keep: HealthKeep| {
        now.iter()
            .any(|entry| entry.1 == keep && !previous.contains(entry))
    };
    let health = if changed(HealthKeep::Percent) {
        // `GetHealthPercent()` is a float, and `SetHealthPercent` truncates `max * pct / 100`.
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "health values are far inside f32's exact integer range"
        )]
        let kept = (new_max as f32 * (old_health as f32 * 100.0 / old_max as f32) / 100.0) as u32;
        kept
    } else if changed(HealthKeep::Proportional) {
        let scaled = u64::from(new_max) * u64::from(old_health) / u64::from(old_max);
        u32::try_from(scaled).unwrap_or(new_max).max(1)
    } else if arrived(HealthKeep::GainOnApply) {
        let gained = i64::from(old_health) + i64::from(new_max) - i64::from(old_max);
        u32::try_from(gained.max(1)).unwrap_or(new_max)
    } else {
        return;
    }
    .min(new_max);
    if health == entity.health() {
        return;
    }
    entity.set_health(health);
    let is_player = entity.is_player();
    world.broadcast_health(unit, health, is_player);
}

impl AuraState {
    /// Whether the unit currently fights unarmed because a `SPELL_AURA_MOD_DISARM` aura holds the
    /// `UNIT_FLAG_DISARMED` bit. The main-hand swing roll uses this to drop the equipped weapon's
    /// damage. upstream: `Unit::CanUseEquippedWeapon(BASE_ATTACK)` →
    /// `!HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_DISARMED)`.
    pub(crate) fn is_disarmed(&self, unit: ObjectGuid) -> bool {
        self.book.has_kind(unit, auras::AURA_MOD_DISARM)
    }

    /// A unit is sent fleeing only when feared AND not carrying `SPELL_AURA_PREVENTS_FLEEING`
    /// (Curse of Recklessness, Judgement of Justice). Mirrors `Unit::SetFleeing`, which refuses to
    /// enter the fleeing state at all — flag word, motion, and driven-CC — while that aura holds, so
    /// every fear→flee derivation must gate on it, not just the creature motion path.
    /// upstream: `Unit::SetFleeing` (the `HasAuraType(SPELL_AURA_PREVENTS_FLEEING)` early-out).
    pub(crate) fn is_fleeing(&self, unit: ObjectGuid) -> bool {
        self.book.has_kind(unit, auras::AURA_MOD_FEAR)
            && !self.book.has_kind(unit, auras::AURA_PREVENTS_FLEEING)
    }

    /// Whether the unit is stopped outright by a stun, confusion, or fear aura.
    pub(crate) fn crowd_controlled(&self, unit: ObjectGuid) -> bool {
        self.book.has_kind(unit, auras::AURA_MOD_STUN)
            || self.book.has_kind(unit, auras::AURA_MOD_CONFUSE)
            || self.book.has_kind(unit, auras::AURA_MOD_FEAR)
    }

    /// Whether `unit` is actually in a stealth *state* — i.e. holds a `SPELL_AURA_MOD_STEALTH` (16)
    /// aura. A `SPELL_AURA_MOD_STEALTH_LEVEL` (154) modifier (e.g. the Night Elf passive Shadowmeld,
    /// spell 21009) only raises detection *strength* and must NOT, by itself, make a unit stealthed.
    /// upstream: `Aura::HandleModStealth` sets the state; `HandleModStealthLevel` only feeds
    /// `VisibilityData` strength.
    pub(crate) fn is_stealthed(&self, unit: ObjectGuid) -> bool {
        is_stealth_state_of(self.book.of(unit))
    }

    /// Whether a school-immunity aura on the unit covers any school in `school_mask` — the
    /// mask-keyed form consulted by every damage source (direct, periodic/DoT, melee), mirroring
    /// the reference's `IsImmuneToDamage(SpellSchoolMask)` walk over `m_spellImmune[IMMUNITY_SCHOOL]`.
    /// upstream: `Unit::IsImmuneToDamage`.
    pub(crate) fn school_immune_mask(&self, unit: ObjectGuid, school_mask: u32) -> bool {
        school_mask_immune(self.book.of(unit), school_mask)
    }

    /// Whether the unit takes no DAMAGE of these schools: the school-immunity auras plus the
    /// damage-only `SPELL_AURA_DAMAGE_IMMUNITY` (40) ones (Self Invulnerability, Sanctuary,
    /// Stoneskin). The damage chokepoint's gate — a damage immunity does not stop the spell
    /// itself, so the spell-level checks keep using [`Self::school_immune_mask`].
    /// upstream: `Unit::IsImmuneToDamage` (both `IMMUNITY_SCHOOL` and `IMMUNITY_DAMAGE`).
    pub(crate) fn damage_immune_mask(&self, unit: ObjectGuid, school_mask: u32) -> bool {
        damage_school_immune(self.book.of(unit), school_mask)
    }

    /// The observer's summed `SPELL_AURA_MOD_STEALTH_DETECT` (44) strength — the detection term added
    /// to the stealth-visibility formula. upstream: `VisibilityData::GetStealthDetectionStrength`.
    pub(crate) fn stealth_detect_strength(&self, observer: ObjectGuid) -> i32 {
        auras::stealth_detection_strength_of(self.book.of(observer))
    }

    /// The amount is the stored modifier value each `SPELL_AURA_MOD_STEALTH` (16) /
    /// `SPELL_AURA_MOD_STEALTH_LEVEL` (154) aura rolled at apply time — i.e. the standard effect
    /// value (`base_points + roll(EffectDieSides) + level·EffectRealPointsPerLevel`,
    /// [`spells::rolled_aura_values`]) — not a re-derivation that folds `EffectBaseDice` in as a
    /// constant. upstream: `Unit::VisibilityData::AddStealthStrength(m_modifier.m_amount)`
    /// (`Aura::HandleModStealth` / `HandleModStealthLevel`).
    pub(crate) fn stealth_strength_via_auras(&self, unit: ObjectGuid) -> Option<i32> {
        stealth_strength_of(self.book.of(unit))
    }

    /// The crit-multiplied amount for a damage or heal value: ×1.5 for magic/none spells, ×2 for
    /// melee/ranged abilities, with the school-masked `MOD_CRIT_DAMAGE_BONUS` percent and the
    /// victim's-creature-type `MOD_CRIT_PERCENT_VERSUS` (169, the Slaying enchants) added to the
    /// bonus part (damage only). The result never drops below the normal hit.
    /// `bonus_mod` is the caster's `SPELLMOD_CRIT_DAMAGE_BONUS` `(flat, pct)` terms, applied to
    /// the bonus part of the multiplier.
    ///
    /// upstream: `Unit::CalculateCritAmount` → `GetCritMultiplier` (Unit.cpp:3566-3628).
    pub(crate) fn crit_amount(
        &self,
        caster: ObjectGuid,
        victim_creature_type_mask: u32,
        spell: &spells::SpellTemplate,
        amount: u32,
        heal: bool,
        bonus_mod: (i64, i64),
    ) -> u32 {
        // The school-masked crit-damage-bonus percent only applies to damage, not heals.
        let crit_damage_bonus = if heal {
            0
        } else {
            self.book.modifier_total_masked(
                caster,
                auras::AURA_MOD_CRIT_DAMAGE_BONUS,
                1_u32 << spell.school,
            ) + crit_percent_versus(self.book.of(caster), victim_creature_type_mask)
        };
        spell_crit_amount_modded(spell.dmg_class, crit_damage_bonus, amount, heal, bonus_mod)
    }

    /// One stat's value through upstream's `HandleStatModifier` chain:
    ///   `value = BASE_VALUE × BASE_PCT(80) + TOTAL_VALUE; value × TOTAL_PCT(137)`
    /// where `base_value` is the created race/class/level base plus item-template stats, and
    /// `enchant` is the enchant-stat `TOTAL_VALUE` contribution alongside flat `MOD_STAT` 29 auras.
    /// Stacked percent auras multiply (each slot holds a running product).
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalStatValue`.
    pub(crate) fn effective_stat(
        &self,
        unit: ObjectGuid,
        idx: i32,
        base_value: u32,
        enchant: u32,
    ) -> u32 {
        const MOD_STAT: u32 = 29; // TOTAL_VALUE (flat)
        const MOD_PERCENT_STAT: u32 = 80; // BASE_PCT
        const MOD_TOTAL_PCT_STAT: u32 = 137; // TOTAL_PCT
        let book = self.book.of(unit);
        let base_pct = total_pct_product(stat_amounts(book, MOD_PERCENT_STAT, idx));
        let flat = self.book.modifier_total(unit, MOD_STAT, idx);
        let total_pct = total_pct_product(stat_amounts(book, MOD_TOTAL_PCT_STAT, idx));
        stat_chain(base_value, enchant, base_pct, flat, total_pct)
    }

    /// The caster-side percent multiplier on outgoing healing (`DoneTotalMod`): every
    /// `MOD_HEALING_DONE_PERCENT` aura (no school mask upstream) stacks as `(100 + amount)/100`.
    ///
    /// upstream: `Unit::SpellHealingBonusDone` (`SPELL_AURA_MOD_HEALING_DONE_PERCENT` = 136).
    pub(crate) fn healing_done_mult(&self, caster: ObjectGuid) -> f64 {
        const MOD_HEALING_DONE_PERCENT: u32 = 136;
        percent_mult_product(all_amounts(self.book.of(caster), MOD_HEALING_DONE_PERCENT))
    }

    /// The victim-side percent multiplier on incoming healing (`TakenTotalMod`): the most-
    /// negative and most-positive `MOD_HEALING_PCT` amounts each apply once.
    ///
    /// upstream: `Unit::SpellHealingBonusTaken` (`SPELL_AURA_MOD_HEALING_PCT` = 118).
    pub(crate) fn healing_taken_mult(&self, target: ObjectGuid) -> f64 {
        const MOD_HEALING_PCT: u32 = 118;
        healing_taken_mult_from(all_amounts(self.book.of(target), MOD_HEALING_PCT))
    }

    /// The victim-side percent multiplier on incoming spell damage (`TakenTotalMod`): every
    /// `MOD_DAMAGE_PERCENT_TAKEN` aura whose school mask covers the spell stacks as
    /// `(100 + amount)/100`.
    ///
    /// upstream: `Unit::SpellDamageBonusTaken` (`SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN` = 87).
    pub(crate) fn spell_damage_taken_mult(&self, target: ObjectGuid, school_bit: u32) -> f64 {
        const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
        percent_mult_product(masked_amounts(
            self.book.of(target),
            MOD_DAMAGE_PERCENT_TAKEN,
            school_bit,
        ))
    }

    /// The caster's spell-crit chance per the spell's school, before the victim modifier: the
    /// flat all-school `MOD_SPELL_CRIT_CHANCE` plus the school-masked `MOD_SPELL_CRIT_CHANCE_SCHOOL`.
    /// (Vanilla spells carry a single school, so the reference's "highest school in the mask" loop
    /// reduces to this school's accumulator.)
    /// upstream: `Unit::GetCritChance(entry, schoolMask)` → `m_modSpellCritChance[]` (Unit.cpp:3489-3542).
    pub(crate) fn spell_crit_chance_done(
        &self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
    ) -> f32 {
        let school_bit = 1_u32 << spell.school;
        let all_schools = self
            .book
            .modifier_total(caster, auras::AURA_MOD_SPELL_CRIT_CHANCE, 0);
        let this_school = self.book.modifier_total_masked(
            caster,
            auras::AURA_MOD_SPELL_CRIT_CHANCE_SCHOOL,
            school_bit,
        );
        to_f32_mod(all_schools + this_school)
    }

    /// The summed reputation-gain aura bonus (in percentage points) for `player`: the always-on
    /// `MOD_REPUTATION_GAIN` (Diplomacy, holiday buffs) plus, on a kill, the faction-specific
    /// `MOD_FACTION_REPUTATION_GAIN`. upstream: `Player::CalculateReputationGain`'s `repMod`.
    #[expect(
        clippy::cast_precision_loss,
        reason = "an aura percentage bonus is a small integer; f32 represents it exactly"
    )]
    pub(crate) fn reputation_gain_aura_pct(
        &self,
        player: ObjectGuid,
        faction: u32,
        kill: bool,
    ) -> f32 {
        let mut rep_mod = self
            .book
            .modifier_total(player, auras::AURA_MOD_REPUTATION_GAIN, 0);
        if kill {
            rep_mod += self.book.modifier_total(
                player,
                auras::AURA_MOD_FACTION_REPUTATION_GAIN,
                i32::try_from(faction).unwrap_or(0),
            );
        }
        rep_mod as f32
    }
}

/// Applies `spell`'s auras to `target` directly, with no cast/cost/GCD — the `.aura` GM path and
/// the plugin `add-aura` host op. A no-op for an unknown spell id.
pub(crate) fn add_aura(world: &mut MapState, target: ObjectGuid, spell: u32) {
    if let Some(template) = world.sim.spell_store.get(spell).cloned() {
        apply_spell_auras(world, target, target, &template, 0, spells::ALL_EFFECTS);
    }
}

/// Tells the holder's own client the remaining time on an aura it just gained, in its visible
/// slot. A permanent aura reports `-1` (0xFFFFFFFF), the client's "no countdown" sentinel; the
/// oracle sends this unconditionally for a visible player aura, so permanent buffs must not be
/// skipped. Permanence is read off the stored deadline, NOT off `duration_ms == 0` — a holder
/// whose duration genuinely computes to zero reports `0` and is reaped on the next sweep.
/// `self.send` no-ops for a non-player target, matching the oracle's `TYPEID_PLAYER` gate.
/// upstream: `SpellAuraHolder::UpdateAuraDuration`.
pub(crate) fn send_aura_duration(world: &MapState, target: ObjectGuid, slot: u8, duration_ms: u32) {
    // No client field backs a hidden-slot holder, so there is nothing to update — and the slot
    // would not identify one aura anyway. upstream: the `GetAuraSlot() >= MAX_AURAS` early-out.
    if slot >= auras::MAX_AURAS {
        return;
    }
    let permanent = world
        .sim
        .aura
        .book
        .of(target)
        .iter()
        .find(|aura| aura.slot == slot)
        .is_some_and(|aura| aura.expires_at.is_none());
    let aura_duration = if permanent { u32::MAX } else { duration_ms };
    let (opcode, body) = wire::server::cooldowns::update_aura_duration(slot, aura_duration);
    world.send_raw(target, opcode, body);
}

/// Whether an applied aura belongs in `character_aura` — the holders that should come back on the
/// next login. Passive holders (every worn-item and enchant spell) are re-derived from the gear on
/// login and must not also be restored; channeled ones die with the channel; a single-target holder
/// belongs to its caster's tracking; a leave-world one is stripped by the very teleport that would
/// reload it.
///
/// upstream: `SpellAuraHolder::IsSaveToDbHolder`.
fn is_save_to_db_holder(spell: &spells::SpellTemplate) -> bool {
    /// `AURA_INTERRUPT_FLAG_LEAVE_WORLD` (bit 19) — dropped on leaving the map/teleporting.
    /// upstream: SpellDefines.h.
    const LEAVE_WORLD: u32 = 0x0008_0000;
    /// The permanent "Echoes of Lordaeron" world buffs the reference names explicitly, which are
    /// re-granted by their source rather than restored. upstream: `IsSaveToDbHolder`'s id switch.
    const ECHOES_OF_LORDAERON: [u32; 8] = [11413, 11414, 11415, 1386, 30880, 30683, 30682, 29520];

    !spells::is_passive(spell)
        && !spells::is_channeled(spell)
        && !spells::is_single_target_spell(spell)
        && spell.aura_interrupt_flags & LEAVE_WORLD == 0
        && !ECHOES_OF_LORDAERON.contains(&spell.id)
}

/// Whether any of the holder's aura effects is one `_SaveAuras` writes: an area aura only on its
/// own caster (a paladin's Devotion Aura on a groupmate is re-applied by the paladin, never
/// restored), and a persistent area aura (a dynamic object's) never. A holder none of whose
/// effects survives that test (`effIndexMask == 0`) is not saved at all. The shipped spells never
/// mix an area or persistent effect with a plain `APPLY_AURA` one, so the holder-level answer is
/// the per-effect one.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::IsSaveToDbAura` (:666) via
/// classic/src/game/Entities/Player.cpp `Player::_SaveAuras` (the `effIndexMask` skip)
pub(crate) fn is_save_to_db_aura(
    spell: &spells::SpellTemplate,
    caster: ObjectGuid,
    target: ObjectGuid,
) -> bool {
    /// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
    const PERSISTENT_AREA_AURA: i32 = 27;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PET`.
    const APPLY_AREA_AURA_PET: i32 = 119;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_FRIEND` / `_ENEMY` — `AreaAura`s too.
    const APPLY_AREA_AURA_FRIEND: i32 = 128;
    const APPLY_AREA_AURA_ENEMY: i32 = 129;
    // Only the slots that actually carry an aura count — `GetAuraByEffectIndex` is null elsewhere.
    spell
        .effect
        .iter()
        .zip(spell.apply_aura)
        .filter(|&(_, aura)| aura != 0)
        .any(|(&effect, _)| match effect {
            // `IsAreaAura() && GetHolder()->GetCasterGuid() != GetTarget()->GetObjectGuid()`.
            spells::EFFECT_APPLY_AREA_AURA_PARTY
            | APPLY_AREA_AURA_PET
            | APPLY_AREA_AURA_FRIEND
            | APPLY_AREA_AURA_ENEMY => caster == target,
            // `IsPersistent()`.
            PERSISTENT_AREA_AURA => false,
            _ => true,
        })
}

/// Applies a spell's aura effects to the target: slot occupancy, the buff/debuff fields,
/// side effects, the holder's countdown, and player persistence. Shared by the cast
/// landing sequence and the GM `.aura` command.
///
/// upstream: the aura half of `Spell::DoAllEffectOnTarget` (`Aura::ApplyModifier`).
/// `spell` with each aura effect's `EffectAmplitude` run through the caster's spellmod owner's
/// `SPELLMOD_ACTIVATION_TIME` — `None` when nothing changes (no owner, no periodic slot, or no
/// matching modifier), so the common landing builds no copy. The owner is `GetSpellModOwner`, so a
/// totem's Fire Nova (8443) reads its shaman's Improved Fire Totems (16086/16544: -1 s / -2 s on
/// the 4 s trigger period). The fold is a `finalUse`, like every `ApplySpellMod` default.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (:280-286)
fn activation_time_template(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Option<spells::SpellTemplate> {
    if spell.amplitude.iter().all(|&amplitude| amplitude == 0) {
        return None;
    }
    // `modOwner = caster ? caster->GetSpellModOwner() : nullptr` — of the AFFECTIVE caster.
    let owner = world.spell_mod_owner(aura_value_caster(world, caster, spell.id)?)?;
    let mut amplitudes = spell.amplitude;
    for (amplitude, &kind) in amplitudes.iter_mut().zip(&spell.apply_aura) {
        if *amplitude == 0 || kind == 0 {
            continue;
        }
        let base = i64::from(*amplitude);
        let value = world.apply_spell_mods(owner, spell, spells::SPELLMOD_ACTIVATION_TIME, base);
        world.consume_spell_mods(owner, spell, spells::SPELLMOD_ACTIVATION_TIME, base);
        *amplitude = u32::try_from(value).unwrap_or(0);
    }
    (amplitudes != spell.amplitude).then(|| {
        let mut modded = spell.clone();
        modded.amplitude = amplitudes;
        modded
    })
}

/// Whether a `SPELL_AURA_MANA_SHIELD` carrier is the mage spell that takes the +50% spell-power
/// rider on apply — `SPELLFAMILY_MAGE` with the Mana Shield family flag.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleManaShield`
/// (`SpellFamilyName == SPELLFAMILY_MAGE && SpellFamilyFlags & 0x0000000000008000`)
fn is_mage_mana_shield(spell: &spells::SpellTemplate) -> bool {
    /// `SpellFamilyFlags` bit that names Mana Shield inside the mage family.
    const MANA_SHIELD_FAMILY_FLAG: u64 = 0x0000_0000_0000_8000;
    spell.family_name == spells::SPELLFAMILY_MAGE
        && spell.family_flags & MANA_SHIELD_FAMILY_FLAG != 0
}

/// Folds every rolled aura amount of `spell` landing on `target` into what its `Aura` holds: the
/// aura value spellmods, then the caster's DONE step for the periodic kinds and Mana Shield's
/// spell-power rider. A slot in `pinned` takes that value in place of its own roll — a ground
/// object's `PersistentAreaAura` is built from the cast's `damage`, the same for every unit.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (`currentDamage`) and the
/// `Aura::HandlePeriodic*` / `Aura::HandleManaShield` apply-time bonus steps
fn fold_aura_amounts(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    combo: u8,
    rolled: &mut [(u32, u32); 3],
    pinned: [Option<u32>; 3],
) {
    let value_caster = aura_value_caster(world, caster, spell.id);
    // Talent spellmods: every effect value takes ALL_EFFECTS; periodic damage/healing then folds
    // in the caster's spell power per tick through the done step — whose last term is the DOT
    // spellmod (Improved Rejuvenation, Shadow Mastery on a Corruption tick) — and the target's
    // taken step. The DOT coefficient already distributes the bonus across ticks.
    // upstream: `Spell::CalculateDamage` + `Aura::PeriodicTick` ->
    // `Unit::SpellDamageBonusDone`/`Taken`/`HealingBonusDone`/`Taken`.
    let school_bit = 1_u32 << spell.school;
    let penalty = spells::level_penalty(spell);
    for (index, (kind, value)) in rolled.iter_mut().enumerate() {
        const PERIODIC_DAMAGE: u32 = 3;
        const PERIODIC_HEAL: u32 = 8;
        const PERIODIC_LEECH: u32 = 53;
        const PERIODIC_HEALTH_FUNNEL: u32 = 62;
        if *kind == 0 {
            continue;
        }
        let cast_item = world.sim.cast.cast_item;
        match pinned.get(index).copied().flatten() {
            // The cast's `damage` — already rolled and through `SPELLMOD_ALL_EFFECTS` — only takes
            // the aura's own value calculation. upstream: `Aura::Aura(…, currentDamage, …)`.
            Some(damage) => {
                *value = damage;
                fold_aura_effect_value_from(
                    world,
                    caster,
                    value_caster,
                    spell,
                    index,
                    cast_item,
                    *kind,
                    value,
                    false,
                );
            }
            None => fold_aura_effect_value_from(
                world,
                caster,
                value_caster,
                spell,
                index,
                cast_item,
                *kind,
                value,
                true,
            ),
        }
        // The Polymorph Heal Effect's per-tick amount is a tenth of the HOLDER's maximum health,
        // replacing the rolled value outright — the one id whose periodic heal never goes through
        // `SpellHealingBonusDone` (the `default` arm of the same switch). The 1 s amplitude and the
        // permanent duration are the template's own, so this is the whole of the 10%-per-second
        // regeneration a sheeped unit gets.
        // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicHeal`
        // (:3155, `case 12939`)
        if *kind == PERIODIC_HEAL && spell.id == POLYMORPH_HEAL {
            *value = world.sim.map.get(target).map_or(0, Entity::max_health) / 10;
        }
        if matches!(*kind, PERIODIC_DAMAGE | PERIODIC_HEAL) {
            // The two finisher bleeds that carry a combo-scaled flat attack-power rider — Rip
            // (`AP * min(cp,4) / 100` per tick) and Rupture (`min(cp,3)`) — fold it in HERE, before
            // the spell-power/creature-type chain below, because upstream raises `m_amount` in the
            // family switch that runs ahead of its `SpellDamageBonusDone`/`MeleeDamageBonusDone`
            // call. Player casters only, as both arms gate on `TYPEID_PLAYER`; a creature's Rip
            // gets its rolled base and nothing more.
            // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage`
            // (:3185-3219)
            if *kind == PERIODIC_DAMAGE
                && caster.is_player()
                && let Some(points) = spells::periodic_combo_ap_points(spell, combo)
            {
                // `GetTotalAttackPowerValue(BASE_ATTACK)` is a float upstream and the product is
                // truncated once by the `int32(...)` cast.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "upstream truncates the AP product once via int32(...)"
                )]
                let rider = (world.total_melee_attack_power(caster) * f32::from(points) / 100.0)
                    .max(0.0) as u32;
                *value = value.saturating_add(rider);
            }
            // The caster's DONE step (spell power, the attack-power rider, the by-creature-type
            // terms, the done percent chain, then `SPELLMOD_DOT`) is folded ONCE, here at apply;
            // the holder's TAKEN step runs on every tick instead (see `process_auras`), so a
            // Shadow Weaving or Mortal Strike that lands after the DoT/HoT still shapes its later
            // ticks. `target` is already the aura holder here: `apply_spell_auras` rebound it
            // through the effects-target-caster retarget above.
            // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage` /
            // `Aura::HandlePeriodicHeal` → classic/src/game/Entities/Unit.cpp
            // `Unit::SpellDamageBonusDone` / `Unit::SpellHealingBonusDone` (DOT)
            // A melee/ranged-class DoT (Rend, Rip, Rupture, Garrote, Rake) takes
            // `MeleeDamageBonusDone` instead: its item-gated percent chain and attack-power terms,
            // not the caster's spell power. upstream: `Aura::HandlePeriodicDamage` (:3221-3231).
            *value = if *kind == PERIODIC_DAMAGE {
                if dot_uses_spell_bonus(spell, index, false) {
                    world.spell_damage_bonus_done(caster, target, spell, index, *value, true, false)
                } else {
                    world.melee_spell_damage_bonus_done(
                        caster, target, spell, index, *value, true, 1,
                    )
                }
            } else {
                world.spell_healing_bonus_done(caster, target, spell, index, *value, true, false)
            };
        }
        // Drain Life / Siphon Life (`PERIODIC_LEECH`) and Health Funnel (`PERIODIC_HEALTH_FUNNEL`)
        // take the caster's spell-damage DONE step at apply too; their taken step runs per tick.
        // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicLeech` (:3252-3271),
        // `Aura::HandlePeriodicHealthFunnel` (:3290-3309)
        if matches!(*kind, PERIODIC_LEECH | PERIODIC_HEALTH_FUNNEL) {
            *value =
                world.spell_damage_bonus_done(caster, target, spell, index, *value, true, false);
        }
        // Mana Shield's pool grows with the caster's spell power at apply: +50% of the school's
        // advertised benefit, level-penalised and truncated. The gate is SPELLFAMILY_MAGE plus the
        // Mana Shield family flag, so the units carrying aura 97 outside the mage family (the
        // Shield Generator, 27759) get the bare rolled pool.
        // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleManaShield`
        if *kind == auras::AURA_MANA_SHIELD && is_mage_mana_shield(spell) {
            let benefit = world
                .sim
                .aura
                .book
                .spell_damage_benefit_masked(caster, school_bit)
                + world.spell_damage_spirit_benefit(caster, school_bit);
            // upstream keeps this in f32 throughout and truncates once: `(int32)DoneActualBenefit`.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "the +50% spell-power rider is a small integer bonus"
            )]
            let bonus = ((benefit as f32) * 0.5 * penalty) as i64;
            *value = u32::try_from(i64::from(*value) + bonus).unwrap_or(*value);
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one aura-application sequence in reference order"
)]
pub(crate) fn apply_spell_auras(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    combo: u8,
    effect_mask: u8,
) {
    // Food and drink sit you down on apply. upstream: `Aura::ApplyModifier` tail —
    // `AURA_INTERRUPT_FLAG_STANDING_CANCELS` ⇒ `SetStandState(UNIT_STAND_STATE_SIT)`.
    const STANDING_CANCELS: u32 = 0x0004_0000;
    const UNIT_STAND_STATE_SIT: u8 = 1;
    if !spells::has_aura(spell) || !spells::mask_has_aura(spell, effect_mask) {
        return;
    }
    // Only the slots that reach this target build the holder: one the target is immune to, or
    // that the cast's partial-application mask dropped, gets no `Aura` — no tick, no modifier, no
    // handler — and the holder records which slots it has.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` → `HandleEffects`
    // per set bit of the target's effect mask
    let effect_mask = effect_mask & spells::ALL_EFFECTS;
    let masked_template = spells::aura_slots_within(spell, effect_mask);
    let spell = masked_template.as_ref().unwrap_or(spell);
    // A caster-targeted aura holds on the caster, not on the unit the cast struck. The 1.12 client
    // sends a self-buff (Slice and Dice, Blade Flurry, Sprint, Evasion, …) with the player's current
    // selection in TARGET_FLAG_UNIT, so `target` here is the selected enemy; only the effect's
    // `EffectImplicitTargetA == TARGET_UNIT_CASTER` says where the aura actually belongs. The
    // caller's other effects (Slice and Dice's dummy on the victim), its combo-point gate, and its
    // hit roll all stay keyed to the struck unit — this moves the aura holder alone.
    // upstream: `Spell::SetTargetMap` case TARGET_UNIT_CASTER (Spell.cpp:2064).
    let target = if spells::aura_effects_target_caster(spell) {
        caster
    } else {
        target
    };
    // upstream Eluna: SPELL_EVENT_ON_AURA_APPLICATION — keyed by spell id, at the aura-apply
    // chokepoint (the spell carries at least one aura effect).
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::AuraApplicationSpell {
            spell: spell.id,
            caster,
            target,
        });
    // A `CastCustomSpell(&bp0, &bp1, &bp2)` seeds this cast's `m_currentBasePoints`, which is what
    // `CalculateSpellEffectValue` reads instead of the template's `EffectBasePoints` — the
    // `.modify` stat family is nothing but this, 23 times over.
    // upstream: `Spell::m_currentBasePoints` → `WorldObject::CalculateSpellEffectValue`.
    let custom_base_points = world
        .sim
        .pending_custom_base_points
        .get(&(caster, spell.id))
        .copied()
        .unwrap_or([None; 3]);
    let mut rolled = spells::rolled_aura_values_custom(
        spell,
        combo,
        world.spell_rank_level(caster),
        &mut rand::rng(),
        custom_base_points,
    );
    // A ground object hands every unit it reaches the one value its cast rolled.
    let pinned = world.sim.aura.pinned_values.take().unwrap_or([None; 3]);
    fold_aura_amounts(world, caster, target, spell, combo, &mut rolled, pinned);
    // EVERY apply — passive included — first walks the target's existing holders and drops the ones
    // that cannot coexist with the incoming one. A stronger — or higher-ranked — existing aura
    // refuses the application outright: the cast still fires, but no weaker aura is added.
    //
    // The pass runs BEFORE the passive short-circuit below because the reference runs it for every
    // holder: `RemoveNoStackAurasDueToAuraHolder` opens with a passive-specific early-out
    // (`IsPassiveSpellStackableWithRanks`) and carries a passive non-stackable filter precisely
    // because passives reach it. Skipping it for passives kept BOTH ranks of a passive talent in
    // the book after a rank-up, applying both sets of modifiers.
    // upstream: `Unit::AddSpellAuraHolder` -> `Unit::RemoveNoStackAurasDueToAuraHolder`
    // `target->HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED)` — the leech arm of the stack
    // rules reads it, and it covers pets and charmed units as well as players.
    let target_player_controlled = world
        .sim
        .map
        .get(target)
        .is_some_and(|entity| entity.unit_flags() & entities::UNIT_FLAG_PLAYER_CONTROLLED != 0);
    // The holder's two cast-time facts, pinned here because neither can be recovered later.
    //
    // `triggered_by` is the spell whose trigger effect launched this cast (the reference's
    // `triggeredByParent`); `execute_cast` keeps it in scope for exactly the landing.
    let incoming_triggered_by = world.sim.cast.triggered_by;
    // The diminishing-returns bucket. `CanSpellDiminish` gates it on a player-controlled caster
    // (or one of the two creature-DR spells); the `triggered` flag that splits stuns and roots into
    // their TRIGGER_* buckets is "fired by an aura, or a triggered item cast". Reaching this point
    // already means the spell HIT, which is the reference's `missCondition == SPELL_MISS_NONE`.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1029-1032) +
    // `Spell::CanSpellDiminish` (:1659)
    let caster_player_controlled = world
        .sim
        .map
        .get(caster)
        .is_some_and(|entity| entity.unit_flags() & entities::UNIT_FLAG_PLAYER_CONTROLLED != 0);
    let incoming_dr_group = {
        if spells::can_spell_diminish(caster_player_controlled, spell.id) {
            let triggered = world
                .sim
                .cast
                .triggered_by_aura
                .contains_key(&(caster, spell.id))
                || (world.sim.cast.triggered && world.sim.cast.cast_item.is_some());
            spells::diminishing_group_for_spell(spell, triggered)
        } else {
            spells::DiminishingGroup::None
        }
    };
    // Diminishing returns. The victim carries one counter per crowd-control group: the second
    // application inside the window lasts half as long, the third a quarter, and the fourth is
    // refused outright. The level is read BEFORE it is raised further down, so the FIRST crowd
    // control of a group is always full length.
    //
    // Decided HERE, ahead of the no-stack pass, exactly as the reference orders it — the level and
    // the cut duration are settled in `Spell::AddUnitTarget`, long before `Unit::AddSpellAuraHolder`
    // gets to displace anything. That ordering is load-bearing at the top of the ladder: a victim
    // already immune to the group must keep the crowd control it is standing under rather than have
    // it stripped by the re-cast that is about to be refused.
    //
    // A permanent aura is skipped — this port's shape of the reference's `duration == -1` early-out.
    // `pvp` is two-sided (both units player-controlled), while the decay read asks only whether the
    // VICTIM is a player; the reference genuinely uses those two different tests. `isReflected` has
    // no equivalent here: a reflected cast re-enters this path with caster and target already
    // swapped, so the friendly-cast test sees the bounced-back pair and correctly refuses to skip.
    //
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1027-1036) →
    // classic/src/game/Entities/Unit.cpp `Unit::GetDiminishing` (:8813) +
    // `Unit::ApplyDiminishingToDuration` (:8863)
    let dr_now = Instant::now().into_std();
    let dr_pvp = target_player_controlled && caster_player_controlled;
    let dr_friendly_cast = world.can_assist_spell(caster, target);
    let base_duration = world.sim.dbc.spell_duration_ms(spell.duration_index);
    // The holder is permanent only when its `SpellDuration.dbc` row carries the `-1` sentinel —
    // upstream sets `m_permanent` on `m_maxDuration == -1 || (m_isPassive && DurationIndex == 0)`,
    // and the passive arm is unreachable below (passive holders return early). A `DurationIndex`
    // with NO row (index 0, which no `SpellDuration.dbc` row backs) yields duration 0 and a
    // NON-permanent holder, which `Unit::_UpdateSpells` drops on the next unit update; it must not
    // be mistaken for "never expires".
    // upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::SpellAuraHolder`
    let permanent = world
        .sim
        .dbc
        .spell_duration_is_infinite(spell.duration_index);
    let diminish_level = if permanent || incoming_dr_group == spells::DiminishingGroup::None {
        spells::DIMINISHING_LEVEL_1
    } else {
        world
            .sim
            .aura
            .diminishing
            .level(target, incoming_dr_group, target.is_player(), dr_now)
    };
    // Diminished away to nothing: the victim is immune to this group for now. Upstream clears the
    // cast's aura-effect mask, so no holder is built and the hit counter is NOT raised — the
    // immunity lasts until the standing level decays. The `SPELL_MISS_IMMUNE` line is announced only
    // for a spell whose every effect slot applies an aura, exactly as `DoSpellHitOnUnit` gates it;
    // anything carrying a non-aura effect (a damaging stun) still lands that effect and simply gets
    // no aura. An all-aura cast already immune when it gathered its targets never gets here: the
    // cast lists it `SPELL_MISS_IMMUNE2` (see [`diminished_to_immunity`]), so this arm is the
    // landing-time recheck — a travelling spell's, upstream's `traveling` branch.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1034-1035) +
    // `Spell::DoSpellHitOnUnit` (:1431-1436)
    if base_duration != 0
        && diminish_level > spells::DIMINISHING_LEVEL_1
        && spells::apply_diminishing_to_duration(
            base_duration,
            incoming_dr_group,
            diminish_level,
            dr_pvp,
            dr_friendly_cast,
        ) == 0
    {
        if !spells::is_spell_with_non_aura_effect(spell) {
            let (opcode, body) =
                update::spell_log_miss(spell.id, caster, &[(target, SpellMiss::IMMUNE)]);
            world.broadcast_near_raw(caster, opcode, &body);
        }
        return;
    }
    let incoming_shapeshift = {
        // The incoming holder's per-effect-slot amounts, as `IsSimilarExistingAuraStronger` reads
        // them — a fresh holder is one stack, so the rolled value IS the per-stack amount.
        let incoming_amounts = rolled.map(|(_, value)| value.cast_signed());
        let outcome = {
            let rank_depth = |id: u32| world.chain_rank_depth(id);
            no_stack_removals(
                &world.sim.spell_store,
                spell,
                caster,
                world.sim.cast.cast_item,
                incoming_triggered_by,
                incoming_dr_group,
                incoming_amounts,
                world.sim.aura.book.of(target),
                target_player_controlled,
                &rank_depth,
            )
        };
        let incoming_shapeshift = if outcome.blocked {
            None
        } else {
            spell
                .apply_aura
                .iter()
                .position(|&kind| kind == auras::AURA_MOD_SHAPESHIFT)
                .and_then(|slot| spell.misc_value.get(slot).copied())
                .and_then(|value| u8::try_from(value).ok())
                .filter(|&form| form != 0)
        };
        let prev_pending_form = world.sim.aura.pending_shapeshift_form;
        if let Some(form) = incoming_shapeshift {
            world.sim.aura.pending_shapeshift_form = Some((target, form));
        }
        for removal in outcome.removals {
            match removal.caster {
                Some(owner) => remove_caster_aura(world, target, removal.spell, owner),
                None => remove_all_auras_of_spell(world, target, removal.spell),
            }
        }
        world.sim.aura.pending_shapeshift_form = prev_pending_form;
        if outcome.blocked {
            return;
        }
        incoming_shapeshift
    };
    // Buff/debuff polarity (the aura slot range, the client-cancelable bit, and the dispel/
    // duel-strip side) is decided over the aura effects alone — an aura-only debuff (a slow, a
    // curse, Hunter's Mark) is negative even though it deals no direct damage, while a self-buff
    // that also carries a non-aura effect aimed at the victim (Slice and Dice's dummy) stays a buff.
    // upstream: `SpellAuraHolder::IsPositive` ANDing each `Aura`'s `IsPositiveAuraEffect`.
    let positive = spells::is_positive_aura_holder(spell);
    // Every aura effect's tick period takes the spellmod owner's `SPELLMOD_ACTIVATION_TIME`
    // (Improved Fire Totems on the Fire Nova a totem casts) before the holder is built.
    let activation_modded = activation_time_template(world, caster, spell);
    let spell = activation_modded.as_ref().unwrap_or(spell);
    // A passive aura belongs in the hidden aura slot — no visible buff icon, no descriptor
    // write, no duration. Only a triggered cast reaches here with a passive spell (a player's
    // own cast of one is rejected earlier), e.g. an on-equip proc-trigger like Hand of Justice;
    // it must not appear as a do-nothing buff the player cannot dismiss. The aura still lives in
    // the book, so its stat mods and procs work. upstream: passive `SpellAuraHolder`s skip the
    // visible `UNIT_FIELD_AURA` slots.
    if spells::is_passive(spell) {
        let built = world.sim.aura.book.apply_passive_masked(
            target,
            spell,
            rolled,
            effect_mask,
            Instant::now().into_std(),
            // Bound to the item this cast came from, so the identical passive granted by a
            // SECOND worn item is its own aura rather than a swallowed re-application.
            // upstream: `CastSpell(this, enchant_spell_id, TRIGGERED_OLD_TRIGGERED, item)`.
            world.sim.cast.cast_item,
            incoming_triggered_by,
        );
        world.aura_side_effects(target, spell, true);
        refresh_aura_modifiers(world, target);
        // A passive holder runs its script's `OnApply` like any other — Ashbringer's item passive
        // (28282) casts its reaction aura here. Only a freshly built holder: the book's no-op
        // re-landing builds no `Aura` to apply.
        // upstream: `Unit::AddSpellAuraHolder` → `SpellAuraHolder::ApplyAuraModifiers(true)` →
        // `Aura::ApplyModifier` → `Aura::OnApply`, with no passive exception.
        if built {
            dispatch_new_holder_scripts(world, caster, target, spell, effect_mask);
        }
        return;
    }
    // A combo-point finisher scales its duration between the row's base and max by the points spent
    // — Slice and Dice is 6s at 0 up to 21s at 5, and Rupture 6s to 16s. Without this every finisher
    // lasts its 1-point duration no matter how many points went into it. A player caster only, and
    // only where the row actually has headroom (base != max). This runs BEFORE the SPELLMOD_DURATION
    // fold, as upstream orders it, so a duration talent scales the combo-adjusted value.
    // upstream: `CalculateSpellDuration` —
    // `duration += int32((maxduration - duration) * caster->GetComboPoints() / 5)`, inside the
    // `!HasAttribute(SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS)` block: a spell that ignores its
    // caster's modifiers lasts its base duration whatever the points.
    let combo_scaled = if caster_scales_duration(world, caster, spell) {
        let max_duration = world.sim.dbc.spell_duration_max_ms(spell.duration_index);
        spells::combo_scaled_duration(base_duration, max_duration, combo)
    } else {
        base_duration
    };
    // A SPELLMOD_DURATION never scales an infinite-duration (-1) aura — upstream skips the whole
    // mod block when `duration == -1`, so a flat-duration talent cannot make a permanent aura
    // finite. upstream: SpellMgr::CalculateSpellDuration's `duration != -1` guard.
    // The talent-modded length before any diminishing cut — `originalDuration`, which the
    // heartbeat-resist interval is measured against.
    let original_duration_ms = if permanent {
        base_duration
    } else {
        world.modded_value(caster, spell, spells::SPELLMOD_DURATION, combo_scaled)
    };
    let duration_ms = if permanent {
        base_duration
    } else {
        // The diminishing cut rides on top of the talent-modded length, as `ApplyDiminishingToDuration`
        // does: it takes the duration `AddUnitTarget` already computed and scales it in place.
        spells::apply_diminishing_to_duration(
            original_duration_ms,
            incoming_dr_group,
            diminish_level,
            dr_pvp,
            dr_friendly_cast,
        )
    };
    let caster_level = match world.sim.map.get(caster) {
        Some(Entity::Player(player)) => player.level,
        Some(Entity::Creature(creature)) => creature.level,
        // A casterless aura (no Unit caster — environmental effect or a GameObject trap) takes
        // the configured max player level, not 1. upstream:
        // `SpellAuraHolder::_AddSpellAuraHolder` —
        // `SetAuraLevel(caster ? caster->GetLevel() : CONFIG_UINT32_MAX_PLAYER_LEVEL)`.
        Some(Entity::GameObject(_)) | None => world.sim.config.server.max_player_level,
    };
    // Single-target tracking: a caster may hold only one single-target aura (Polymorph, Fear,
    // Hunter's Mark, …) at a time; casting a matching one on a new target breaks the prior one
    // off its old target. It runs AFTER the no-stack verdict, exactly as the reference orders it:
    // an application the no-stack pass refuses never reaches the tracking scan, so downranking a
    // sheep onto a target that already holds the higher rank leaves the caster's other sheep
    // standing. upstream: `Unit::AddSpellAuraHolder` (the `TRACK_AURA_TYPE_SINGLE_TARGET` scan over
    // `GetTrackedAuraTargets`, placed between the `RemoveNoStackAurasDueToAuraHolder` call and
    // `_AddSpellAuraHolder`).
    evict_prior_single_target_aura(world, caster, target, spell);
    // The landing raises the group's counter, so the NEXT one of its kind is diminished. Gated on
    // the same `IsSubjectToDiminishingLevels` the duration cut used, which is why a player's
    // Polymorph on a mob never starts a ladder while the same spell on a player does.
    // upstream: classic/src/game/Spells/Spell.cpp `Spell::DoSpellHitOnUnit` (:1439-1441)
    if spells::is_subject_to_diminishing_levels(incoming_dr_group, dr_pvp) {
        world
            .sim
            .aura
            .diminishing
            .increment(target, incoming_dr_group, dr_pvp, dr_now);
    }
    let stacks_across_casters = spells::stacks_across_casters(spell, target_player_controlled);
    // The current-health half of the Last Stand / Warchief's Blessing arm reads the health the
    // holder stood at, and the amount of any holder this application replaces, before the book
    // and the maximum move.
    let health_before = world.sim.map.get(target).map_or(0, Entity::health);
    let health_shift_replaced =
        health_shift_replaced(world, target, spell, caster, stacks_across_casters);
    let application = auras::Application {
        effect_mask,
        target,
        caster,
        spell,
        positive,
        duration_ms,
        rolled,
        caster_level,
        stacks_across_casters,
        // The item the landing cast came from, if any — binds the aura to it for per-item removal.
        // upstream: the `SpellAuraHolder` constructor's `castItem` argument, taken from `m_CastItem`.
        cast_item: world.sim.cast.cast_item,
        triggered_by: incoming_triggered_by,
        diminish_group: incoming_dr_group,
    };
    if let Some(applied) =
        world
            .sim
            .aura
            .book
            .apply_holder(&application, permanent, Instant::now().into_std())
    {
        // An area-aura copy runs on its caster's remaining time, not its own spell's duration.
        // upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update`
        // (`holder->SetAuraDuration(GetAuraDuration())`)
        let applied = match world.sim.aura.area_copy_remaining.take() {
            Some(AreaCopyRemaining(remaining)) => {
                world.sim.aura.book.set_remaining(
                    target,
                    spell.id,
                    caster,
                    remaining,
                    Instant::now().into_std(),
                );
                auras::Applied {
                    slot: applied.slot,
                    duration_ms: remaining.map_or(0, |left| {
                        u32::try_from(left.as_millis()).unwrap_or(u32::MAX)
                    }),
                }
            }
            None => applied,
        };
        let pairs = auras::slot_fields(world.sim.aura.book.of(target), applied.slot);
        world.broadcast_raw_near(target, &pairs);
        // A NEGATIVE, finite holder whose hit roll memorised a resist chance (a
        // `SPELL_ATTR_HEARTBEAT_RESIST` crowd control) gets its early-break schedule; any other
        // application of the same holder starts clean.
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::DoSpellHitOnUnit` (:1483-1488)
        let heartbeat_key = (target, spell.id, caster);
        world.sim.aura.heartbeat_resist.remove(&heartbeat_key);
        let heartbeat_chance = world
            .sim
            .cast
            .heartbeat_chances
            .get(&target)
            .copied()
            .unwrap_or(0);
        if !permanent && original_duration_ms > 0 && heartbeat_chance > 0 && !positive {
            world.sim.aura.heartbeat_resist.insert(
                heartbeat_key,
                HeartbeatResist::new(
                    heartbeat_chance,
                    original_duration_ms,
                    diminish_level,
                    Instant::now(),
                ),
            );
        }
        // The holder joins its diminishing group's stack, which freezes the group's decay for as
        // long as the crowd control actually holds. It comes back off in [`on_aura_removed`], and
        // the 15-second window runs from THAT moment.
        // upstream: classic/src/game/Spells/SpellAuras.cpp
        // `SpellAuraHolder::_AddSpellAuraHolder` (:5297-5299)
        if incoming_dr_group != spells::DiminishingGroup::None {
            world
                .sim
                .aura
                .diminishing
                .note_aura(target, incoming_dr_group, true, dr_now);
        }
        world.aura_side_effects(target, spell, true);
        note_per_second_cost(world, target, caster, spell, permanent, applied.duration_ms);
        super::party_area_aura::note_party_area_holder(world, target, caster, spell);
        // The holder's own client shows the countdown (permanent auras included, with -1) — but
        // only for a visible slot; a hidden-slot overflow aura (0xFF) has no client field to
        // update, matching the oracle's `if (slot < MAX_AURAS) UpdateAuraDuration()`.
        if applied.slot != auras::PASSIVE_SLOT {
            send_aura_duration(world, target, applied.slot, applied.duration_ms);
        }
        refresh_aura_modifiers(world, target);
        shift_health_on_apply(
            world,
            target,
            spell.id,
            health_before,
            health_shift_replaced,
        );
        if spell.aura_interrupt_flags & STANDING_CANCELS != 0 {
            world.set_stand_state(target, UNIT_STAND_STATE_SIT, false);
        }
        // Player buffs survive a relog — but only the ones the reference persists: a channeled
        // holder dies with its channel, a single-target one belongs to its caster's tracking, and a
        // leave-world one is stripped by the very teleport that would reload it. Saving those makes
        // a relog resurrect an aura that should be gone.
        //
        // The gate also covers passive holders, which matters now that an item-cast aura is
        // identified by its item: a restored copy carries no item binding, so it would sit ALONGSIDE
        // the copy re-derived from the gear and double its stats. In this port they never reach here
        // anyway — the passive branch above returns early — so that clause states the reference's
        // rule rather than fixing a live leak.
        // upstream: `Player::_SaveAuras`'s `SpellAuraHolder::IsSaveToDbHolder` gate.
        if target.is_player()
            && is_save_to_db_holder(spell)
            && is_save_to_db_aura(spell, caster, target)
        {
            let (pool, counter, spell_id_saved, caster_raw) = (
                world.sim.pool.clone(),
                target.counter(),
                spell.id,
                caster.raw(),
            );
            let values = [rolled[0].1, rolled[1].1, rolled[2].1];
            let remaining = applied.duration_ms;
            // The holder as it now stands — a stacking re-application has just raised its count.
            let state = world
                .sim
                .aura
                .book
                .of(target)
                .iter()
                .find(|aura| {
                    aura.spell == spell.id && aura.slot == applied.slot && aura.caster == caster
                })
                .map(|aura| aura.holder_state(spell))
                .unwrap_or_default();
            crate::persist::submit(u64::from(counter), async move {
                if let Err(err) = entities::save_aura(
                    &pool,
                    counter,
                    spell_id_saved,
                    caster_raw,
                    values,
                    remaining,
                    state,
                    effect_mask,
                )
                .await
                {
                    tracing::error!(counter, spell_id_saved, ?err, "could not save aura");
                }
            });
        }
        // The holder's spell-specific boost package rides the aura in (Bestial Wrath's pet
        // immunities). upstream: `SpellAuraHolder::HandleSpellSpecificBoosts(true)`.
        spell_specific_boosts(world, target, spell.id, true);
        // The Zandalarian trinket dummies cast their stacking buff as they land.
        zandalarian_trinket_dummy(world, caster, target, spell.id, true);
        dispatch_new_holder_scripts(world, caster, target, spell, effect_mask);
    } else if incoming_shapeshift.is_some() {
        // Fallback: if the incoming shapeshift holder unexpectedly failed to apply (e.g. full aura
        // book) after `no_stack_removals` stripped the prior stance, reconcile `shapeshift_form`
        // and `UNIT_FIELD_BYTES_1` with the surviving aura book.
        let active = world.active_shapeshift_form(target);
        let broadcast = if let Some(Entity::Player(player)) = world.sim.map.get_mut(target)
            && player.shapeshift_form != active
        {
            player.shapeshift_form = active;
            Some((player.stand_state, player.vis_flags))
        } else {
            None
        };
        if let Some((stand, vis)) = broadcast {
            let (opcode, body) = update::unit_bytes1_update(target, stand, active, vis);
            world.broadcast_near_raw(target, opcode, &body);
        }
    }
}

/// Hands a freshly built holder to its native `AuraScript`: a script that plugs into a pipeline
/// location (Shatter's crit, Blessing of Light's heal) is registered there, the holder's landing
/// position is filed as the script storage, and each `Aura` the holder carries runs its `OnApply`
/// (Noxxion's split + unselectable, Ashbringer's reaction aura). Visible and passive holders alike.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:676-691) →
/// `Aura::OnApply` (:6128), with `RegisterScriptedLocationAura` and `AuraScript::OnAuraInit`
fn dispatch_new_holder_scripts(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    effect_mask: u8,
) {
    // A native aura script reacts to its aura landing (Noxxion's split + unselectable) and,
    // if it plugs into any pipeline location (Shatter's crit, Blessing of Light's heal),
    // the engine auto-registers the holder there — the C++ `RegisterScriptedLocationAura`
    // folded into the dispatch. upstream: `AuraScript::OnApply(apply = true)`.
    let registry = world.sim.script_services.registry.clone();
    if let Some(script) = registry.aura_script(spell.id) {
        register_scripted_locations(
            &mut world.sim.scripts.location_auras,
            target,
            spell.id,
            script.scripted_locations(),
        );
        // The per-aura script storage: where the holder stood as the aura FIRST landed. Written
        // for every script-bound aura and dropped in `on_aura_removed`. Deliberately
        // `or_insert`: the C++ storage is owned by the `Aura` object, which a re-application
        // does not replace (`Unit::AddSpellAuraHolder` folds the newcomer into the standing
        // holder via `ModStackAmount` and discards it), so the anchor of a stacking aura stays
        // at the first stack — which is the whole point for Lefty's technique, whose applier
        // re-lands five times over five seconds.
        // upstream: `AuraScript::OnAuraInit` → `aura->SetScriptStorage(…GetTarget()->GetPosition())`.
        if let Some(at) = world.sim.map.get(target).map(Entity::position) {
            world
                .sim
                .aura
                .apply_positions
                .entry((target, spell.id))
                .or_insert((at.x, at.y, at.z));
        }
        // One `OnApply` per `Aura` the holder was built with, in effect order.
        // upstream: `Aura::ApplyModifier` (:676-691) → `Aura::OnApply` (:6128), per Aura.
        for eff_index in spells::aura_effect_indices(spell, effect_mask) {
            let mut ctx = ScriptCtx {
                task: world,
                me: target,
            };
            script.on_apply(&mut ctx, caster, eff_index);
        }
    }
}

/// Whether `CalculateSpellDuration` scales `spell`'s duration by `caster`'s combo points: a player
/// caster, and a spell without `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS` (whose whole caster block —
/// combo points and `SPELLMOD_DURATION` alike — upstream skips). The spellmod half of that gate
/// lives in `apply_spell_mods`' own first test.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `CalculateSpellDuration` (:80-85)
fn caster_scales_duration(
    world: &MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> bool {
    spell.attributes_ex3 & spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS == 0
        && matches!(world.sim.map.get(caster), Some(Entity::Player(_)))
}

/// Whether diminishing returns have already made `diminish_target` immune to `spell` from this
/// caster at target-gathering time: the cast can diminish, its duration on the target is positive,
/// and the target's standing level for the spell's group is `DIMINISHING_LEVEL_IMMUNE` with the
/// diminished duration cut to zero. `AddUnitTarget` then strikes every aura effect off the
/// target's `effectHitMask` — which, for a spell made of auras alone, is the `SMSG_SPELL_GO`'s
/// `SPELL_MISS_IMMUNE2` rewrite.
///
/// `reflected` is the bounced-back case, where `diminish_target` is the caster itself:
/// `ApplyDiminishingToDuration`'s friendly-cast skip does not apply to it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1022-1038) over
/// `Spell::CanSpellDiminish` (:1655), `SpellMgr::CalculateSpellDuration` and
/// classic/src/game/Entities/Unit.cpp `Unit::GetDiminishing` (:8813) +
/// `Unit::ApplyDiminishingToDuration` (:8863)
pub(crate) fn diminished_to_immunity(
    world: &mut MapState,
    caster: ObjectGuid,
    diminish_target: ObjectGuid,
    spell: &spells::SpellTemplate,
    reflected: bool,
) -> bool {
    let player_controlled =
        |world: &MapState, unit: ObjectGuid| {
            world.sim.map.get(unit).is_some_and(|entity| {
                entity.unit_flags() & entities::UNIT_FLAG_PLAYER_CONTROLLED != 0
            })
        };
    let caster_player_controlled = player_controlled(world, caster);
    if !spells::can_spell_diminish(caster_player_controlled, spell.id) {
        return false;
    }
    // `CalculateSpellDuration(m_spellInfo, m_caster, target)`: the `-1` of a permanent spell is
    // not `> 0`, and neither is a spell with no duration at all.
    if world
        .sim
        .dbc
        .spell_duration_is_infinite(spell.duration_index)
    {
        return false;
    }
    let base_duration = world.sim.dbc.spell_duration_ms(spell.duration_index);
    let combo_scaled = if caster_scales_duration(world, caster, spell) {
        let combo = match world.sim.combo.get(&caster) {
            Some(&(_, points)) => points,
            None => 0,
        };
        let max_duration = world.sim.dbc.spell_duration_max_ms(spell.duration_index);
        spells::combo_scaled_duration(base_duration, max_duration, combo)
    } else {
        base_duration
    };
    let effect_duration =
        world.modded_value(caster, spell, spells::SPELLMOD_DURATION, combo_scaled);
    if effect_duration == 0 {
        return false;
    }
    // `m_triggeredByAuraSpell != nullptr || (m_IsTriggeredSpell && m_CastItem)`.
    let triggered = world
        .sim
        .cast
        .triggered_by_aura
        .contains_key(&(caster, spell.id))
        || (world.sim.cast.triggered && world.sim.cast.cast_item.is_some());
    let group = spells::diminishing_group_for_spell(spell, triggered);
    if group == spells::DiminishingGroup::None {
        return false;
    }
    let level = world.sim.aura.diminishing.level(
        diminish_target,
        group,
        diminish_target.is_player(),
        Instant::now().into_std(),
    );
    if level != spells::DIMINISHING_LEVEL_IMMUNE {
        return false;
    }
    let pvp = player_controlled(world, diminish_target) && caster_player_controlled;
    let friendly_cast = !reflected && world.can_assist_spell(caster, diminish_target);
    spells::apply_diminishing_to_duration(effect_duration, group, level, pvp, friendly_cast) == 0
}

/// One holder the no-stack pass decided to drop.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder` (its
/// `RemoveAurasByCasterSpell` / `RemoveAurasDueToSpell` calls)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoStackRemoval {
    /// The spell whose holder(s) go.
    pub(crate) spell: u32,
    /// `Some(caster)` scopes the removal to that caster's holder (`RemoveAurasByCasterSpell`);
    /// `None` drops every holder of the spell (`RemoveAurasDueToSpell`).
    pub(crate) caster: Option<ObjectGuid>,
}

/// What the no-stack pass decided.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct NoStackOutcome {
    /// Holders to drop, in reference order. Always empty when `blocked` is set: the reference
    /// removes as it walks and returns `false` the moment it meets a stronger existing aura, so a
    /// refused holder has already stripped the holders walked before it. That is an upstream bug,
    /// fixed here — see `UPSTREAM_BUGS.md` (A refused aura still strips the auras it would have
    /// replaced).
    pub(crate) removals: Vec<NoStackRemoval>,
    /// The incoming holder is refused — a stronger, or higher-ranked, existing aura wins
    /// (`RemoveNoStackAurasDueToAuraHolder` returned `false`).
    pub(crate) blocked: bool,
}

impl NoStackOutcome {
    /// The incoming holder is refused and displaces nothing — the removals the walk queued before
    /// meeting the stronger aura are dropped with it (`UPSTREAM_BUGS.md` (A refused aura still strips
    /// the auras it would have replaced)).
    fn refused() -> Self {
        Self {
            removals: Vec::new(),
            blocked: true,
        }
    }
}

/// Which of the target's existing holders the incoming one displaces, and whether it is refused.
///
/// The reference walks every holder on the target and asks two questions per pair: is the pair
/// UNIQUE (the same spell with `SPELL_ATTR_EX_AURA_UNIQUE`, or two members of an exclusive
/// `spell_group`, or two ranks of one chain from the same caster), and is it STACKABLE (the
/// `SpellStacker` rule table over the two templates). Either "unique" or "not stackable" means the
/// existing holder goes — unless it is the stronger of the two, in which case the incoming
/// application is refused instead and the cast lands with no aura.
///
/// `rank_depth` is `MapState::chain_rank_depth`, threaded in so the pass stays a pure function of
/// spell data and the target's holders.
///
/// `triggered_by` and `dr_group` are the incoming holder's two cast-time facts (see
/// [`auras::ActiveAura::triggered_by`] / [`auras::ActiveAura::diminish_group`]); neither can be
/// recomputed from spell data here, which is why they are threaded in.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
#[expect(
    clippy::too_many_arguments,
    reason = "one reference function's inputs, kept explicit so the pass stays pure"
)]
#[expect(
    clippy::too_many_lines,
    reason = "one holder-walk mirroring the reference block for block"
)]
pub(crate) fn no_stack_removals(
    store: &spells::SpellStore,
    spell: &spells::SpellTemplate,
    caster: ObjectGuid,
    cast_item: Option<ObjectGuid>,
    triggered_by: Option<u32>,
    dr_group: spells::DiminishingGroup,
    incoming: [i32; spells::MAX_EFFECT_INDEX],
    existing: &[auras::ActiveAura],
    target_player_controlled: bool,
    rank_depth: &dyn Fn(u32) -> u32,
) -> NoStackOutcome {
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` — the party-aura exemption in the passive filter.
    const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
    let mut out = NoStackOutcome::default();
    // Passive special case: a passive that grants no aura at all is stackable with its own ranks,
    // and the whole pass is skipped for it.
    if spells::is_passive(spell) && spells::is_passive_spell_stackable_with_ranks(spell) {
        return out;
    }
    // The same-spell holder `AuraBook::apply_holder` refreshes in place is the one the reference's
    // own same-spell-id loop already removed (or stacked) BEFORE this pass runs, so it must not be
    // re-judged here — the rule table would call a buff unstackable with itself and evict the
    // holder the refresh is about to reuse.
    // upstream: `Unit::AddSpellAuraHolder` (the `GetSpellAuraHolderBounds` loop ahead of the call)
    let refreshes_across_casters = spells::stacks_across_casters(spell, target_player_controlled);
    // A stacking spell re-applied by the same caster returns early from `AddSpellAuraHolder`
    // (`ModStackAmount` + `return false`), so this pass never runs for it.
    if spell.stack_amount != 0
        && existing
            .iter()
            .any(|aura| aura.spell == spell.id && aura.caster == caster)
    {
        return out;
    }
    let data = store.spell_group(spell.id);
    // The reference walks a `std::multimap` keyed by spell id and restarts it after every removal,
    // which amounts to one pass in spell-id order; our book is a vector in application order.
    let mut order: Vec<usize> = (0..existing.len()).collect();
    order.sort_by_key(|&i| existing.get(i).map_or(0, |aura| aura.spell));

    for index in order {
        let Some(holder) = existing.get(index) else {
            continue;
        };
        let Some(existing_proto) = store.get(holder.spell) else {
            continue;
        };
        let existing_spell_id = existing_proto.id;
        // Already dropped earlier in this pass (a spell-wide removal takes every caster's holder).
        if out.removals.iter().any(|removal| {
            removal.spell == existing_spell_id
                && (removal.caster.is_none() || removal.caster == Some(holder.caster))
        }) {
            continue;
        }
        // The holder the refresh path owns (see above).
        if existing_spell_id == spell.id && (!refreshes_across_casters || holder.caster == caster) {
            continue;
        }
        let existing_data = store.spell_group(existing_spell_id);
        let own = holder.caster == caster;
        let another_rank = store.is_spell_another_rank_of_spell(spell.id, existing_spell_id);

        // Early checks that this is a passive non-stackable spell. Experimental upstream: passive
        // abilities do not stack with themselves.
        if spells::is_passive(existing_proto)
            && (spell.id != existing_spell_id
                || spell.attributes & spells::SPELL_ATTR_IS_ABILITY == 0)
        {
            // Passive non-stackable spells are non-stackable only for the same caster —
            // experimental upstream: party passive auras are excluded from this.
            if !own && !spell.effect.contains(&EFFECT_APPLY_AREA_AURA_PARTY) {
                continue;
            }
            // ... and only against another rank of the same spell.
            if !another_rank {
                continue;
            }
        }

        // An aura must not remove the aura that triggered it, in EITHER direction: the existing
        // holder was triggered by the incoming spell, or the incoming holder was triggered by the
        // existing one.
        // upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
        // (:4988-4991, "prevent triggering aura of removing aura that triggered it")
        if holder.triggered_by == Some(spell.id) || triggered_by == Some(existing_spell_id) {
            continue;
        }

        let mut unique = false;
        let mut personal = false;
        if spell.id == existing_spell_id {
            unique = spell.attributes_ex & spells::SPELL_ATTR_EX_AURA_UNIQUE != 0;
        }
        if let (Some(data), Some(existing_data)) = (data, existing_data)
            && data.mask & existing_data.mask != 0
        {
            personal = matches!(data.rule, spells::SpellGroupRule::UniquePerCaster);
            unique = personal || matches!(data.rule, spells::SpellGroupRule::Unique);
        }

        // Any existing holder from the SAME diminishing-returns group is treated as unique — two
        // stuns of one bucket cannot coexist. `DIMINISHING_NONE` (no bucket) and
        // `DIMINISHING_LIMITONLY` (a duration cap, not a real group) are both excluded, and an
        // already-unique pair skips the test.
        // upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
        // (:5006-5012)
        let mut diminished = false;
        if !unique
            && dr_group != spells::DiminishingGroup::None
            && dr_group != spells::DiminishingGroup::LimitOnly
        {
            diminished = dr_group == holder.diminish_group;
            unique = diminished;
        }

        let stackable = if own {
            store.is_spell_stackable_with_spell(spell, existing_proto, target_player_controlled)
        } else {
            store.is_spell_stackable_with_spell_for_different_casters(
                spell,
                existing_proto,
                another_rank,
                target_player_controlled,
            )
        };

        // Remove only own auras when multiranking.
        if !unique && own && stackable && another_rank {
            // Check for the same item source (this is what lets two weapon enchants coexist).
            if let Some(item) = cast_item
                && holder.cast_item != Some(item)
            {
                continue;
            }
            unique = true;
            personal = true;
        }

        if unique || !stackable {
            // A holder cast by a TALENT's trigger effect spares anything that talent itself
            // modifies — the talent's spellmod slots reaching the existing spell is the test.
            // Skipped for a pair that is already unique.
            // upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
            // (:5030-5031, `IsSpellCanAffectSpell(triggeredBy, existingSpellProto)`)
            if !unique
                && let Some(trigger_source) = triggered_by
                && store.is_spell_can_affect_spell(trigger_source, existing_proto)
            {
                continue;
            }
            if !own && personal && stackable {
                continue;
            }
            if !spells::is_spell_with_caster_source_targets_only(spell)
                && !spells::is_spell_with_caster_source_targets_only(existing_proto)
            {
                // A holder cannot remove a stronger — or higher-ranked — aura that is not its own.
                if similar_existing_stronger(
                    &SimilarAuraHolder {
                        spell,
                        amounts: incoming,
                    },
                    &SimilarAuraHolder {
                        spell: existing_proto,
                        amounts: holder_effect_amounts(existing_proto, holder),
                    },
                ) {
                    return NoStackOutcome::refused();
                }
                if !diminished
                    && another_rank
                    && rank_depth(existing_spell_id) > rank_depth(spell.id)
                {
                    return NoStackOutcome::refused();
                }
            }
            out.removals.push(NoStackRemoval {
                spell: existing_spell_id,
                caster: (personal && stackable).then_some(caster),
            });
        }
    }
    out
}

/// One existing holder's per-effect-SLOT per-stack amounts, as `IsSimilarExistingAuraStronger`
/// reads them (`aura->GetModifier()->m_amount / int32(aura->GetStackAmount())`, and `0` for a slot
/// the holder carries no aura on).
///
/// The book stores a holder's live effects as two flat lists — periodic ticks and stat-style
/// modifiers — each appended in effect-slot order by `parse_aura_effects`, which routes an aura
/// kind to exactly one of the two. Walking the template's aura slots and taking the next unconsumed
/// entry of that kind therefore recovers the slot each amount came from.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger`
pub(super) fn holder_effect_amounts(
    proto: &spells::SpellTemplate,
    aura: &auras::ActiveAura,
) -> [i32; spells::MAX_EFFECT_INDEX] {
    let stacks = aura.stacks.max(1);
    let per_stack = i32::try_from(stacks).unwrap_or(1);
    let mut amounts = [0_i32; spells::MAX_EFFECT_INDEX];
    let (mut next_periodic, mut next_modifier) = (0_usize, 0_usize);
    for (slot, amount) in amounts.iter_mut().enumerate() {
        let kind = proto.apply_aura.get(slot).copied().unwrap_or(0);
        if kind == 0 {
            continue;
        }
        match (
            aura.periodic.get(next_periodic),
            aura.modifiers.get(next_modifier),
        ) {
            (Some(&(periodic_kind, value, ..)), _) if periodic_kind == kind => {
                *amount = (value / stacks).cast_signed();
                next_periodic += 1;
            }
            (_, Some(&(modifier_kind, _, value))) if modifier_kind == kind => {
                *amount = value / per_stack;
                next_modifier += 1;
            }
            _ => {}
        }
    }
    amounts
}

/// Removes every holder of `spell` on `holder`, whoever cast it — the reference drops the whole
/// spell-id bucket, which for a cross-caster-stackable aura is more than one holder.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasDueToSpell`
pub(crate) fn remove_all_auras_of_spell(world: &mut MapState, holder: ObjectGuid, spell: u32) {
    let count = world
        .sim
        .aura
        .book
        .of(holder)
        .iter()
        .filter(|aura| aura.spell == spell)
        .count();
    for _ in 0..count {
        remove_aura(world, holder, spell);
    }
}

/// Sheds every aura on `unit` that [`spells::is_removed_on_evade`] does not spare — the sweep a
/// creature runs as it drops out of combat. A spell the store does not know is kept: upstream
/// reads the predicate off the holder's own `SpellEntry`, which always exists, so "no template"
/// is a port-side condition with no reference behaviour to copy and the conservative answer is to
/// leave the aura alone.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAllAurasOnEvade`
pub(crate) fn remove_all_auras_on_evade(world: &mut MapState, unit: ObjectGuid) {
    let doomed: Vec<(u32, ObjectGuid)> = world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .filter(|aura| {
            world
                .sim
                .spell_store
                .get(aura.spell)
                .is_some_and(spells::is_removed_on_evade)
        })
        .map(|aura| (aura.spell, aura.caster))
        .collect();
    for (spell, caster) in doomed {
        remove_caster_aura(world, unit, spell, caster);
    }
}

/// `AURA_INTERRUPT_FLAG_ACTION`: removed by any cast, at the cast's start. upstream: SpellDefines.h.
pub(crate) const AURA_INTERRUPT_FLAG_ACTION: u32 = 0x0000_0004;
/// `AURA_INTERRUPT_FLAG_ITEM_USE`: removed by a client cast from an item, at the cast's start.
/// upstream: SpellDefines.h (:375).
pub(crate) const AURA_INTERRUPT_FLAG_ITEM_USE: u32 = 0x0000_2000;
/// `AURA_INTERRUPT_FLAG_ACTION_LATE`: removed by any cast, once it has gone off. upstream:
/// SpellDefines.h.
pub(crate) const AURA_INTERRUPT_FLAG_ACTION_LATE: u32 = 0x0001_0000;
/// `AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS` (bit 23): removed by a battleground flag pickup or
/// return and by a spell listing another flagged player's unit. upstream: SpellDefines.h.
pub(crate) const AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS: u32 = 0x0080_0000;

/// Strips the auras `unit`'s own cast of `cast` ends: every holder whose `AuraInterruptFlags` carry
/// `flag` (`ACTION` at the cast's start, `ACTION_LATE` once it has gone off) — Feign Death, Stealth,
/// Prowl, Shadowmeld, the Invisibility potions, the quest disguises. Three holders survive:
///
/// * the one this very spell put on the caster itself (casting Stealth does not end Stealth);
/// * a stealth-dispel holder (`DISPEL_STEALTH`), when the cast is `ALLOW_WHILE_STEALTHED` (Sap,
///   Pick Pocket, Distract);
/// * an invisibility-dispel holder (`DISPEL_INVISIBILITY`), when the cast is
///   `ALLOW_WHILE_INVISIBLE`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasOnCast` (:5253-5277)
pub(crate) fn remove_auras_on_cast(
    world: &mut MapState,
    unit: ObjectGuid,
    flag: u32,
    cast: &spells::SpellTemplate,
) {
    /// `DISPEL_STEALTH`. upstream: SharedDefines.h `DispelType`.
    const DISPEL_STEALTH: u32 = 5;
    /// `DISPEL_INVISIBILITY`. upstream: SharedDefines.h `DispelType`.
    const DISPEL_INVISIBILITY: u32 = 6;
    let keeps_stealth = cast.attributes_ex & spells::SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED != 0;
    let keeps_invisibility =
        cast.attributes_ex2 & spells::SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE != 0;
    let doomed: Vec<(u32, ObjectGuid)> = world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .filter(|aura| aura.interrupt_flags & flag != 0)
        .filter(|aura| aura.spell != cast.id || aura.caster != unit)
        .filter(|aura| {
            let dispel = world
                .sim
                .spell_store
                .get(aura.spell)
                .map_or(0, |template| template.dispel);
            let spared = (keeps_stealth && dispel == DISPEL_STEALTH)
                || (keeps_invisibility && dispel == DISPEL_INVISIBILITY);
            !spared
        })
        .map(|aura| (aura.spell, aura.caster))
        .collect();
    for (spell, caster) in doomed {
        remove_caster_aura(world, unit, spell, caster);
    }
}

/// Removes only `caster`'s holder of `spell` on `holder`, leaving other casters' copies alone.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasByCasterSpell` — whose remove
/// mode defaults to `AURA_REMOVE_BY_DEFAULT`, which is also what `RemoveAllAurasOnEvade` passes.
pub(crate) fn remove_caster_aura(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
) {
    remove_caster_aura_with_mode(
        world,
        holder,
        spell,
        caster,
        scripts::AuraRemoveMode::Default,
    );
}

/// [`remove_caster_aura`] naming the reason the aura went, which the script hook hears.
pub(crate) fn remove_caster_aura_with_mode(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
    mode: scripts::AuraRemoveMode,
) {
    let Some(aura) = world
        .sim
        .aura
        .book
        .remove_caster_spell(holder, spell, caster)
    else {
        return;
    };
    let pairs = auras::clear_fields(world.sim.aura.book.of(holder), aura.slot);
    world.broadcast_raw_near(holder, &pairs);
    shift_health_on_remove(world, holder, &aura);
    if !aura.modifiers.is_empty() {
        refresh_aura_modifiers(world, holder);
    }
    forget_saved_aura(world, holder, aura.spell, aura.caster);
    on_aura_removed(
        world,
        holder,
        aura.spell,
        aura.caster,
        aura.diminish_group,
        aura.effect_mask,
    );
    dispatch_aura_script_removal(
        world,
        holder,
        aura.spell,
        aura.caster,
        mode,
        aura.effect_mask,
    );
    world.revert_charm_if_ended(holder);
    world.revert_scale_if_ended(holder, &aura);
}

/// Breaks the caster's prior single-target aura off its old target when a matching single-target
/// spell is cast on a different target (one Polymorph/Fear/Hunter's Mark per caster). Derives the
/// caster's tracked single-target auras from live aura state and removes any that
/// [`SpellStore::is_single_target_spells`] matches the incoming `spell` and that sit on a target
/// other than the new one.
///
/// upstream: `Unit::AddSpellAuraHolder` (the `TRACK_AURA_TYPE_SINGLE_TARGET` removal loop).
pub(crate) fn evict_prior_single_target_aura(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
) {
    if !spells::is_single_target_spell(spell) {
        return;
    }
    let to_remove: Vec<(ObjectGuid, u32)> = world
        .sim
        .aura
        .book
        .auras_cast_by(caster)
        .into_iter()
        .filter(|&(prior_target, prior_spell)| {
            prior_target != target
                && world.sim.spell_store.get(prior_spell).is_some_and(|prior| {
                    world.sim.spell_store.is_single_target_spells(prior, spell)
                })
        })
        .collect();
    for (prior_target, prior_spell) in to_remove {
        remove_aura(world, prior_target, prior_spell);
    }
}

/// Re-derives a player's aura-modified fields (stats, armor, attack power) from base + active
/// modifiers and broadcasts the changed values.
///
/// upstream: the `Aura::HandleAuraMod*` handlers recompute on apply/remove; we recompute the
/// whole set, which is equivalent and simpler.
pub(crate) fn refresh_aura_modifiers(world: &mut MapState, unit: ObjectGuid) {
    let Some(before) = world
        .sim
        .map
        .get(unit)
        .map(|entity| (entity.health(), entity.max_health()))
    else {
        return;
    };
    refresh_aura_stat_modifiers(world, unit);
    keep_health_ratio(world, unit, before);
}

/// The `UNIT_FIELD_RESISTANCES[school index + 1]` word of `unit` (holy … arcane, `index` 0..6):
/// its `BASE_VALUE` (`base` — worn gear for a player, the template column for a creature) plus the
/// base-resistance auras, scaled by `BASE_PCT`, plus the additive and exclusive resistance auras,
/// scaled by `TOTAL_PCT`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalResistanceValue` —
/// `((BASE_VALUE × BASE_PCT) + TOTAL_VALUE) × TOTAL_PCT`, fed by `HandleAuraModResistance` /
/// `HandleModResistancePercent` / `HandleModBaseResistance` (`misc & (1 << i)`)
pub(crate) fn school_resistance_field(
    world: &MapState,
    unit: ObjectGuid,
    index: usize,
    base: i32,
) -> u32 {
    const MOD_RESISTANCE: u32 = 22;
    const MOD_RESISTANCE_PCT: u32 = 101;
    // misc is a school bitmask, so a multi-school aura touches every set school — match it
    // with the masked sum the combat path (`victim_resistance`) already uses.
    let school_bit = 1 << (index + 1);
    // The additive resistance pool (`MOD_RESISTANCE` 22) plus the exclusive (best-of)
    // `MOD_RESISTANCE_EXCLUSIVE` 143 contribution — paladin Resistance Auras, shaman
    // Resistance Totems, Mark of the Wild, resistance potions/elixirs all use 143. These are
    // `TOTAL_VALUE`; the worn gear is `BASE_VALUE` and is what `BASE_PCT` scales.
    let flat = world
        .sim
        .aura
        .book
        .modifier_total_masked(unit, MOD_RESISTANCE, school_bit)
        + world
            .sim
            .aura
            .book
            .resistance_exclusive_masked(unit, school_bit);
    // Stacked resistance-percent auras multiply, like the TOTAL_PCT stat slot.
    let pct = total_pct_product(masked_amounts(
        world.sim.aura.book.of(unit),
        MOD_RESISTANCE_PCT,
        school_bit,
    ));
    // `SPELL_AURA_MOD_BASE_RESISTANCE` (83) shares the BASE_VALUE slot with the worn gear, so
    // the paperdoll agrees with `victim_resistance`. upstream: `Aura::HandleModBaseResistance`.
    let base = base.saturating_add(base_resistance_flat(
        world.sim.aura.book.of(unit),
        school_bit,
    ));
    let base_pct = base_resistance_pct(world.sim.aura.book.of(unit), school_bit);
    u32::try_from(resistance_chain(base, base_pct, flat, pct)).unwrap_or(0)
}

/// A player's aura-derived stat words, as `UpdateAllStats` leaves them on the live unit: the five
/// stats with their positive/negative modifier split, armor, the six school resistances and the
/// melee and ranged attack-power trios.
pub(crate) struct PlayerStatWords {
    /// Strength, agility, stamina, intellect, spirit, each through its full modifier chain.
    pub(crate) stats: [u32; 5],
    /// The gear+enchant+buff portion above the naked race/class stat.
    pub(crate) pos_stats: [u32; 5],
    /// The portion below it.
    pub(crate) neg_stats: [u32; 5],
    /// `UNIT_FIELD_RESISTANCES[0]`.
    pub(crate) armor: u32,
    /// The melee then ranged `(field, value)` attack-power trios.
    pub(crate) attack_power: Vec<(u16, u32)>,
    /// Holy … arcane.
    pub(crate) resistances: [u32; 6],
}

/// [`PlayerStatWords`] for `unit`, or `None` for a non-player.
///
/// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateAllStats` (`UpdateStats`,
/// `UpdateArmor`, `UpdateResistances`, `UpdateAttackPowerAndDamage`)
pub(crate) fn player_stat_words(world: &MapState, unit: ObjectGuid) -> Option<PlayerStatWords> {
    // Stat indices, upstream `Stats` enum: 0 str, 1 agi, 2 sta, 3 int, 4 spi.
    let Some(Entity::Player(player)) = world.sim.map.get(unit) else {
        return None;
    };
    // Item-template stats share BASE_VALUE with the race/class base; enchant stats are TOTAL_VALUE.
    // upstream: `_ApplyItemBonuses` versus `ApplyEnchantment`.
    let base = player.equipped_template_stats();
    let enchant = player.equipped_enchant_stats();
    let base_rc = player.stats;
    let gear_resist = player.equipped_resistances();
    // Each stat runs the full BASE_VALUE→BASE_PCT→TOTAL_VALUE→TOTAL_PCT chain. upstream:
    // HandleStatModifier ordering (see [`MapState::effective_stat`]).
    let stat = |index, base, enchant| world.sim.aura.effective_stat(unit, index, base, enchant);
    let stats = [
        stat(0, base.strength, enchant.strength),
        stat(1, base.agility, enchant.agility),
        stat(2, base.stamina, enchant.stamina),
        stat(3, base.intellect, enchant.intellect),
        stat(4, base.spirit, enchant.spirit),
    ];
    // Armor = agility x 2 + worn gear + flat physical-resistance modifiers.
    let armor = world.victim_armor(unit);
    // School resistances: worn gear/enchants plus per-school resistance-mod auras. The aura
    // misc value is a school mask (physical = `1`, already folded into `armor`), so holy…arcane
    // use `1 << (school index)`.
    let resistances: [u32; 6] = std::array::from_fn(|i| {
        let gear = i32::try_from(gear_resist.get(i).copied().unwrap_or(0)).unwrap_or(i32::MAX);
        school_resistance_field(world, unit, i, gear)
    });
    // The attack-power fields as upstream splits them: base, signed aura mods, multiplier. The
    // damaging attack power (`total_melee_attack_power`) is their sum and is unchanged.
    // upstream: `Player::UpdateAttackPowerAndDamage` (StatSystem.cpp:266-276)
    let mut attack_power = world.player_attack_power_fields(unit, false).to_vec();
    attack_power.extend(world.player_attack_power_fields(unit, true));
    // The gear+enchant+buff portion above/below the naked race/class stat, so the paperdoll can
    // colour the modifier and break out the "(+N) from items/buffs" on hover.
    let naked = [
        base_rc.strength,
        base_rc.agility,
        base_rc.stamina,
        base_rc.intellect,
        base_rc.spirit,
    ];
    let pos_stats = std::array::from_fn(|i| {
        stats
            .get(i)
            .copied()
            .unwrap_or(0)
            .saturating_sub(naked.get(i).copied().unwrap_or(0))
    });
    let neg_stats = std::array::from_fn(|i| {
        naked
            .get(i)
            .copied()
            .unwrap_or(0)
            .saturating_sub(stats.get(i).copied().unwrap_or(0))
    });
    Some(PlayerStatWords {
        stats,
        pos_stats,
        neg_stats,
        armor,
        attack_power,
        resistances,
    })
}

/// The owner-only fields of `player`'s own create block that its auras re-derive: the
/// [`PlayerStatWords`] and the crit/dodge/parry/block percentages. Empty for a non-player.
///
/// upstream: the create block serialises the live `m_uint32Values`, which `Player::LoadFromDB`
/// (`_LoadAuras`, `UpdateAllStats`) has already brought up to date before `Map::Add` builds it
pub(crate) fn player_live_private_fields(world: &MapState, unit: ObjectGuid) -> Vec<(u16, u32)> {
    let Some(words) = player_stat_words(world, unit) else {
        return Vec::new();
    };
    let mut fields = match update::stat_fields(
        words.stats,
        words.pos_stats,
        words.neg_stats,
        words.armor,
        &words.attack_power,
        words.resistances,
    ) {
        Ok(fields) => fields,
        Err(err) => {
            tracing::error!(?unit, ?err, "could not build the live stat fields");
            Vec::new()
        }
    };
    let [_, agility, ..] = words.stats;
    if let Some(percentages) = world.player_paperdoll(unit, agility) {
        fields.extend(update::combat_percentage_fields(&percentages));
    }
    fields
}

/// The body of [`refresh_aura_modifiers`]: every stat, resistance and vital pool re-derived from
/// the unit's current auras.
fn refresh_aura_stat_modifiers(world: &mut MapState, unit: ObjectGuid) {
    let Some(words) = player_stat_words(world, unit) else {
        // A creature's (or pet's) max health and mana answer its stat and health auras.
        // upstream: `Creature::UpdateStats` / `Pet::UpdateStats` → `UpdateMaxHealth` /
        // `UpdateMaxPower`.
        world.recompute_creature_max_vitals(unit);
        // The stats, resistances and attack power `UpdateAllStats` rewrites reach the master.
        world.push_private_fields(unit);
        return;
    };
    match update::stat_update(
        unit,
        words.stats,
        words.pos_stats,
        words.neg_stats,
        words.armor,
        &words.attack_power,
        words.resistances,
    ) {
        Ok((opcode, body)) => world.broadcast_near_raw(unit, opcode, &body),
        Err(err) => tracing::error!(?unit, ?err, "could not build stat update"),
    }
    let [_, agility, stamina, intellect, _] = words.stats;
    // Stamina/intellect feed the max health/mana pools (first 20 points 1:1, then ×10 / ×15).
    world.recompute_max_vitals(unit, stamina, intellect);
    // The paperdoll crit/dodge/parry/block percentages move with agility and gear, so refresh
    // them too. Owner-only (private paperdoll fields). upstream: UpdateDefenseBonusesMod +
    // UpdateAllCritPercentages run from _ApplyAllStatBonuses on the same recompute.
    // The percent auras (Evasion, Deflection, Shield Block, a +crit%) ride the same refresh.
    if let Some(percentages) = world.player_paperdoll(unit, agility) {
        let (opcode, body) = update::combat_percentages_update(unit, &percentages);
        world.send(unit, crate::world::Outgoing::Packet { opcode, body });
    }
    // The two water-breathing auras write the same breath-bar multiplier, so they ride the same
    // recompute as the stat modifiers above.
    refresh_water_breathing(world, unit);
}

/// `SPELL_AURA_WATER_BREATHING` — unlimited breath (Water Breathing, Unending Breath, the aquatic
/// form passive, Noggenfogger). upstream: classic/src/game/Spells/SpellAuraDefines.h.
const AURA_WATER_BREATHING: u32 = 82;
/// `SPELL_AURA_MOD_WATER_BREATHING` — a percent bonus to the breath interval (the night elf racial
/// Underwater Breathing, 5227). upstream: classic/src/game/Spells/SpellAuraDefines.h.
const AURA_MOD_WATER_BREATHING: u32 = 155;
/// `SPELL_AURA_MOD_STALKED` — the tracked-by-a-caster mark (Hunter's Mark, Mind Vision).
/// upstream: classic/src/game/Spells/SpellAuraDefines.h (handler table slot 68).
const AURA_MOD_STALKED: u32 = 68;
/// `AURA_INTERRUPT_FLAG_DAMAGE` — "breaks on damage", the bit that makes a stun suppress the
/// holder's hostile references. upstream: classic/src/game/Spells/SpellDefines.h:363.
const AURA_INTERRUPT_FLAG_DAMAGE: u32 = 0x0000_0002;

/// The breath-interval multiplier a holder's water-breathing auras produce: `0` (unlimited breath)
/// while any `SPELL_AURA_WATER_BREATHING` holds, otherwise the product over every
/// `SPELL_AURA_MOD_WATER_BREATHING` amount, `(100 + amount) / 100` apiece.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleWaterBreathing` /
/// `Aura::HandleModWaterBreathing`, over `Unit::GetTotalAuraMultiplier`
fn water_breathing_multiplier(auras: &[auras::ActiveAura]) -> f32 {
    // Upstream's aura-82 handler sets the multiplier to 0 on apply and, on remove, keeps 0 while
    // another aura 82 still holds — i.e. 82 wins over 155 for as long as one is up.
    if auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .any(|&(kind, ..)| kind == AURA_WATER_BREATHING)
    {
        return 0.0;
    }
    all_amounts(auras, AURA_MOD_WATER_BREATHING).fold(1.0_f32, |multiplier, amount| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "aura amounts are small percent values"
        )]
        let amount = amount as f32;
        multiplier * (100.0 + amount) / 100.0
    })
}

/// Re-derives a player's breath-bar interval from the water-breathing auras they hold, retiming
/// (or stopping) the mirror timer for it. Player-only, like both upstream handlers.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleWaterBreathing` /
/// `Aura::HandleModWaterBreathing`
fn refresh_water_breathing(world: &mut MapState, unit: ObjectGuid) {
    let multiplier = water_breathing_multiplier(world.sim.aura.book.of(unit));
    let breath_max_secs = world.sim.config.mirror_timer.breath_max;
    if let Some(Entity::Player(player)) = world.sim.map.get_mut(unit) {
        player
            .environment
            .set_breathing_multiplier(multiplier, breath_max_secs);
    }
}

/// The unit a periodic trigger re-casts at, picked from the TRIGGERED spell's own effect-0 implicit
/// target A rather than assumed to be the aura holder.
///
/// A trigger naming `TARGET_UNIT_ENEMY` or `TARGET_UNIT` there fires at the CASTER's current target
/// — Arcane Missiles is the archetype: its channel aura (effect 0, `TARGET_UNIT_CASTER`) sits on the
/// mage, so a tick aimed at the holder lands the mage's own missiles on himself. `None` when that
/// caster has nothing targeted: upstream leaves `triggerTarget` null and `CastTriggeredSpell` then
/// skips `setUnitTarget`, so the enemy-targeted spell finds no unit and nothing happens — it must
/// not fall back to the holder.
///
/// `TARGET_UNIT_FRIEND` / `TARGET_UNIT_CASTER` keep the holder (upstream's `GetTarget()` arm). So
/// does every other mode, where upstream instead nulls the target and lets the triggered spell
/// resolve its own implicit targets; the port has no null-target cast, and holder-as-target is what
/// its area/script resolution already keys off, so that arm is unchanged by this fix.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PickTargetsForSpellTrigger`
fn trigger_target(
    trigger_target_a: u32,
    caster_target: Option<ObjectGuid>,
    holder: ObjectGuid,
) -> Option<ObjectGuid> {
    match trigger_target_a {
        spells::TARGET_UNIT_ENEMY | spells::TARGET_UNIT => caster_target,
        _ => Some(holder),
    }
}

/// The unit a periodic trigger re-casts AS — upstream's `triggerCaster`, which is not the unit that
/// applied the aura except in one arm.
///
/// `Aura::TriggerSpell` opens with `Unit* triggerCaster = triggerTarget;`, i.e. the aura HOLDER, and
/// `PickTargetsForSpellTrigger` overrides that only for `TARGET_UNIT_ENEMY` / `TARGET_UNIT`, where
/// it takes `GetCaster()` and falls back to the holder when that caster is gone
/// (`if (!triggerCaster) triggerCaster = triggerTarget;`). The `TARGET_UNIT_FRIEND` /
/// `TARGET_UNIT_CASTER` arm assigns the holder explicitly (`triggerCaster = GetTarget()`), and every
/// other mode simply keeps the holder it was initialised with — so the two collapse to the same
/// answer here.
///
/// This is what moves kill credit, threat and proc attribution: a mob's damage-over-time that fires a
/// self-affecting spell on its victim is cast BY the victim upstream, not by the mob.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell` +
/// `Aura::PickTargetsForSpellTrigger`
fn trigger_caster(
    trigger_target_a: u32,
    aura_caster: Option<ObjectGuid>,
    holder: ObjectGuid,
) -> ObjectGuid {
    match trigger_target_a {
        spells::TARGET_UNIT_ENEMY | spells::TARGET_UNIT => aura_caster.unwrap_or(holder),
        _ => holder,
    }
}

/// The unit `unit` currently has targeted — a player's selection, a creature's melee victim — and
/// only while that guid still names a unit on this map.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTarget`
pub(super) fn current_target(world: &MapState, unit: ObjectGuid) -> Option<ObjectGuid> {
    let target = ObjectGuid::from_raw(world.sim.unit_target(unit.raw()));
    matches!(
        world.sim.map.get(target),
        Some(Entity::Player(_) | Entity::Creature(_))
    )
    .then_some(target)
}

/// [`trigger_caster`] + [`trigger_target`] resolved against the live map: reads the triggered
/// spell's effect-0 implicit target A from the spell store and, for the enemy/any-unit arm, the
/// current target of the aura's caster — falling back to the holder as the trigger's caster when the
/// original caster has left the map, as upstream's `if (!triggerCaster) triggerCaster =
/// triggerTarget;` does. `None` when the tick resolves to no unit at all and must be skipped. The
/// third member says whether the trigger names its target unit: only the enemy/any-unit and the
/// friend/caster modes keep a `triggerTarget`; every other mode sets it to `nullptr`, and the
/// trigger then fills its own targets around the holder it is handed here.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PickTargetsForSpellTrigger`
/// (:834-858), `Aura::CastTriggeredSpell` (:887-888)
fn periodic_trigger_cast(
    world: &MapState,
    caster: ObjectGuid,
    holder: ObjectGuid,
    trigger: u32,
) -> Option<(ObjectGuid, ObjectGuid, bool)> {
    /// `TARGET_UNIT_FRIEND`. upstream: classic/src/game/Spells/SpellTargetDefines.h (:45)
    const TARGET_UNIT_FRIEND: u32 = 21;
    let trigger_target_a = world
        .sim
        .spell_store
        .get(trigger)
        .and_then(|spell| spell.implicit_target_a.first().copied())
        .unwrap_or(0);
    let trigger_caster = periodic_trigger_caster(world, caster, holder, trigger_target_a);
    let target = trigger_target(
        trigger_target_a,
        current_target(world, trigger_caster),
        holder,
    )?;
    let named = matches!(
        trigger_target_a,
        spells::TARGET_UNIT_ENEMY
            | spells::TARGET_UNIT
            | TARGET_UNIT_FRIEND
            | spells::TARGET_UNIT_CASTER
    );
    Some((trigger_caster, target, named))
}

/// The unit that owns a periodic trigger's cast, including when an [`AuraScript`] replaces only its
/// target. upstream: `Aura::PickTargetsForSpellTrigger`'s `triggerCaster` selection.
fn periodic_trigger_caster(
    world: &MapState,
    caster: ObjectGuid,
    holder: ObjectGuid,
    trigger_target_a: u32,
) -> ObjectGuid {
    // `GetCaster()` — `None` once the applier has left the map, which is the null upstream's
    // fallback tests for.
    let aura_caster = matches!(
        world.sim.map.get(caster),
        Some(Entity::Player(_) | Entity::Creature(_))
    )
    .then_some(caster);
    trigger_caster(trigger_target_a, aura_caster, holder)
}

/// Rolls every due heartbeat-resist beat: each beat that comes round rolls the holder's chance, and
/// a success takes the crowd control off early (`AURA_REMOVE_BY_CANCEL`). A schedule whose holder
/// has already gone is dropped.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::UpdateHeartbeatResist`
/// (:6011-6037), run from `SpellAuraHolder::Update` (:5714-5715)
pub(crate) fn tick_heartbeat_resists(world: &mut MapState, now: Instant) {
    let due: Vec<(ObjectGuid, u32, ObjectGuid)> = world
        .sim
        .aura
        .heartbeat_resist
        .iter()
        .filter(|(_, beat)| beat.next_at <= now)
        .map(|(&key, _)| key)
        .collect();
    for key in due {
        let (holder, spell, caster) = key;
        let held = world
            .sim
            .aura
            .book
            .of(holder)
            .iter()
            .any(|aura| aura.spell == spell && aura.caster == caster);
        if !held {
            world.sim.aura.heartbeat_resist.remove(&key);
            continue;
        }
        let Some(beat) = world.sim.aura.heartbeat_resist.get_mut(&key) else {
            continue;
        };
        let mut broke = false;
        // "while (m_heartbeatResistTimer < 0)": every elapsed beat rolls once.
        while beat.next_at <= now {
            beat.next_at += beat.interval;
            if rand::Rng::random_range(&mut rand::rng(), 0.0..100.0_f32) < beat.chance {
                broke = true;
                break;
            }
        }
        if broke {
            world.sim.aura.heartbeat_resist.remove(&key);
            remove_caster_aura_with_mode(
                world,
                holder,
                spell,
                caster,
                scripts::AuraRemoveMode::Cancel,
            );
        }
    }
}

/// What one of `Aura::TriggerSpell`'s hardcoded arms makes of a periodic-trigger tick whose aura
/// names no trigger spell. upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell`
/// (the `if (triggeredSpellInfo == nullptr)` switch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZeroTriggerTick {
    /// The arm did the whole tick itself (`return`).
    Handled,
    /// The arm names the spell to trigger (`trigger_spell_id = …; break;`).
    Trigger(u32),
    /// No arm: the tick triggers nothing, though a bound `AuraScript` still hears it.
    Nothing,
}

/// Lands the periodic ticks that are due, then expires worn-off auras (clearing their slots and
/// modifiers).
#[expect(
    clippy::too_many_lines,
    reason = "one expiry sweep plus the per-aura-kind periodic tick dispatch"
)]
pub(crate) fn process_auras(world: &mut MapState, now: Instant) {
    // What is due to fall off is fixed before the ticks land: an aura a tick applies is not
    // swept by the pass that applied it.
    let expiring = world.sim.aura.book.expiring(now.into_std());
    for (holder, caster, spell_id, kind, mut value, misc, tick_index) in
        world.sim.aura.book.due_ticks(now.into_std())
    {
        const PERIODIC_DAMAGE: u32 = 3;
        const PERIODIC_HEAL: u32 = 8;
        const PERIODIC_TRIGGER: u32 = 23;
        const PERIODIC_ENERGIZE: u32 = 24;
        const MOD_REGEN: u32 = 84;
        const MOD_POWER_REGEN: u32 = 85;
        const PERIODIC_MANA_LEECH: u32 = 64;
        const PERIODIC_LEECH: u32 = 53;
        const HEALTH_FUNNEL: u32 = 62;
        const OBS_MOD_HEALTH: u32 = 20;
        const OBS_MOD_MANA: u32 = 21;
        const PERIODIC_DAMAGE_PERCENT: u32 = 89;
        const POWER_BURN_MANA: u32 = 162;
        // A bound AuraScript recomputes this tick's amount from the 1-based tick index before it
        // lands — Curse of Agony's ramp (half on ticks 1–4, +50% on 9–12). Faithful to the C++
        // `OnPeriodicCalculateAmount`, called per periodic arm on the already-computed `pdamage`.
        world.apply_scripted_periodic_amount(spell_id, tick_index, &mut value);
        // upstream Eluna: SPELL_EVENT_ON_PERIODIC_TICK — keyed by spell id, every due aura tick
        // (damage/heal/energize/trigger) passes through this single chokepoint.
        #[cfg(feature = "plugins")]
        world
            .sim
            .pending_plugin_events
            .push(PendingPluginEvent::PeriodicTickSpell {
                spell: spell_id,
                holder,
                caster,
            });
        if kind == PERIODIC_TRIGGER {
            // Warlock Curse of Idiocy: the periodic re-trigger drains Intellect and Spirit, but
            // stops once each stat has already dropped by ≥90 (the cap). Sum the holder's stacked
            // 1010 MOD_STAT auras for Int (3) and Spirit (4); skip the tick when both are capped.
            // upstream: `Aura::TriggerSpell` (`case 1010` — the intelectLoss/spiritLoss check).
            const CURSE_OF_IDIOCY: u32 = 1010;
            /// Hunter Frost Trap Aura — its pulse triggers the inert dummy 18350 in the C++,
            /// which we replace with the Entrapment roll. upstream: `case 13810`.
            const FROST_TRAP_AURA: u32 = 13810;
            /// Lightning Shield (The Earthshatterer set, 28821) — its pulse triggers the same
            /// inert dummy 18350; the C++ arm strips the set's mana-regen buff 28820 once the
            /// shaman no longer has a real Lightning Shield up. upstream: `Spell::EffectDummy`
            /// (`case 18350` → `case 28821`).
            const EARTHSHATTERER_LIGHTNING_SHIELD: u32 = 28_821;
            /// Frenzied Regeneration ranks 1-3. Their `EffectTriggerSpell` is `0` in both the DBC
            /// and `spell_template`, so the generic re-cast below can never reach them; upstream
            /// hardcodes the whole tick (drain rage, heal for it) in this same `Aura::TriggerSpell`
            /// switch that Curse of Idiocy and the Frost Trap pulse live in. upstream:
            /// `case 22842: case 22895: case 22896:`.
            const FRENZIED_REGENERATION: [u32; 3] = [22_842, 22_895, 22_896];
            /// Mortal Strike's creature aura (9347 → 24573 every 11 s). upstream: `case 9347`.
            const MORTAL_STRIKE_AURA: u32 = 9347;
            if spell_id == CURSE_OF_IDIOCY
                && curse_of_idiocy_capped(world.sim.aura.book.of(holder), CURSE_OF_IDIOCY)
            {
                continue;
            }
            // Hunter Frost Trap (13810): its pulse triggers spell 18350, a dummy that — in the
            // C++ — rolls the caster's Entrapment talent and roots the slowed unit. We handle it
            // here rather than casting the inert dummy. upstream: `Spell::EffectDummy`
            // (`case 18350` → `case 13810`).
            if spell_id == FROST_TRAP_AURA {
                world.roll_entrapment_root(caster, holder);
                continue;
            }
            if spell_id == EARTHSHATTERER_LIGHTNING_SHIELD {
                world.tick_earthshatterer_lightning_shield(holder);
                continue;
            }
            if FRENZIED_REGENERATION.contains(&spell_id) {
                world.tick_frenzied_regeneration(holder, spell_id);
                continue;
            }
            // An aura with no trigger spell of its own reaches upstream's hardcoded arms first:
            // Thaumaturgy Channel's vessel, the battleground Restoration buff, Consume, Lethon's
            // Shadow Bolt Whirl, the Steam Tank and Nitrous Boost mana, Brood Affliction: Bronze,
            // and the two that only NAME their trigger — Cannon Prep (24731) and Nefarian's Wild
            // Magic class call (23603), which the HOLDER then casts on itself.
            // upstream: `Aura::TriggerSpell` (`if (triggeredSpellInfo == nullptr)`, :962-1135)
            let trigger = if value == 0 {
                match world.zero_trigger_tick(holder, caster, spell_id, tick_index) {
                    ZeroTriggerTick::Handled => continue,
                    ZeroTriggerTick::Trigger(spell) => spell,
                    ZeroTriggerTick::Nothing => 0,
                }
            } else {
                value
            };
            // A bound AuraScript hears EVERY tick — with or without a trigger spell — and can
            // override it (Noth's Summon Skeletons aura, whose trigger is 0, summons three warriors
            // itself; Heigan's and Kel'Thuzad's controllers likewise), retain normal target
            // selection, or redirect the original trigger (Fire Blossom). The trigger spell is then
            // re-cast each tick by and at the units the TRIGGERED spell's own effect-0 implicit
            // target picks — the aura's caster aimed at that caster's current target for an
            // enemy/any-unit trigger, the HOLDER casting on itself otherwise. See
            // [`periodic_trigger_cast`]. A trigger a hardcoded arm named is cast by and at the
            // holder, the `triggerCaster = triggerTarget` that arm leaves standing.
            // upstream: `Aura::TriggerSpell` → `OnPeriodicTrigger(data)` (unconditional), then
            // `if (data.spellInfo) CastTriggeredSpell(data)`; `Aura::PickTargetsForSpellTrigger`.
            let action = dispatch_aura_periodic_trigger(world, holder, caster, spell_id);
            if trigger == 0 {
                continue;
            }
            let cast = match action {
                // Mortal Strike's creature aura: "expected selection current fight target" — the
                // HOLDER's top-aggro unit, not the caster's selection; a non-creature holder casts
                // nothing. upstream: `Aura::TriggerSpell` (`case 9347`, :1163-1173)
                None | Some(PeriodicTriggerAction::Default) if spell_id == MORTAL_STRIKE_AURA => {
                    let spell = world.sim.spell_store.get(trigger).cloned();
                    let picked = matches!(world.sim.map.get(holder), Some(Entity::Creature(_)))
                        .then(|| {
                            world.select_attacking_target(
                                holder,
                                super::select_attacking::AttackingTarget::TopAggro,
                                0,
                                spell.as_ref(),
                                0,
                                super::select_attacking::SelectParams::default(),
                            )
                        })
                        .flatten();
                    let target_a = spell
                        .as_ref()
                        .and_then(|spell| spell.implicit_target_a.first().copied())
                        .unwrap_or(0);
                    picked.map(|target| {
                        (
                            periodic_trigger_caster(world, caster, holder, target_a),
                            target,
                            true,
                        )
                    })
                }
                None | Some(PeriodicTriggerAction::Default) if value == 0 => {
                    Some((holder, holder, true))
                }
                None | Some(PeriodicTriggerAction::Default) => {
                    periodic_trigger_cast(world, caster, holder, trigger)
                }
                Some(PeriodicTriggerAction::Redirect(target)) if value == 0 => {
                    Some((holder, target, true))
                }
                Some(PeriodicTriggerAction::Redirect(target)) => {
                    let target_a = world
                        .sim
                        .spell_store
                        .get(trigger)
                        .and_then(|spell| spell.implicit_target_a.first().copied())
                        .unwrap_or(0);
                    Some((
                        periodic_trigger_caster(world, caster, holder, target_a),
                        target,
                        true,
                    ))
                }
                Some(PeriodicTriggerAction::Suppress) => None,
            };
            if let Some((trigger_caster, trigger_target, named)) = cast {
                let previous_trigger = world
                    .sim
                    .cast
                    .triggered_by_aura
                    .insert((trigger_caster, trigger), spell_id);
                // A trigger spell asking for a destination or a source location takes its
                // target's position (with none, its caster's) for each.
                // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CastTriggeredSpell`
                // (:869-886)
                let flags = world
                    .sim
                    .spell_store
                    .get(trigger)
                    .map_or(0, |spell| spell.targets);
                let point = world
                    .sim
                    .map
                    .get(trigger_target)
                    .or_else(|| world.sim.map.get(trigger_caster))
                    .map(|entity| {
                        let at = entity.position();
                        (at.x, at.y, at.z)
                    });
                let dest = point.filter(|_| flags & spells::TARGET_FLAG_DEST_LOCATION != 0);
                let source = point.filter(|_| flags & spells::TARGET_FLAG_SOURCE_LOCATION != 0);
                // `if (data.target) targets.setUnitTarget(data.target)`.
                if !named {
                    super::cast_state::mark_next_cast_untargeted(world);
                }
                world.execute_triggered_at_points(
                    trigger_caster,
                    trigger,
                    trigger_target,
                    dest,
                    source,
                );
                // Diagnostic for a human player's periodic trigger (food → Well Fed): whether the
                // triggered spell's aura is on its target after the cast.
                if matches!(world.sim.map.get(holder), Some(Entity::Player(p)) if !p.is_bot) {
                    let landed = world
                        .sim
                        .aura
                        .book
                        .of(trigger_target)
                        .iter()
                        .any(|aura| aura.spell == trigger);
                    tracing::info!(
                        target: "aura_trigger",
                        ?holder,
                        spell = spell_id,
                        trigger,
                        ?trigger_caster,
                        ?trigger_target,
                        landed,
                        "periodic trigger cast"
                    );
                }
                if let Some(previous) = previous_trigger {
                    world
                        .sim
                        .cast
                        .triggered_by_aura
                        .insert((trigger_caster, trigger), previous);
                } else {
                    world
                        .sim
                        .cast
                        .triggered_by_aura
                        .remove(&(trigger_caster, trigger));
                }
            }
            continue;
        }
        if kind == PERIODIC_ENERGIZE {
            // upstream guards this arm with `if (pCaster) { if
            // (target->IsImmuneToSchool(...)) { SendSpellOrDamageImmune; break; } }` — school
            // immunity, NOT damage immunity, and not pierced by SPELL_ATTR_NO_IMMUNITIES.
            if let Some(template) = world.sim.spell_store.get(spell_id)
                && world.periodic_immune_to_school(holder, template)
            {
                world.send_spell_or_damage_immune(caster, holder, spell_id);
                dispatch_aura_tick_end(world, holder, caster, spell_id);
                continue;
            }
            world.tick_periodic_energize(holder, caster, spell_id, value, misc, PERIODIC_ENERGIZE);
            continue;
        }
        if kind == PERIODIC_LEECH || kind == HEALTH_FUNNEL {
            // Both arms carry upstream's damage-immunity guard (SpellAuras.cpp:4631 for the funnel,
            // :4780 for the mana leech), pierced by SPELL_ATTR_NO_IMMUNITIES.
            if let Some(template) = world.sim.spell_store.get(spell_id)
                && world.periodic_immune_to_damage(holder, template)
            {
                world.send_spell_or_damage_immune(caster, holder, spell_id);
                dispatch_aura_tick_end(world, holder, caster, spell_id);
                continue;
            }
            let value = periodic_taken(world, holder, caster, spell_id, kind, value);
            world.tick_periodic_leech(holder, caster, spell_id, value, kind, now);
            continue;
        }
        // PERIODIC_DAMAGE_PERCENT deals `value`% of the holder's CURRENT max health as a DOT,
        // resolved here (the parsed `value` is the percent) and then routed through the same
        // magic-resist/absorb/periodic-log pipeline as flat periodic damage.
        // upstream: Aura::PeriodicTick (PERIODIC_DAMAGE_PERCENT: pdamage = GetMaxHealth() * amount / 100).
        if kind == PERIODIC_DAMAGE_PERCENT {
            // upstream: SpellAuras.cpp:4550, the damage-immunity guard on this arm.
            if let Some(template) = world.sim.spell_store.get(spell_id)
                && world.periodic_immune_to_damage(holder, template)
            {
                world.send_spell_or_damage_immune(caster, holder, spell_id);
                dispatch_aura_tick_end(world, holder, caster, spell_id);
                continue;
            }
            let amount = world
                .sim
                .map
                .get(holder)
                .map(Entity::max_health)
                .map_or(0, |max| max.saturating_mul(value) / 100);
            // The percent arm shares `PERIODIC_DAMAGE`'s taken step. upstream: SpellAuras.cpp
            // `Aura::PeriodicTick` (:4553-4561, both auras in one arm).
            let amount = periodic_taken(world, holder, caster, spell_id, kind, amount);
            if amount != 0 {
                world.tick_periodic_damage(holder, caster, spell_id, amount, now);
            }
            dispatch_aura_tick_end(world, holder, caster, spell_id);
            continue;
        }
        // OBS_MOD_MANA restores `value`% of the holder's max mana — an energize whose amount is
        // a percent rather than flat. upstream: Aura::PeriodicTick (OBS_MOD_MANA:
        // pdamage = GetMaxPower(POWER_MANA) * amount / 100), logged as an energize.
        if kind == OBS_MOD_MANA {
            // upstream: SpellAuras.cpp:4877 — school immunity, gated on a caster existing.
            if let Some(template) = world.sim.spell_store.get(spell_id)
                && world.periodic_immune_to_school(holder, template)
            {
                world.send_spell_or_damage_immune(caster, holder, spell_id);
                dispatch_aura_tick_end(world, holder, caster, spell_id);
                continue;
            }
            // `GetMaxPower(POWER_MANA) * amount / 100`, for a creature holder as for a player; a 0
            // amount still logs. upstream: SpellAuras.cpp `Aura::PeriodicTick` (OBS_MOD_MANA).
            let max_mana = match world.sim.map.get(holder) {
                Some(Entity::Player(player)) => player.max_power_of(0),
                Some(Entity::Creature(creature)) => creature.max_mana,
                _ => 0,
            };
            let amount = max_mana.saturating_mul(value) / 100;
            world.tick_periodic_energize(holder, caster, spell_id, amount, 0, OBS_MOD_MANA);
            dispatch_aura_tick_end(world, holder, caster, spell_id);
            continue;
        }
        // POWER_BURN_MANA burns up to `value` mana from the holder, then deals damage equal to
        // the mana actually burned × the effect's EffectMultipleValue.
        // upstream: Aura::PeriodicTick (POWER_BURN_MANA arm).
        if kind == POWER_BURN_MANA {
            // upstream: SpellAuras.cpp:4915 — damage immunity, pierced by NO_IMMUNITIES.
            if let Some(template) = world.sim.spell_store.get(spell_id)
                && world.periodic_immune_to_damage(holder, template)
            {
                world.send_spell_or_damage_immune(caster, holder, spell_id);
                dispatch_aura_tick_end(world, holder, caster, spell_id);
                continue;
            }
            world.tick_power_burn(holder, caster, spell_id, value, now);
            dispatch_aura_tick_end(world, holder, caster, spell_id);
            continue;
        }
        match kind {
            PERIODIC_DAMAGE => {
                // Same damage-immunity guard as the `_PERCENT` arm it shares upstream: a DoT on a
                // school-immune target ticks for nothing and says so, rather than dealing damage.
                if let Some(template) = world.sim.spell_store.get(spell_id)
                    && world.periodic_immune_to_damage(holder, template)
                {
                    world.send_spell_or_damage_immune(caster, holder, spell_id);
                } else {
                    let value = periodic_taken(world, holder, caster, spell_id, kind, value);
                    world.tick_periodic_damage(holder, caster, spell_id, value, now);
                }
            }
            // Food heals on the same beat. OBS_MOD_HEALTH shares this arm but heals `value`% of the holder's max health rather
            // than a flat amount. upstream: Aura::PeriodicTick (PERIODIC_HEAL/OBS_MOD_HEALTH arm).
            PERIODIC_HEAL | MOD_REGEN | OBS_MOD_HEALTH => {
                // OBS_MOD_HEALTH alone carries an immunity guard upstream, and it is the odd one:
                // `pCaster != target && target->IsImmuneToSchool(...)`. The caster comparison is
                // load-bearing — the comment there reads "first aid confirmed to work through
                // immune when selfcast" — so a self-cast heal must NOT be blocked. PERIODIC_HEAL
                // and MOD_REGEN have no such guard at all and keep none here.
                if kind == OBS_MOD_HEALTH
                    && caster != holder
                    && let Some(template) = world.sim.spell_store.get(spell_id)
                    && world.periodic_immune_to_school(holder, template)
                {
                    world.send_spell_or_damage_immune(caster, holder, spell_id);
                    dispatch_aura_tick_end(world, holder, caster, spell_id);
                    continue;
                }
                let mut gain = None;
                let mut was_full = false;
                let Some(max_health) = world.sim.map.get(holder).map(Entity::max_health) else {
                    continue;
                };
                let heal = if kind == OBS_MOD_HEALTH {
                    max_health.saturating_mul(value) / 100
                } else {
                    value
                };
                // The heal-over-time arms run the holder's healing-TAKEN step on every tick
                // (Mortal Strike landing mid-Renew halves the ticks still to come); food's
                // `MOD_REGEN` has no such step. upstream: SpellAuras.cpp `Aura::PeriodicTick`
                // (:4720, `SpellHealingBonusTaken` in the PERIODIC_HEAL/OBS_MOD_HEALTH arm)
                let heal = if kind == MOD_REGEN {
                    heal
                } else {
                    periodic_taken(world, holder, caster, spell_id, kind, heal)
                };
                if let Some(entity) = world.sim.map.get_mut(holder) {
                    if entity.health() == 0 {
                        continue;
                    }
                    was_full = entity.health() == entity.max_health();
                    let prev = entity.health();
                    let healed = (prev + heal).min(entity.max_health());
                    entity.set_health(healed);
                    let is_player = entity.is_player();
                    world.broadcast_health(holder, healed, is_player);
                    gain = Some(healed - prev);
                }
                // The heal draws assist threat on everything hating the holder. The HoT arm assists
                // only for a caster in combat and not crowd-controlled, and never past its
                // full-health `break`; food (MOD_REGEN) assists whenever its caster exists.
                // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick`
                // (PERIODIC_HEAL/OBS_MOD_HEALTH :4739-4740, MOD_REGEN :4960-4961) →
                // `threatAssist(pCaster, gain * 0.5 * GetSpellThreatMultiplier)`
                if let Some(gain) = gain
                    && world.sim.map.get(caster).is_some()
                {
                    let assists = if kind == MOD_REGEN {
                        true
                    } else {
                        !was_full
                            && world.sim.unit_in_combat(caster.raw())
                            && !world.sim.aura.crowd_controlled(caster)
                    };
                    if assists {
                        super::threat_state::threat_assist(
                            world,
                            holder,
                            caster,
                            to_f32_count(gain as usize),
                            spell_id,
                            now,
                        );
                    }
                }
                // A heal-over-time tick (PERIODIC_HEAL / OBS_MOD_HEALTH) shows a combat-log line;
                // MOD_REGEN (food) heals quietly (upstream sends no periodic log for it).
                // upstream: Aura::PeriodicTick (PERIODIC_HEAL/OBS_MOD_HEALTH arm).
                if (kind == PERIODIC_HEAL || kind == OBS_MOD_HEALTH)
                    && let Some(gain) = gain
                {
                    // The aura word names WHICH tick this is; the client parses the tail by it.
                    let (opcode, body) = update::periodic_aura_log(
                        holder,
                        caster,
                        spell_id,
                        kind,
                        wire::server::combat_log::PeriodicAuraTail::Heal { amount: gain },
                    );
                    world.broadcast_near_raw(holder, opcode, &body);
                    // The tick is a proc event: the CASTER did a periodic (Improved Mend Pet
                    // dispelling off each Mend Pet tick), the HOLDER took one — the same two-sided
                    // dispatch the direct-damage sites make, tagged `PROC_EX_INTERNAL_HOT` so the
                    // proc gate keeps harmful-periodic auras from firing off a heal. Upstream
                    // `break`s out of the whole arm
                    // when the target is already at full health, so a gainless tick procs nothing
                    // — a full-health Mend Pet tick does NOT cleanse; the `gain != 0` gate is that
                    // break's proc half (the port's log divergence at full health is pre-existing).
                    // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick`
                    // (the PERIODIC_HEAL/OBS_MOD_HEALTH arm: the `GetHealth() == GetMaxHealth()`
                    // break at :4699, the `ProcDamageAndSpell` tail at :4735-4742)
                    if gain != 0 {
                        world.trigger_procs(
                            caster,
                            holder,
                            spells::PROC_FLAG_DEAL_HARMFUL_PERIODIC,
                            spells::PROC_EX_NORMAL_HIT | spells::PROC_EX_INTERNAL_HOT,
                            spell_id,
                            gain,
                            now,
                        );
                        world.trigger_procs(
                            holder,
                            caster,
                            spells::PROC_FLAG_TAKE_HARMFUL_PERIODIC,
                            spells::PROC_EX_NORMAL_HIT | spells::PROC_EX_INTERNAL_HOT,
                            spell_id,
                            gain,
                            now,
                        );
                    }
                }
            }
            // The tick of a power-regen aura energizes only RAGE, only while the holder is in
            // combat, and only by `amount * 3 / 5` — Anger Management, the one 1.12 carrier with a
            // non-mana misc, gives 0.9 rage every 3 s in a fight and nothing outside one. A mana
            // carrier never reaches here (it rides `UpdateManaRegen`, see `parse_aura_effects`), and
            // a pool that is not the holder's CURRENT power type ticks for nothing.
            // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick`
            // (`SPELL_AURA_MOD_POWER_REGEN`, :4963-4990)
            MOD_POWER_REGEN => {
                /// `POWER_RAGE`.
                const POWER_RAGE: i32 = 1;
                let in_combat = world.sim.unit_in_combat(holder.raw());
                if let Some(Entity::Player(player)) = world.sim.map.get_mut(holder) {
                    let power = player.power_type();
                    if power != misc || player.health == 0 || power != POWER_RAGE || !in_combat {
                        continue;
                    }
                    player.add_power(power, value * 3 / 5);
                    let current = player.power_of(power);
                    world.broadcast_power(holder, power, current);
                }
            }
            // Mana leech: drain the holder's mana (no direct damage — Mark of Kazzak's
            // empty-mana detonation is its AuraScript). upstream: HandlePeriodicManaLeech.
            PERIODIC_MANA_LEECH => {
                world.mana_leech_tick(holder, caster, spell_id, value, misc);
            }
            // A dummy made periodic (Separation Anxiety, Haunting Spirits, Curse of the
            // Bleakheart): the hardcoded arms, else the bound script's periodic hook.
            // upstream: `Aura::PeriodicTick` (`case SPELL_AURA_DUMMY`) → `PeriodicDummyTick`
            // → `OnPeriodicDummy`.
            auras::AURA_DUMMY if !world.periodic_dummy_tick(holder, caster, spell_id, value) => {
                dispatch_aura_periodic_trigger(world, holder, caster, spell_id);
            }
            _ => {}
        }
        // A native aura script reacts to the post-tick state (Mark of Kazzak detonating at
        // empty mana). upstream: AuraScript::OnPeriodicTickEnd.
        dispatch_aura_tick_end(world, holder, caster, spell_id);
    }
    // Each holder ticks before it can expire, so the tick due exactly at its end (a duration
    // that is a whole number of periods) still lands. upstream: `SpellAuraHolder::Update` runs
    // `UpdateAura` ("tick also at m_periodicTimer==0 to prevent lost last tick") before it counts
    // the duration down, and `Unit::_UpdateAuras` removes the expired holder afterwards.
    for (holder, aura) in world.sim.aura.book.expire_listed(now.into_std(), &expiring) {
        let pairs = auras::clear_fields(world.sim.aura.book.of(holder), aura.slot);
        world.broadcast_raw_near(holder, &pairs);
        shift_health_on_remove(world, holder, &aura);
        if !aura.modifiers.is_empty() {
            refresh_aura_modifiers(world, holder);
        }
        forget_saved_aura(world, holder, aura.spell, aura.caster);
        // Combo points lent by a RETAIN_COMBO_POINTS aura (Premeditation's two) go back when it
        // expires. Only on expiry: if the points were spent or otherwise changed, the aura is
        // dropped without repayment, which the `AddComboPoints`/`ClearComboPoints` side enforces by
        // stripping the aura outright. upstream: `Aura::HandleAuraRetainComboPoints`.
        if let Some(&(_, _, lent)) = aura
            .modifiers
            .iter()
            .find(|&&(kind, ..)| kind == auras::AURA_RETAIN_COMBO_POINTS)
        {
            world.repay_retained_combo_points(holder, lent);
        }
        on_aura_removed(
            world,
            holder,
            aura.spell,
            aura.caster,
            aura.diminish_group,
            aura.effect_mask,
        );
        expired_aura_dummy(world, holder, &aura);
        // A native aura script reacts to its aura expiring (Noxxion becoming selectable again).
        dispatch_aura_script_removal(
            world,
            holder,
            aura.spell,
            aura.caster,
            scripts::AuraRemoveMode::Expire,
            aura.effect_mask,
        );
        world.revert_charm_if_ended(holder);
    }
    charge_per_second_costs(world, now);
}

/// `SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS`: only the caster's own holder pays the spell's
/// per-second upkeep (Health Funnel's 88 on the warlock pays, its heal on the pet does not).
/// upstream: classic/src/game/Spells/SpellDefines.h (:113)
const SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS: u32 = 0x0000_0800;

/// Enters a freshly applied holder into [`AuraState::per_second_costs`] when it owes an upkeep:
/// the spell carries one, the holder has a running duration (upstream charges inside
/// `if (m_duration > 0)`), and either the spell does not exempt targets or this IS the caster's own
/// holder. The first second falls due one second after apply (`m_timeCla(1000)`). A stack added to
/// a kept holder leaves its running timer alone; any other re-application is a new holder.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::Update` (:5683-5694)
fn note_per_second_cost(
    world: &mut MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    permanent: bool,
    duration_ms: u32,
) {
    if spell.mana_per_second == 0 && spell.mana_per_second_per_level == 0 {
        return;
    }
    if permanent
        || duration_ms == 0
        || (spell.attributes_ex2 & SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS != 0
            && caster != holder)
    {
        return;
    }
    let due = Instant::now().into_std() + std::time::Duration::from_secs(1);
    let key = (holder, spell.id, caster);
    if spell.stack_amount > 0 {
        world.sim.aura.per_second_costs.entry(key).or_insert(due);
    } else {
        world.sim.aura.per_second_costs.insert(key, due);
    }
}

/// Charges every due per-second upkeep: `manaPerSecond + manaPerSecondPerLevel × holder level`
/// from the holder's `powerType` pool — or from its health for `POWER_HEALTH`, where a holder
/// that cannot afford the second loses the aura and finishes its channel (and any generic cast)
/// instead of paying. upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::Update`
/// (:5683-5712)
fn charge_per_second_costs(world: &mut MapState, now: Instant) {
    let now_std = now.into_std();
    let due: Vec<(ObjectGuid, u32, ObjectGuid)> = world
        .sim
        .aura
        .per_second_costs
        .iter()
        .filter(|&(_, &at)| now_std >= at)
        .map(|(&key, _)| key)
        .collect();
    let store = world.sim.spell_store.clone();
    for key in due {
        let (holder, spell_id, caster) = key;
        let held = world
            .sim
            .aura
            .book
            .of(holder)
            .iter()
            .any(|aura| aura.spell == spell_id && aura.caster == caster);
        let Some(spell) = store.get(spell_id).filter(|_| held) else {
            world.sim.aura.per_second_costs.remove(&key);
            continue;
        };
        // `m_timeCla = 1 * IN_MILLISECONDS` — re-armed from this update, not accumulated.
        world
            .sim
            .aura
            .per_second_costs
            .insert(key, now_std + std::time::Duration::from_secs(1));
        let level = match world.sim.map.get(holder) {
            Some(Entity::Player(player)) => u32::from(player.level),
            Some(Entity::Creature(creature)) => u32::from(creature.level),
            _ => continue,
        };
        let cost = spell
            .mana_per_second
            .saturating_add(spell.mana_per_second_per_level.saturating_mul(level));
        if cost == 0 {
            continue;
        }
        if spell.power_type == spells::POWER_HEALTH {
            let Some(entity) = world.sim.map.get_mut(holder) else {
                continue;
            };
            if entity.health() <= cost {
                // "cannot apply damage part so we have to cancel responsible aura", then
                // `FinishSpell(CURRENT_GENERIC_SPELL)` + `FinishSpell(CURRENT_CHANNELED_SPELL)`.
                world.sim.aura.per_second_costs.remove(&key);
                remove_all_auras_of_spell(world, holder, spell_id);
                world.finish_pending_cast(holder);
                // `FinishSpell` is `finish(true)`: the channel's held finish runs.
                world.finish_timed_channel_beside(holder);
                world.stop_channel(holder, super::ChannelStop::Completed);
                continue;
            }
            let health = entity.health() - cost;
            entity.set_health(health);
            let is_player = entity.is_player();
            world.broadcast_health(holder, health, is_player);
            continue;
        }
        // `ModifyPower(powertype, -manaPerSecond)`, floored at zero.
        let power = spell.power_type.cast_signed();
        match world.sim.map.get_mut(holder) {
            Some(Entity::Player(player)) => {
                player.spend_power(power, cost);
                let value = player.power_of(power);
                world.broadcast_power(holder, power, value);
            }
            Some(Entity::Creature(creature)) if power == 0 => {
                creature.mana = creature.mana.saturating_sub(cost);
            }
            _ => {}
        }
    }
}

/// The holder's TAKEN step on one periodic tick of `spell_id`'s `kind` effect: the spell-damage
/// taken step for the leech arms, the healing-taken step for the heal arms; any other kind passes
/// through. The caster's DONE step was folded into the stored amount at apply.
///
/// The damage arms pick their step by damage class: a magic tick, or a class-`NONE` tick that is
/// not a bleed, takes `SpellDamageBonusTaken`; a melee/ranged tick (Rend, Rip, Rupture) and a
/// class-`NONE` bleed (Deep Wounds) take `MeleeDamageBonusTaken` — the melee-taken percent and flat
/// instead of nothing. Every taken step counts its flat term once per stack of the holder.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` — the per-class split
/// (:4553-4561 `PERIODIC_DAMAGE[_PERCENT]`), `SpellDamageBonusTaken` (:4638
/// `PERIODIC_LEECH`/`HEALTH_FUNNEL` on the aura target), `SpellHealingBonusTaken` (:4720
/// `PERIODIC_HEAL`/`OBS_MOD_HEALTH`), each passing `GetStackAmount()`
fn periodic_taken(
    world: &mut MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell_id: u32,
    kind: u32,
    amount: u32,
) -> u32 {
    const PERIODIC_DAMAGE: u32 = 3;
    const PERIODIC_HEAL: u32 = 8;
    const OBS_MOD_HEALTH: u32 = 20;
    const PERIODIC_LEECH: u32 = 53;
    const PERIODIC_HEALTH_FUNNEL: u32 = 62;
    const PERIODIC_DAMAGE_PERCENT: u32 = 89;
    let store = world.sim.spell_store.clone();
    let Some(spell) = store.get(spell_id) else {
        return amount;
    };
    // The effect slot carrying this aura kind — its coefficient scales the flat taken terms.
    let slot = spell
        .apply_aura
        .iter()
        .position(|&effect_kind| effect_kind == kind)
        .unwrap_or(0);
    let stack = holder_stack_amount(world, holder, caster, spell_id);
    match kind {
        PERIODIC_DAMAGE | PERIODIC_DAMAGE_PERCENT => {
            if dot_uses_spell_bonus(spell, slot, true) {
                world.spell_damage_bonus_taken(caster, holder, spell, slot, amount, stack)
            } else {
                world.melee_spell_damage_bonus_taken(caster, holder, spell, slot, amount, stack)
            }
        }
        PERIODIC_LEECH | PERIODIC_HEALTH_FUNNEL => {
            world.spell_damage_bonus_taken(caster, holder, spell, slot, amount, stack)
        }
        PERIODIC_HEAL | OBS_MOD_HEALTH => {
            world.spell_healing_bonus_taken(caster, holder, spell, slot, amount, stack)
        }
        _ => amount,
    }
}

/// Empties `unit`'s whole aura book ([`AuraBook::clear`]) and drops, in the same step, the
/// per-unit aura bookkeeping that only a later refresh or beat would otherwise notice is gone: the
/// health-ratio keepers the unit held, the party/pet area-aura copies it held, and the party area
/// auras it sourced. A
/// despawned or logged-out unit gets no later refresh, so without this its entries would linger.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAllAuras` — the holders, and with them
/// their `AreaAura` instances, are destroyed together.
pub(crate) fn clear_unit_auras(world: &mut MapState, unit: ObjectGuid) -> Vec<auras::ActiveAura> {
    let state = &mut world.sim.aura;
    state.health_keepers.remove(&unit);
    // Only the copies the unit HELD go: a copy it CAST still sits on another unit's book, and the
    // next beat strips that one because its caster lost the source aura.
    state
        .party_area_copies
        .retain(|&(holder, ..), _| holder != unit);
    state
        .pet_area_copies
        .retain(|&(holder, ..), _| holder != unit);
    state
        .party_area_sources
        .retain(|&(caster, _)| caster != unit);
    state.book.clear(unit)
}

/// Clears a dying player's non-death-persistent auras while keeping `SPELL_ATTR_EX3_DEATH_PERSISTENT`
/// holders (Warrior stances, Paladin auras, flasks, Resurrection Sickness).
/// upstream: `Unit::RemoveAllAurasOnDeath` (`!holder->IsDeathPersistent()`).
pub(crate) fn clear_unit_auras_on_death(
    world: &mut MapState,
    unit: ObjectGuid,
) -> Vec<auras::ActiveAura> {
    let spell_store = &world.sim.spell_store;
    let state = &mut world.sim.aura;
    state.health_keepers.remove(&unit);
    state
        .party_area_copies
        .retain(|&(holder, ..), _| holder != unit);
    state
        .pet_area_copies
        .retain(|&(holder, ..), _| holder != unit);
    state
        .party_area_sources
        .retain(|&(caster, _)| caster != unit);
    state.book.clear_except(unit, |aura| {
        spell_store
            .get(aura.spell)
            .is_some_and(spells::is_death_persistent)
    })
}

/// Applies `template` from `caster` to `target` as an area-aura copy of the caster's own `source`
/// aura: the copy takes the remaining time of that aura (`GetAuraDuration()`), not its own spell's
/// duration.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `AreaAura::Update` (:556-559 —
/// `CreateSpellAuraHolder`, `holder->SetAuraDuration(GetAuraDuration())`)
pub(crate) fn apply_area_aura_copy(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    source: u32,
    template: &spells::SpellTemplate,
    combo: u8,
    mask: u8,
) {
    let now = Instant::now().into_std();
    world.sim.aura.area_copy_remaining = world
        .sim
        .aura
        .book
        .of(caster)
        .iter()
        .find(|aura| aura.spell == source && aura.caster == caster)
        .map(|aura| AreaCopyRemaining(aura.expires_at.map(|at| at.saturating_duration_since(now))));
    apply_spell_auras(world, caster, target, template, combo, mask);
    world.sim.aura.area_copy_remaining = None;
}

/// Asks `spell`'s bound aura script whether ground object `object`, laid by `caster`, may reach
/// `target` this update; an unscripted spell lets every unit through.
///
/// upstream: classic/src/game/Entities/DynamicObject.cpp
/// `DynamicObject::OnPersistentAreaAuraCheckTarget` (:217-222)
pub(crate) fn dispatch_persistent_area_check_target(
    world: &mut MapState,
    spell: u32,
    object: ObjectGuid,
    caster: ObjectGuid,
    target: ObjectGuid,
) -> bool {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.aura_script(spell) else {
        return true;
    };
    let mut ctx = ScriptCtx {
        task: world,
        me: caster,
    };
    script.on_persistent_area_aura_check_target(&mut ctx, object, target)
}

/// Tells `spell`'s bound aura script that ground object `object`, laid by `caster`, has run out.
///
/// upstream: classic/src/game/Entities/DynamicObject.cpp `DynamicObject::OnPersistentAreaAuraEnd`
/// (:211-215)
pub(crate) fn dispatch_persistent_area_end(
    world: &mut MapState,
    spell: u32,
    object: ObjectGuid,
    caster: ObjectGuid,
) {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.aura_script(spell) else {
        return;
    };
    let mut ctx = ScriptCtx {
        task: world,
        me: caster,
    };
    script.on_persistent_area_aura_end(&mut ctx, object);
}

/// Builds a new holder of `spell` on `target` around ground object slot `slot`'s
/// `PersistentAreaAura`, from `caster`: the aura takes the cast's `damage` the object carries, not
/// a roll of its own, and the holder lasts as long as the object has left (`remaining`), not the
/// spell's own duration.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:286-292, `CreateSpellAuraHolder` + `new PersistentAreaAura(…, &i_dynobject.GetDamage(), …)` +
/// `holder->SetAuraDuration(i_dynobject.GetDuration())`)
pub(crate) fn apply_persistent_area_aura(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    slot: usize,
    damage: u32,
    remaining: std::time::Duration,
) {
    let mut pinned = [None; 3];
    if let Some(cell) = pinned.get_mut(slot) {
        *cell = Some(damage);
    }
    let mask = u8::try_from(slot).map_or(0, |slot| 1_u8 << slot);
    world.sim.aura.area_copy_remaining = Some(AreaCopyRemaining(Some(remaining)));
    world.sim.aura.pinned_values = Some(pinned);
    apply_spell_auras(world, caster, target, spell, 0, mask);
    world.sim.aura.area_copy_remaining = None;
    world.sim.aura.pinned_values = None;
}

/// Adds ground object slot `slot`'s `PersistentAreaAura` to `caster`'s standing `spell` holder on
/// `target` — a sibling slot's object (or an earlier cast's) built it — as one more `Aura` on that
/// holder, built from the cast's `damage` the object carries. The holder's other slots, its
/// duration and its periodic clock are untouched.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:272-278, `holder->AddAura(Aur, eff_index)` + `target->AddAuraToModList(Aur)` +
/// `Aur->ApplyModifier(true, true)`)
pub(crate) fn add_persistent_area_slot(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    slot: usize,
    damage: u32,
) {
    let Ok(slot_index) = u8::try_from(slot) else {
        return;
    };
    let bit = 1_u8 << slot_index;
    let masked = spells::aura_slots_within(spell, bit);
    let template = masked.as_ref().unwrap_or(spell);
    // The added `Aura`'s tick period takes the caster's `SPELLMOD_ACTIVATION_TIME`, as every
    // `Aura` constructor does. upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura`
    // (:280-286)
    let activation_modded = activation_time_template(world, caster, template);
    let template = activation_modded.as_ref().unwrap_or(template);
    let mut rolled = [(0_u32, 0_u32); 3];
    let mut pinned = [None; 3];
    if let (Some(cell), Some(pin)) = (rolled.get_mut(slot), pinned.get_mut(slot)) {
        *cell = (template.apply_aura.get(slot).copied().unwrap_or(0), damage);
        *pin = Some(damage);
    }
    fold_aura_amounts(world, caster, target, template, 0, &mut rolled, pinned);
    let value = rolled.get(slot).map_or(0, |&(_, value)| value);
    // The holder is split back into its slots by the WHOLE spell; only the added slot's period
    // comes from the activation-modded template.
    let mut whole = spell.clone();
    if let (Some(period), Some(&modded)) =
        (whole.amplitude.get_mut(slot), template.amplitude.get(slot))
    {
        *period = modded;
    }
    if !world.sim.aura.book.add_holder_slot(
        target,
        &whole,
        caster,
        slot,
        value,
        Instant::now().into_std(),
    ) {
        return;
    }
    let holder_slot = world
        .sim
        .aura
        .book
        .of(target)
        .iter()
        .find(|aura| aura.spell == spell.id && aura.caster == caster)
        .map(|aura| aura.slot);
    if let Some(holder_slot) = holder_slot {
        let pairs = auras::slot_fields(world.sim.aura.book.of(target), holder_slot);
        world.broadcast_raw_near(target, &pairs);
    }
    // The added `Aura`'s own `ApplyModifier(true)` runs its `OnApply` ahead of its handler.
    // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:676-691)
    dispatch_aura_script_apply(world, target, spell.id, caster, slot);
    world.aura_side_effects(target, template, true);
    refresh_aura_modifiers(world, target);
}

/// Hands one `Aura`'s arrival on a standing holder to its native `AuraScript` — the counterpart of
/// [`dispatch_aura_script_removal`] for an aura added after the holder was built.
///
/// `eff_index` is the added `Aura`'s effect slot.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::OnApply` (:6128) with `apply = true`,
/// called from `Aura::ApplyModifier` (:676-691)
pub(crate) fn dispatch_aura_script_apply(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
    eff_index: usize,
) {
    let registry = world.sim.script_services.registry.clone();
    if let Some(script) = registry.aura_script(spell) {
        let mut ctx = ScriptCtx {
            task: world,
            me: holder,
        };
        script.on_apply(&mut ctx, caster, eff_index);
    }
}

/// Takes ground object slot `slot`'s `PersistentAreaAura` off `caster`'s `spell` holder on `target`
/// — the unit left the field, or the field is gone — leaving the holder's other slots on. The
/// holder goes, with the full removal, once this was its last slot. Either way the slot's aura
/// script hears the removal, with `mode`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:636-664) →
/// classic/src/game/Entities/Unit.cpp `Unit::RemoveSingleAuraFromSpellAuraHolder` (:5392-5402,
/// `RemoveSpellAuraHolder` for the last aura, else `RemoveAura` → `Aura::ApplyModifier(false)`)
pub(crate) fn remove_persistent_area_slot(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    slot: usize,
    mode: scripts::AuraRemoveMode,
) {
    let Ok(slot_index) = u8::try_from(slot) else {
        return;
    };
    let bit = 1_u8 << slot_index;
    let Some((held, holder_slot)) = world
        .sim
        .aura
        .book
        .of(target)
        .iter()
        .find(|aura| aura.spell == spell.id && aura.caster == caster)
        .map(|aura| (aura.effect_mask, aura.slot))
    else {
        return;
    };
    if held & bit == 0 {
        return;
    }
    if held == bit {
        remove_caster_aura_with_mode(world, target, spell.id, caster, mode);
        return;
    }
    world
        .sim
        .aura
        .book
        .remove_holder_slot(target, spell, caster, slot);
    let pairs = auras::slot_fields(world.sim.aura.book.of(target), holder_slot);
    world.broadcast_raw_near(target, &pairs);
    let masked = spells::aura_slots_within(spell, bit);
    world.aura_side_effects(target, masked.as_ref().unwrap_or(spell), false);
    refresh_aura_modifiers(world, target);
    // The removed `Aura`'s `ApplyModifier(false)` runs its `OnApply(false)` after its handler.
    // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:676-691)
    dispatch_aura_script_removal(world, target, spell.id, caster, mode, bit);
}

/// The stack count of `caster`'s `spell_id` holder on `holder` (`GetStackAmount()`), at least 1.
pub(crate) fn holder_stack_amount(
    world: &MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell_id: u32,
) -> u32 {
    world
        .sim
        .aura
        .book
        .of(holder)
        .iter()
        .find(|aura| aura.spell == spell_id && aura.caster == caster)
        .map_or(1, |aura| aura.stacks.max(1))
}

/// Whether a `PERIODIC_DAMAGE` effect takes the SPELL bonus steps rather than the MELEE ones. The
/// done side (`taken == false`) splits on the damage class alone (`NONE`/`MAGIC` vs
/// `MELEE`/`RANGED`); the taken side additionally sends a class-`NONE` BLEED through the melee
/// step.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage` (:3221-3231) /
/// `Aura::PeriodicTick` (:4552-4561, `isNotBleed`)
fn dot_uses_spell_bonus(spell: &spells::SpellTemplate, slot: usize, taken: bool) -> bool {
    /// `MECHANIC_BLEED`. upstream: classic/src/game/Globals/SharedDefines.h:378.
    const MECHANIC_BLEED: u32 = 15;
    // `GetEffectMechanic`: the effect's own mechanic, else the spell's.
    let mechanic = match spell.effect_mechanic.get(slot).copied().unwrap_or(0) {
        0 => spell.mechanic,
        effect => effect,
    };
    match spell.dmg_class {
        spells::DAMAGE_CLASS_MAGIC => true,
        spells::DAMAGE_CLASS_NONE => !taken || mechanic != MECHANIC_BLEED,
        _ => false,
    }
}

/// Dispatches an aura's `OnPeriodicTickEnd` script, if one is bound to `spell_id`. `caster` is the
/// unit that applied the aura, threaded through so a follow-up cast the script makes is owned by
/// the caster (Regrowth's Idol heal). upstream: `AuraScript::OnPeriodicTickEnd` reading
/// `aura->GetCaster()`.
pub(crate) fn dispatch_aura_tick_end(
    world: &mut MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell_id: u32,
) {
    if world
        .sim
        .script_services
        .registry
        .aura_script(spell_id)
        .is_none()
    {
        return;
    }
    let registry = world.sim.script_services.registry.clone();
    let mut ctx = ScriptCtx {
        task: world,
        me: holder,
    };
    if let Some(script) = registry.aura_script(spell_id) {
        script.on_periodic_tick_end(&mut ctx, caster);
    }
}

/// Runs the unit heartbeats due this tick, in `Unit::Heartbeat`'s order: every aura's
/// `OnHeartbeat` whose beat came due — the food/drink munch/sip visual; the context's `me` is the
/// holder, `caster` the unit that applied the aura — then the `PROC_FLAG_HEARTBEAT` proc event of
/// each unit holding an aura keyed on it ([`tick_heartbeat_procs`]).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Heartbeat` (:539-557), on the 5 s
/// `WorldObject::m_heartBeatTimer`
pub(crate) fn tick_aura_heartbeats(world: &mut MapState, now: Instant) {
    let due = world.sim.aura.book.due_heartbeats(now.into_std());
    if world.sim.script_services.registry.has_aura_scripts() {
        let registry = world.sim.script_services.registry.clone();
        for &(holder, caster, spell_id) in &due {
            let Some(script) = registry.aura_script(spell_id) else {
                continue;
            };
            let mut ctx = ScriptCtx {
                task: world,
                me: holder,
            };
            script.on_heartbeat(&mut ctx, caster);
        }
    }
    tick_heartbeat_procs(world, &due, now);
}

/// Whether an aura of `spell` keys a proc on its holder's heartbeat: the spell's own `procFlags`
/// or its `spell_proc_event` row's carry `PROC_FLAG_HEARTBEAT`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder` (:4863-4865) /
/// `Unit::RemoveSpellAuraHolder` (:5373-5378)
fn is_heartbeat_proc_spell(world: &MapState, spell: u32) -> bool {
    let store = &world.sim.spell_store;
    store
        .get(spell)
        .is_some_and(|template| template.proc_flags & spells::PROC_FLAG_HEARTBEAT != 0)
        || store
            .proc_event(spell)
            .is_some_and(|row| row.proc_flags & spells::PROC_FLAG_HEARTBEAT != 0)
}

/// Raises `PROC_FLAG_HEARTBEAT` on every unit whose heartbeat came due while it holds an aura keyed
/// on it — no victim, no spell, no damage, no outcome — once per beat however many such auras it
/// holds. A unit's beat is found through its auras' own beats (`due`, every five seconds from each
/// apply): the first such aura to beat fires the event and fixes the unit's five-second rhythm from
/// there. A unit that no longer holds one (or has left the map) drops out on its next beat.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Heartbeat` (:550-551,
/// `if (m_hasHeartbeatProcCounter) ProcDamageAndSpell(ProcSystemArguments(this, nullptr,
/// PROC_FLAG_HEARTBEAT, PROC_FLAG_NONE, PROC_EX_NONE, 0, 0))`)
fn tick_heartbeat_procs(world: &mut MapState, due: &[(ObjectGuid, ObjectGuid, u32)], now: Instant) {
    /// upstream: classic/src/game/Entities/Object.h `WorldObject::GetHeartbeatDuration` (5000 ms)
    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(5);
    let at = now.into_std();
    let mut beating: Vec<ObjectGuid> = Vec::new();
    for &(holder, _, spell) in due {
        if !world.sim.aura.heartbeat_procs.contains_key(&holder)
            && !beating.contains(&holder)
            && is_heartbeat_proc_spell(world, spell)
        {
            beating.push(holder);
        }
    }
    for &holder in &beating {
        world
            .sim
            .aura
            .heartbeat_procs
            .insert(holder, at + HEARTBEAT);
    }
    let rescheduled: Vec<ObjectGuid> = world
        .sim
        .aura
        .heartbeat_procs
        .iter()
        .filter(|&(holder, &next)| next <= at && !beating.contains(holder))
        .map(|(&holder, _)| holder)
        .collect();
    for holder in rescheduled {
        let holds = world.sim.map.get(holder).is_some()
            && world
                .sim
                .aura
                .book
                .of(holder)
                .iter()
                .any(|aura| is_heartbeat_proc_spell(world, aura.spell));
        if !holds {
            world.sim.aura.heartbeat_procs.remove(&holder);
            continue;
        }
        // `while (m_heartBeatTimer.Passed())`: every beat that elapsed fires.
        while let Some(next) = world
            .sim
            .aura
            .heartbeat_procs
            .get(&holder)
            .copied()
            .filter(|&next| next <= at)
        {
            world
                .sim
                .aura
                .heartbeat_procs
                .insert(holder, next + HEARTBEAT);
            beating.push(holder);
        }
    }
    for holder in beating {
        world.trigger_procs(
            holder,
            ObjectGuid::EMPTY,
            spells::PROC_FLAG_HEARTBEAT,
            // `PROC_EX_NONE`
            0,
            0,
            0,
            now,
        );
    }
}

/// Runs the periodic-trigger `AuraScript` bound to `spell_id`, if any. The returned action either
/// lets the engine cast normally, redirects that cast, or suppresses it while the script performs
/// its own action. upstream: `AuraScript::OnPeriodicTrigger`.
pub(crate) fn dispatch_aura_periodic_trigger(
    world: &mut MapState,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell_id: u32,
) -> Option<PeriodicTriggerAction> {
    let registry = world.sim.script_services.registry.clone();
    let script = registry.aura_script(spell_id)?;
    let mut ctx = ScriptCtx {
        task: world,
        me: holder,
    };
    let action = script.periodic_trigger_action(&mut ctx, caster);
    if action == PeriodicTriggerAction::Suppress {
        script.on_periodic_trigger(&mut ctx, caster);
    }
    Some(action)
}

/// Sets or clears a `UNIT_FIELD_AURASTATE` bit and broadcasts the field — the client
/// gates reactive ability buttons (Revenge) on these bits.
///
/// upstream: `Unit::ModifyAuraState`.
pub(crate) fn modify_aura_state(world: &mut MapState, unit: ObjectGuid, state: u32, on: bool) {
    /// upstream: UpdateFields.h.
    const UNIT_FIELD_AURASTATE: u16 = 125;
    let bits = world.sim.aura.states.entry(unit).or_insert(0);
    let bit = 1_u32 << (state - 1);
    let next = if on { *bits | bit } else { *bits & !bit };
    if next == *bits {
        return;
    }
    *bits = next;
    if next == 0 {
        world.sim.aura.states.remove(&unit);
    }
    world.broadcast_raw_near(unit, &[(UNIT_FIELD_AURASTATE, next)]);
}

/// Whether the unit currently holds an aura-state bit (`Spell.dbc` `CasterAuraState`).
pub(crate) fn has_aura_state(world: &MapState, unit: ObjectGuid, state: u32) -> bool {
    state == 0
        || world
            .sim
            .aura
            .states
            .get(&unit)
            .is_some_and(|bits| bits & (1 << (state - 1)) != 0)
}

/// Drops the auras on `unit` that `mask` interrupts (movement breaks food/drink, damage breaks
/// fragile buffs), with full field cleanup.
pub(crate) fn interrupt_auras(world: &mut MapState, unit: ObjectGuid, mask: u32) {
    // Spell id `0` is never a live aura, so this is the excepting form with no exception.
    interrupt_auras_except(world, unit, mask, 0);
}

/// [`interrupt_auras`], sparing the aura `except` applied — for the invulnerability handlers, which
/// run the purge from INSIDE the apply of an aura that itself carries the purged interrupt flag.
///
/// upstream: classic/src/game/Entities/Unit.cpp
/// `Unit::RemoveAurasWithInterruptFlags(uint32 flags, SpellAuraHolder* except)`
pub(crate) fn interrupt_auras_except(
    world: &mut MapState,
    unit: ObjectGuid,
    mask: u32,
    except: u32,
) {
    let removed = world.sim.aura.book.interrupted_except(unit, mask, except);
    finish_interrupted(world, unit, removed);
}

/// `Unit::DealDamage`'s own interrupt walk: drops the auras on the struck `unit` that the damage
/// `mask` interrupts, sparing the hitting spell's own auras (`hitting_spell`, upstream's
/// `spellInfo`: "Not drop auras added by self") and — for a projectile — every aura applied at or
/// after the moment the spell started travelling (`travelling_since`): "spells which started
/// travelling sooner than aura application should not be broken". Each spell found is removed
/// whole, as `RemoveAurasDueToSpell` removes it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealDamage` (:919-947)
pub(crate) fn interrupt_auras_on_damage(
    world: &mut MapState,
    unit: ObjectGuid,
    mask: u32,
    hitting_spell: Option<u32>,
    travelling_since: Option<std::time::Instant>,
) {
    let mut spells: Vec<u32> = world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .filter(|aura| {
            aura.interrupt_flags & mask != 0
                && hitting_spell != Some(aura.spell)
                && travelling_since.is_none_or(|since| aura.applied_at < since)
        })
        .map(|aura| aura.spell)
        .collect();
    if spells.is_empty() {
        return;
    }
    spells.dedup();
    let removed = world.sim.aura.book.take_spells(unit, &spells);
    finish_interrupted(world, unit, removed);
}

/// The field cleanup and removal hooks for auras an interrupt took off `unit`.
fn finish_interrupted(world: &mut MapState, unit: ObjectGuid, removed: Vec<auras::ActiveAura>) {
    for aura in removed {
        let pairs = auras::clear_fields(world.sim.aura.book.of(unit), aura.slot);
        world.broadcast_raw_near(unit, &pairs);
        shift_health_on_remove(world, unit, &aura);
        if !aura.modifiers.is_empty() {
            refresh_aura_modifiers(world, unit);
        }
        forget_saved_aura(world, unit, aura.spell, aura.caster);
        on_aura_removed(
            world,
            unit,
            aura.spell,
            aura.caster,
            aura.diminish_group,
            aura.effect_mask,
        );
        dispatch_aura_script_removal(
            world,
            unit,
            aura.spell,
            aura.caster,
            scripts::AuraRemoveMode::Default,
            aura.effect_mask,
        );
    }
}

/// Hands an aura's departure to its native `AuraScript`, telling it HOW the aura left so a handler
/// can react to one departure and not another — Curse of Doom's Doomguard summon fires only on
/// [`scripts::AuraRemoveMode::Death`], the taming rod's beast-despawn only on
/// [`scripts::AuraRemoveMode::Expire`].
///
/// Every removal path runs it, because the C++ hook hangs off `Aura::ApplyModifier(apply = false)`
/// — the one funnel every `Unit::Remove*Aura*` overload passes through — and the script reads
/// `Aura::GetRemoveMode()` from there. A path that skips this leaves a script's `on_remove`
/// silently dead on that path.
///
/// `effect_mask` is the departing holder's (or slot's) effect mask: the hook runs once per `Aura`
/// in it — per aura-bearing slot — in effect order, as each `Aura` of a removed holder runs its own
/// `ApplyModifier(false)`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp [`Aura::OnApply`] (:6128), called from
/// `Aura::ApplyModifier` (:676-691) and dispatching `SpellScript::OnApply(aura, apply)`.
pub(crate) fn dispatch_aura_script_removal(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
    mode: scripts::AuraRemoveMode,
    effect_mask: u8,
) {
    let registry = world.sim.script_services.registry.clone();
    let Some(script) = registry.aura_script(spell) else {
        return;
    };
    let store = std::sync::Arc::clone(&world.sim.spell_store);
    let Some(template) = store.get(spell) else {
        return;
    };
    for eff_index in spells::aura_effect_indices(template, effect_mask) {
        let mut ctx = ScriptCtx {
            task: world,
            me: holder,
        };
        script.on_remove(&mut ctx, caster, mode, eff_index);
    }
}

/// Removes one active aura with the full cleanup: slot fields, stat modifiers, persistence,
/// and the fade side effects (visuals, deferred cooldowns).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasDueToSpell` — whose remove mode
/// defaults to `AURA_REMOVE_BY_DEFAULT`.
pub(crate) fn remove_aura(world: &mut MapState, holder: ObjectGuid, spell: u32) {
    remove_aura_with_mode(world, holder, spell, scripts::AuraRemoveMode::Default);
}

/// [`remove_aura`] naming the reason the aura went, which the script hook hears.
pub(crate) fn remove_aura_with_mode(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    mode: scripts::AuraRemoveMode,
) {
    let Some(aura) = world.sim.aura.book.remove_spell(holder, spell) else {
        return;
    };
    let pairs = auras::clear_fields(world.sim.aura.book.of(holder), aura.slot);
    world.broadcast_raw_near(holder, &pairs);
    shift_health_on_remove(world, holder, &aura);
    if !aura.modifiers.is_empty() {
        refresh_aura_modifiers(world, holder);
    }
    forget_saved_aura(world, holder, aura.spell, aura.caster);
    on_aura_removed(
        world,
        holder,
        aura.spell,
        aura.caster,
        aura.diminish_group,
        aura.effect_mask,
    );
    dispatch_aura_script_removal(
        world,
        holder,
        aura.spell,
        aura.caster,
        mode,
        aura.effect_mask,
    );
    world.revert_charm_if_ended(holder);
    world.revert_scale_if_ended(holder, &aura);
}

/// Removes the aura one specific ITEM's spell put on `holder`, running the same slot/modifier/
/// script cleanup as [`remove_aura`]. An identical aura granted by another worn item is untouched,
/// so unequipping one of a matched pair keeps the other's share of the bonus.
///
/// upstream: `Unit::RemoveAurasDueToItemSpell`.
pub(crate) fn remove_item_aura(
    world: &mut MapState,
    holder: ObjectGuid,
    item: ObjectGuid,
    spell: u32,
) {
    let Some(aura) = world.sim.aura.book.remove_item_spell(holder, item, spell) else {
        return;
    };
    let pairs = auras::clear_fields(world.sim.aura.book.of(holder), aura.slot);
    world.broadcast_raw_near(holder, &pairs);
    shift_health_on_remove(world, holder, &aura);
    if !aura.modifiers.is_empty() {
        refresh_aura_modifiers(world, holder);
    }
    forget_saved_aura(world, holder, aura.spell, aura.caster);
    on_aura_removed(
        world,
        holder,
        aura.spell,
        aura.caster,
        aura.diminish_group,
        aura.effect_mask,
    );
    dispatch_aura_script_removal(
        world,
        holder,
        aura.spell,
        aura.caster,
        scripts::AuraRemoveMode::Default,
        aura.effect_mask,
    );
    world.revert_charm_if_ended(holder);
    world.revert_scale_if_ended(holder, &aura);
}

/// Drops one stack of `spell` on `holder`, rescaling its magnitudes; the last stack removes the
/// aura entirely (clearing its slot). The displayed stack count refreshes on the next
/// (re)application — only the modifier total is re-derived live here. upstream: Hakkar's
/// power-down (`SpellAuraHolder::ModStackAmount(-1)`).
pub(crate) fn remove_aura_stack(world: &mut MapState, holder: ObjectGuid, spell: u32) {
    remove_aura_stack_with_mode(world, holder, spell, scripts::AuraRemoveMode::Default);
}

/// [`remove_aura_stack`], but naming the reason the stack went — so the script hook the LAST stack
/// fires hears it. Only the final stack removes the holder, and only a removed holder carries a
/// remove mode: upstream's `ModStackAmount` returns `true` exactly when the holder is spent, and
/// only then does the caller reach `RemoveSpellAuraHolder(holder, mode)`. Intermediate stack drops
/// dispatch nothing here for the same reason.
///
/// upstream: classic/src/game/Entities/Unit.cpp [`Unit::RemoveAuraHolderDueToSpellByDispel`]
/// (:5082) — `if (holder->ModStackAmount(-int32(stackAmount), nullptr))
/// RemoveSpellAuraHolder(holder, AURA_REMOVE_BY_DISPEL)`.
pub(crate) fn remove_aura_stack_with_mode(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    mode: scripts::AuraRemoveMode,
) {
    let removed = world.sim.aura.book.remove_stack(holder, spell);
    finish_stack_removal(world, holder, removed, mode);
}

/// [`remove_aura_stack_with_mode`] on `caster`'s holder of `spell` only: a dispel removes the
/// holder it picked, keyed by spell and caster, so another caster's copy of the same debuff stays.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAuraHolderDueToSpellByDispel`
/// (:5082, `GetSpellAuraHolder(spellId, casterGuid)`)
pub(crate) fn remove_caster_aura_stack_with_mode(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
    mode: scripts::AuraRemoveMode,
) {
    let removed = world
        .sim
        .aura
        .book
        .remove_caster_stack(holder, spell, caster);
    finish_stack_removal(world, holder, removed, mode);
}

/// The cleanup after a stack came off: a spent holder's slot, modifiers, saved row, removal
/// hooks and script dispatch; a merely thinner one re-derives the modifier total.
fn finish_stack_removal(
    world: &mut MapState,
    holder: ObjectGuid,
    removed: Option<auras::ActiveAura>,
    mode: scripts::AuraRemoveMode,
) {
    let Some(removed) = removed else {
        // A stack dropped (or the aura was absent): the modifier total changed.
        refresh_aura_modifiers(world, holder);
        return;
    };
    let pairs = auras::clear_fields(world.sim.aura.book.of(holder), removed.slot);
    world.broadcast_raw_near(holder, &pairs);
    if mode != scripts::AuraRemoveMode::Death {
        shift_health_on_remove(world, holder, &removed);
    }
    if !removed.modifiers.is_empty() {
        refresh_aura_modifiers(world, holder);
    }
    forget_saved_aura(world, holder, removed.spell, removed.caster);
    on_aura_removed(
        world,
        holder,
        removed.spell,
        removed.caster,
        removed.diminish_group,
        removed.effect_mask,
    );
    dispatch_aura_script_removal(
        world,
        holder,
        removed.spell,
        removed.caster,
        mode,
        removed.effect_mask,
    );
    world.revert_scale_if_ended(holder, &removed);
}

/// Takes a leaving holder back out of its diminishing group's stack and restamps the group's clock,
/// so the 15-second decay window runs from the crowd control WEARING OFF rather than from the cast.
///
/// Deliberately ungated on the aura slot. Upstream registers the holder unconditionally in
/// `_AddSpellAuraHolder` but unregisters it only when the holder held a VISIBLE aura slot, so a
/// crowd control that arrived with all sixteen debuff slots full leaks a stack the unit never gets
/// back — and a leaked stack pins that group's diminishing level until the unit dies. Written
/// symmetrically here and reported as `U12` in `docs/porting/UPSTREAM_BUGS.md`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp
/// `SpellAuraHolder::_RemoveSpellAuraHolder` (:5335-5337)
fn unregister_diminishing_aura(
    world: &mut MapState,
    holder: ObjectGuid,
    diminish_group: spells::DiminishingGroup,
) {
    if diminish_group == spells::DiminishingGroup::None {
        return;
    }
    world
        .sim
        .aura
        .diminishing
        .note_aura(holder, diminish_group, false, Instant::now().into_std());
}

/// Starts the deferred cooldown of a cooldown-on-event spell once its aura is gone, and
/// tells the client to begin its timer (`SMSG_COOLDOWN_EVENT`; the client derives the
/// duration from its own Spell.dbc).
///
/// upstream: `SpellAuraHolder` cleanup → `Player::AddCooldown` (the `haveToSendEvent` arm).
/// The spell-specific boost package a holder gains with an aura and loses with it: while Bestial
/// Wrath (19574) holds on the hunter's pet, the pet carries the four CC-immunity spells
/// 24395/24396/24397/26592, self-cast (their implicit target is the caster, so upstream's
/// `boostCaster = m_target` casts them on the holder) and stripped when the carrier leaves by any
/// path.
///
/// The second package is the polymorph regeneration: any `SPELLFAMILY_MAGE` aura whose spell
/// carries `MECHANIC_POLYMORPH` hands the sheep the hidden 12939 heal, which is why a polymorphed
/// unit regenerates 10% of its maximum health a second and loses it the instant the sheep breaks.
///
/// The family gate is the reference's, not an approximation: the mechanic test sits AFTER a
/// `switch (SpellFamilyName)` whose every other arm `return`s, so only the mage's own polymorphs
/// (118 / 12824-12826 / 23603 / 28270-28272) reach it. The 24 `SPELLFAMILY_GENERIC` mechanic-17
/// rows — Hex, the Leper Gnome and Ghost costumes, Chemical Peel — deliberately do not regenerate.
///
/// Of the reference's arms only `SPELLFAMILY_GENERIC`'s Stoneform is left out; it rides the port's
/// dispel-immunity handling instead.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::HandleSpellSpecificBoosts`
/// (:5572-5652 — the `case 19574` arm and the `Mechanic == MECHANIC_POLYMORPH` tail)
fn spell_specific_boosts(world: &mut MapState, holder: ObjectGuid, spell_id: u32, apply: bool) {
    /// Bestial Wrath, and the immunity spells it carries. upstream: the `case 19574`
    /// `boostSpells.push_back` list.
    const BESTIAL_WRATH: u32 = 19_574;
    const BESTIAL_WRATH_BOOSTS: [u32; 4] = [24_395, 24_396, 24_397, 26_592];
    let Some((family, mechanic)) = world
        .sim
        .spell_store
        .get(spell_id)
        .map(|template| (template.family_name, template.mechanic))
    else {
        return;
    };
    let mut boosts: Vec<u32> = Vec::new();
    // The reference's family switch: `SPELLFAMILY_MAGE` falls straight through to the mechanic
    // test below, `SPELLFAMILY_HUNTER` only for Bestial Wrath, everything else `return`s.
    match family {
        spells::SPELLFAMILY_MAGE => {}
        spells::SPELLFAMILY_HUNTER if spell_id == BESTIAL_WRATH => {
            boosts.extend_from_slice(&BESTIAL_WRATH_BOOSTS);
        }
        _ => return,
    }
    // `if (GetSpellProto()->Mechanic == MECHANIC_POLYMORPH) boostSpells.push_back(12939);`
    if mechanic == MECHANIC_POLYMORPH {
        boosts.push(POLYMORPH_HEAL);
    }
    for boost in boosts {
        if apply {
            // `boostCaster->CastSpell(boostTarget, boostEntry, TRIGGERED_OLD_TRIGGERED)` — the
            // holder self-casts the boost.
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(world, holder, boost, holder, 0, None, None, true);
        } else {
            // `m_target->RemoveAurasByCasterSpell(spellId, casterGuid)` — the holder is the
            // recorded caster, so a plain by-spell removal from the holder is the same set.
            remove_aura(world, holder, boost);
        }
    }
}

/// Burning Adrenaline, the main-target version Vaelastrasz casts on his tank. upstream: `18173`.
const BURNING_ADRENALINE_TARGET: u32 = 18_173;
/// Burning Adrenaline, the version he casts on a random caster. upstream: `23620`.
const BURNING_ADRENALINE_CASTER: u32 = 23_620;
/// The fire blast the holder deals to the friendlies around him when it ends. upstream: `23478`.
const BURNING_ADRENALINE_EXPLOSION: u32 = 23_478;
/// The instakill the holder casts on himself right after. upstream: `23644`.
const BURNING_ADRENALINE_DEATH: u32 = 23_644;

/// Zandalarian Hero Charm's use aura — a dummy whose apply casts the stacking 24659 buff.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 24658`).
pub(crate) const UNSTABLE_POWER: u32 = 24_658;
/// Unstable Power's stacking spell-power buff. upstream: `24659`.
pub(crate) const UNSTABLE_POWER_BUFF: u32 = 24_659;
/// Zandalarian Hero Medallion's use aura — a dummy whose apply casts the stacking 24662 buff.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 24661`).
pub(crate) const RESTLESS_STRENGTH: u32 = 24_661;
/// Restless Strength's stacking damage buff. upstream: `24662`.
pub(crate) const RESTLESS_STRENGTH_BUFF: u32 = 24_662;

/// The two Zandalarian trinket dummies: applying one makes its caster cast the stacking buff on
/// the holder (it lands fully stacked); removing it — by any mode — strips the buff.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 24658` /
/// `case 24661`, :1492-1519 — `caster->CastSpell(target, buff, TRIGGERED_OLD_TRIGGERED, …)` /
/// `target->RemoveAurasDueToSpell(buff)`)
fn zandalarian_trinket_dummy(
    world: &mut MapState,
    caster: ObjectGuid,
    holder: ObjectGuid,
    spell_id: u32,
    apply: bool,
) {
    let buff = match spell_id {
        UNSTABLE_POWER => UNSTABLE_POWER_BUFF,
        RESTLESS_STRENGTH => RESTLESS_STRENGTH_BUFF,
        _ => return,
    };
    if apply {
        // `Unit* caster = GetCaster(); if (!caster) return;`
        if world.sim.map.get(caster).is_none() {
            return;
        }
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(world, caster, buff, holder, 0, None, None, true);
    } else {
        remove_all_auras_of_spell(world, holder, buff);
    }
}

/// The `SPELL_AURA_MOD_INCREASE_HEALTH` holders whose amount moves CURRENT health along with the
/// maximum: Growl of Fortitude, Last Stand's 12976 and Warchief's Blessing. Every other carrier of
/// aura 34 raises the maximum only.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
/// (`case 4148: case 12976: case 16609:`, :3676-3701)
const HEALTH_SHIFT_AURAS: [u32; 3] = [4148, 12_976, 16_609];

/// `SPELL_AURA_MOD_INCREASE_HEALTH`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
const AURA_MOD_INCREASE_HEALTH: u32 = 34;

/// The amount a [`HEALTH_SHIFT_AURAS`] holder adds to health: its aura-34 modifier total.
fn health_shift_amount(modifiers: &[(u32, i32, i32)]) -> i32 {
    modifiers
        .iter()
        .filter(|&&(kind, ..)| kind == AURA_MOD_INCREASE_HEALTH)
        .map(|&(.., amount)| amount)
        .sum()
}

/// Writes `health` onto `unit` and broadcasts it.
fn write_unit_health(world: &mut MapState, unit: ObjectGuid, health: u32) {
    let Some(entity) = world.sim.map.get_mut(unit) else {
        return;
    };
    entity.set_health(health);
    world.broadcast_health(unit, health, unit.is_player());
}

/// The current-health amount a [`HEALTH_SHIFT_AURAS`] holder that `spell` is about to REPLACE on
/// `target` carries — the holder `AuraBook::apply_holder` refreshes in place. Upstream removes that
/// holder first (`AURA_REMOVE_BY_STACK`, which is not a death removal, so it takes its health back)
/// before the fresh one adds its own.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder`
/// (`RemoveSpellAuraHolder(foundHolder, AURA_REMOVE_BY_STACK)`)
pub(crate) fn health_shift_replaced(
    world: &MapState,
    target: ObjectGuid,
    spell: &spells::SpellTemplate,
    caster: ObjectGuid,
    stacks_across_casters: bool,
) -> Option<i32> {
    if !HEALTH_SHIFT_AURAS.contains(&spell.id) {
        return None;
    }
    world
        .sim
        .aura
        .book
        .of(target)
        .iter()
        .find(|aura| aura.spell == spell.id && (!stacks_across_casters || aura.caster == caster))
        .map(|aura| health_shift_amount(&aura.modifiers))
}

/// The apply half of the [`HEALTH_SHIFT_AURAS`] arm, run once the new maximum is in place: the
/// health the holder stood at before the application (`health_before`) loses the amount of the
/// holder it replaced, if any, exactly as that holder's removal would have taken it (to `1` when it
/// would not survive the cut), then gains the new holder's amount, capped at the new maximum.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
/// (`HandleStatModifier(UNIT_MOD_HEALTH, TOTAL_VALUE, amount, true); ModifyHealth(amount)`)
pub(crate) fn shift_health_on_apply(
    world: &mut MapState,
    target: ObjectGuid,
    spell: u32,
    health_before: u32,
    replaced: Option<i32>,
) {
    if !HEALTH_SHIFT_AURAS.contains(&spell) {
        return;
    }
    let Some(amount) = world
        .sim
        .aura
        .book
        .of(target)
        .iter()
        .find(|aura| aura.spell == spell)
        .map(|aura| health_shift_amount(&aura.modifiers))
    else {
        return;
    };
    let Some(max) = world.sim.map.get(target).map(Entity::max_health) else {
        return;
    };
    let base = replaced.map_or(i64::from(health_before), |old| {
        health_after_shift_removal(health_before, old)
    });
    let health = (base + i64::from(amount)).clamp(0, i64::from(max));
    write_unit_health(world, target, u32::try_from(health).unwrap_or(max));
}

/// The remove half of the [`HEALTH_SHIFT_AURAS`] arm, run BEFORE the maximum drops: current health
/// loses the holder's amount, or falls to `1` when it would not survive the cut. Only non-death
/// removals reach here — a death removal leaves health alone, and the death paths never call it.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
/// (`if (m_removeMode != AURA_REMOVE_BY_DEATH) { … ModifyHealth(-amount) … else SetHealth(1) }`)
pub(crate) fn shift_health_on_remove(
    world: &mut MapState,
    holder: ObjectGuid,
    aura: &auras::ActiveAura,
) {
    if !HEALTH_SHIFT_AURAS.contains(&aura.spell) {
        return;
    }
    let Some(health) = world.sim.map.get(holder).map(Entity::health) else {
        return;
    };
    // A dead holder has nothing to give back (upstream sheds every aura by death first).
    if health == 0 {
        return;
    }
    let after = health_after_shift_removal(health, health_shift_amount(&aura.modifiers));
    write_unit_health(world, holder, u32::try_from(after).unwrap_or(1));
}

/// `int32(health) > amount ? health - amount : 1` — the health a [`HEALTH_SHIFT_AURAS`] removal
/// leaves.
fn health_after_shift_removal(health: u32, amount: i32) -> i64 {
    if i64::from(health) > i64::from(amount) {
        i64::from(health) - i64::from(amount)
    } else {
        1
    }
}

/// The `SPELLFAMILY_GENERIC` id arms `Aura::HandleAuraDummy` runs on EVERY removal of a dummy
/// aura, whatever the mode:
///
/// - Frostwhisper's Lifeblood (17189): Ras Frostwhisper, its caster, is healed to full as he turns
///   back into his human form;
/// - Itch (25185 / 26077, the Hive'Zara wasps): the caster casts its follow-up (25187 / 26078) on
///   the holder.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (:1412-1426)
fn removed_generic_aura_dummy(
    world: &mut MapState,
    holder: ObjectGuid,
    spell_id: u32,
    caster: ObjectGuid,
) {
    const FROSTWHISPERS_LIFEBLOOD: u32 = 17189;
    const ITCH: [(u32, u32); 2] = [(25185, 25187), (26077, 26078)];
    if spell_id == FROSTWHISPERS_LIFEBLOOD
        && let Some(Entity::Creature(ras)) = world.sim.map.get(caster)
    {
        let max = ras.max_health;
        world.set_creature_health(caster, max);
    }
    if let Some(&(_, follow_up)) = ITCH.iter().find(|&&(itch, _)| itch == spell_id)
        && world.sim.map.get(caster).is_some()
    {
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(world, caster, follow_up, holder, 0, None, None, true);
    }
}

/// The id arms that run only when an aura runs OUT (`AURA_REMOVE_BY_EXPIRE`):
///
/// - Electromagnetic Gigaflux Reactivator (11826): its player caster discharges 11828 at the
///   holder, cast from the reactivator itself;
/// - Tranquilizing Poison (24002 / 24003): the holder falls asleep (24004).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (:1391-1400),
/// `Aura::HandlePeriodicManaLeech` (:3273-3287)
fn expired_aura_dummy(world: &mut MapState, holder: ObjectGuid, aura: &auras::ActiveAura) {
    const GIGAFLUX: u32 = 11826;
    const GIGAFLUX_DISCHARGE: u32 = 11828;
    const TRANQUILIZING_POISON: [u32; 2] = [24002, 24003];
    const TRANQUILIZING_SLEEP: u32 = 24004;
    if aura.spell == GIGAFLUX && aura.caster.is_player() && world.sim.map.get(aura.caster).is_some()
    {
        let item = aura.cast_item.map(|item| super::cast_state::ItemCast {
            item,
            base_charges: 0,
        });
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(
            world,
            aura.caster,
            GIGAFLUX_DISCHARGE,
            holder,
            0,
            item,
            None,
            true,
        );
    }
    if TRANQUILIZING_POISON.contains(&aura.spell) {
        super::cast_state::mark_next_cast_untargeted(world);
        super::cast_state::execute_cast(
            world,
            holder,
            TRANQUILIZING_SLEEP,
            holder,
            0,
            None,
            None,
            true,
        );
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "upstream's removal-side arms, one per line, in SpellAuraHolder::_RemoveSpellAuraHolder order"
)]
pub(crate) fn on_aura_removed(
    world: &mut MapState,
    holder: ObjectGuid,
    spell_id: u32,
    caster: ObjectGuid,
    diminish_group: spells::DiminishingGroup,
    effect_mask: u8,
) {
    unregister_diminishing_aura(world, holder, diminish_group);
    // Unregister any scripted-location entry this aura owned, on every removal path (expiry,
    // dispel, cancel, replace) — the C++ `OnApply(apply = false)` half of
    // `RegisterScriptedLocationAura`. Done before the player gate: a location aura may sit on a
    // creature too, and the registry must never leak a stale entry.
    unregister_scripted_locations(&mut world.sim.scripts.location_auras, holder, spell_id);
    // The per-aura script storage dies with the aura on every removal path — the C++ storage is
    // owned by the `Aura` and deleted in its destructor. Cheap and unconditional: only
    // script-bound auras ever put an entry here.
    world.sim.aura.apply_positions.remove(&(holder, spell_id));
    // Hunter Wyvern Sting: when the sleep aura leaves the victim (expiry, dispel, damage-break),
    // its hunter caster casts the paired poison DoT on the victim. Fired on every removal path.
    //
    // DELIBERATE DEVIATION (upstream defect U105, `docs/porting/UPSTREAM_BUGS.md`): upstream puts
    // this tail *after* `HandleAuraModStun`'s `if (target->HasAuraType(SPELL_AURA_MOD_STUN))
    // return;`, a guard that exists for `SetStunned(false)` bookkeeping — so a sleep ending on a
    // victim who happens to be stunned by something else (an Intimidation overlap) silently hands
    // over no DoT. The hand-over is a property of Wyvern Sting, not of the victim's other auras.
    // upstream: `Aura::HandleAuraModStun` (:2514 the early return, then the `SPELLFAMILY_HUNTER`
    // Wyvern Sting tail :2519-2545).
    if let Some(dot) = wyvern_sting_dot(spell_id)
        && caster.is_player()
    {
        super::cast_state::mark_next_cast_at_unit(world);
        super::cast_state::execute_cast(world, caster, dot, holder, 0, None, None, true);
    }
    // Vaelastrasz's Burning Adrenaline: whenever it leaves its holder, the holder blasts the
    // friendlies around him (23478) and then dies (23644, an instakill — "prevent durability
    // loss"). Both are the holder's own triggered casts, carrying the aura as their trigger.
    // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicTriggerSpell`
    // (`!apply`, `case 18173: case 23620:`, :3103-3112)
    if matches!(
        spell_id,
        BURNING_ADRENALINE_TARGET | BURNING_ADRENALINE_CASTER
    ) {
        for blast in [BURNING_ADRENALINE_EXPLOSION, BURNING_ADRENALINE_DEATH] {
            let previous = world
                .sim
                .cast
                .triggered_by_aura
                .insert((holder, blast), spell_id);
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(world, holder, blast, holder, 0, None, None, true);
            match previous {
                Some(previous) => world
                    .sim
                    .cast
                    .triggered_by_aura
                    .insert((holder, blast), previous),
                None => world.sim.cast.triggered_by_aura.remove(&(holder, blast)),
            };
        }
    }
    removed_generic_aura_dummy(world, holder, spell_id, caster);
    // A Warsong Gulch carrier losing the flag aura for any reason — a right-click cancel, a Divine
    // Shield / Ice Block / Blessing of Protection purge, a dispel — drops the flag. A removal the
    // battleground itself drives (death, capture, the drop) runs with the battleground state
    // already checked out, so `with_battleground` is a no-op there and nothing re-enters.
    // upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
    // `FlagAuraBg::OnApply(apply = false)` → `BattleGround::HandlePlayerDroppedFlag`.
    if holder.is_player()
        && matches!(
            spell_id,
            crate::bg_wsg::SPELL_WARSONG_FLAG | crate::bg_wsg::SPELL_SILVERWING_FLAG
        )
    {
        world.with_battleground(|bg, world| {
            let super::BgState { shared, mode } = bg;
            if let super::BgMode::Wsg(wsg) = mode {
                wsg.player_dropped_flag(shared, world, holder);
            }
        });
    }
    // Silithus's silithyst carrier losing the aura for any reason (a cancel, an immunity purge,
    // death, a dispel) drops it as a recoverable mound, unless standing on the delivery trigger.
    // Only outside a battleground and in a zone with an outdoor-PvP script — Silithus, the one
    // place the aura is handed out. upstream: `FlagAuraBg::OnApply(apply = false)` (bound to 29519
    // as to the WSG flags) → `if (BattleGround* bg = ..) .. else if (OutdoorPvP* outdoorPvP =
    // sOutdoorPvPMgr.GetScript(player->GetCachedZoneId())) outdoorPvP->HandleDropFlag(..)`.
    if spell_id == outdoor_pvp::SPELL_SILITHYST
        && !world.map_is_battleground()
        && matches!(
            world.sim.map.get(holder),
            Some(Entity::Player(p))
                if world.sim.dbc.area_zone(p.position.zone) == outdoor_pvp::ZONE_ID_SILITHUS
        )
    {
        continent::silithus_drop_flag(world, holder, spell_id);
    }
    // The boost package leaves with its carrier (Bestial Wrath's pet immunities), on every
    // removal path. upstream: `SpellAuraHolder::HandleSpellSpecificBoosts(false)`.
    spell_specific_boosts(world, holder, spell_id, false);
    // ... and strip it when they leave, on every removal path.
    zandalarian_trinket_dummy(world, caster, holder, spell_id, false);
    // A bind/far-sight aura usually sits on a creature viewpoint, not the player who cast it. The
    // viewpoint is the holder; detach every camera bound to it. The side-effect dispatch below
    // reaches the same `detach_viewpoint` for every holder now, so this is a guarded, idempotent
    // duplicate kept where its ordering with the location/script teardown above is explicit.
    // upstream: `Aura::HandleBindSight`/`HandleFarSight` `ResetView` on remove.
    if let Some(spell) = world.sim.spell_store.get(spell_id)
        && (spell.apply_aura.contains(&auras::AURA_BIND_SIGHT)
            || spell.apply_aura.contains(&auras::AURA_FAR_SIGHT))
    {
        world.detach_viewpoint(holder);
    }
    // Beast Lore's special-info flag clears on the creature holder. The aura is already gone from
    // the store, so `handle_empathy`'s "only if last" query sees the remaining empathy auras (a
    // second inspecting hunter keeps the bit lit). The dispatch below reaches the same call for a
    // creature now; `handle_empathy` short-circuits when the flag word does not move, so the
    // duplicate is free.
    // upstream: classic/src/game/Spells/SpellAuras.cpp [Aura::HandleAuraEmpathy]
    let is_empathy = world
        .sim
        .spell_store
        .get(spell_id)
        .is_some_and(|spell| spell.apply_aura.contains(&auras::AURA_EMPATHY));
    if is_empathy {
        world.handle_empathy(holder, false);
    }
    // Hunter's Mark / Mind Vision falling off: the private `UNIT_DYNFLAG_TRACK_UNIT` blip must go
    // dark on the caster's client, and the target may hide from them again. `aura_side_effects` is
    // not given the caster, and its stalked arm is therefore apply-only, so the removal is driven
    // from here — for every holder, player or creature. The aura is already out of the book, so the
    // recomputed word is the un-marked one (a SECOND mark from the same caster keeps it lit,
    // exactly like `HasAuraTypeWithCaster`).
    // upstream: classic/src/game/Spells/SpellAuras.cpp [Aura::HandleAuraModStalked]
    let is_stalk = world
        .sim
        .spell_store
        .get(spell_id)
        .is_some_and(|spell| spell.apply_aura.contains(&AURA_MOD_STALKED));
    if is_stalk {
        world.send_observed_dynamic_flags(caster, holder);
        world.refresh(caster);
    }
    // An area-group aura (Aspect of the Pack, Trueshot Aura, Blood Pact, the paladin party auras)
    // whose SOURCE leaves its own caster — an aspect swap displacing it, a manual cancel, the
    // caster's death — takes the copies that caster pushed out with it, at once rather than on the
    // next aura beat. Only THIS caster's copies go: another paladin's Devotion Aura on the same
    // member stays. Gated on `holder == caster` so the copy removals below (whose holder != caster)
    // don't recurse.
    // upstream: `AreaAura::Update` (the `else // aura at non-caster` branch,
    // `RemoveSingleAuraFromSpellAuraHolder` on `!caster->HasAura`).
    if holder == caster
        && world
            .sim
            .spell_store
            .get(spell_id)
            .is_some_and(spells::has_area_group_aura)
    {
        let party: Vec<(ObjectGuid, u32)> = world
            .sim
            .aura
            .party_area_copies
            .iter()
            .filter(|&(&(_, copy_caster, _), &original)| {
                copy_caster == caster && original == spell_id
            })
            .map(|(&(member, _, applied), _)| (member, applied))
            .collect();
        let pets: Vec<(ObjectGuid, u32)> = world
            .sim
            .aura
            .pet_area_copies
            .iter()
            .filter(|&(&(_, copy_caster, _), &original)| {
                copy_caster == caster && original == spell_id
            })
            .map(|(&(member, _, applied), _)| (member, applied))
            .collect();
        world
            .sim
            .aura
            .party_area_sources
            .remove(&(caster, spell_id));
        for (member, applied) in party {
            world
                .sim
                .aura
                .party_area_copies
                .remove(&(member, caster, applied));
            remove_caster_aura(world, member, applied, caster);
        }
        for (member, applied) in pets {
            world
                .sim
                .aura
                .pet_area_copies
                .remove(&(member, caster, applied));
            remove_caster_aura(world, member, applied, caster);
        }
    }
    // A crowd control that suppressed the holder's hostile references un-suppresses when it fades,
    // and the holder is USUALLY A CREATURE — the sapped mob, the feared add. Upstream's
    // `HandleSuppressed(false)` is a plain `Unit` call, and so is the dispatch below now; this stays
    // as the explicit, idempotent statement of the rule beside its two neighbours above.
    //
    // The three suppressing kinds are the ones whose handlers call `HandleSuppressed`: confuse,
    // fear, and a stun that BREAKS ON DAMAGE (`AURA_INTERRUPT_FLAG_DAMAGE`). The aura is already out
    // of the book, so the `IsSuppressedTarget` re-check below sees only what still holds — an
    // overlapping CC, a school immunity, a damage immunity — and keeps the suppression for those.
    // Every holder reaches the same decision again through `aura_side_effects`; both are
    // idempotent.
    //
    // upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModConfuse` / `HandleModFear` /
    // `Aura::HandleModStun` (:2506) -> classic/src/game/Combat/HostileRefManager.cpp
    // `HostileRefManager::HandleSuppressed(false)` (:231)
    // Only the slots the holder was built from have an `Aura` to remove: a slot the cast stripped
    // (immunity, a mana leech at a unit without mana) runs no remove handler either.
    // upstream: `SpellAuraHolder::_RemoveSpellAuraHolder` walks `m_auras[i]`, null for a slot
    // `HandleEffects` never applied
    let Some(spell) = world.sim.spell_store.get(spell_id).map(|spell| {
        spells::aura_slots_within(spell, effect_mask).unwrap_or_else(|| spell.clone())
    }) else {
        return;
    };
    if spell.apply_aura.iter().any(|&kind| {
        matches!(kind, auras::AURA_MOD_CONFUSE | auras::AURA_MOD_FEAR)
            || (kind == auras::AURA_MOD_STUN
                && spell.aura_interrupt_flags & AURA_INTERRUPT_FLAG_DAMAGE != 0)
    }) && !world.unit_suppresses_threat(holder)
    {
        world.sim.threat_state.suppressed.remove(&holder);
    }
    cleanup_triggered_spells(world, holder, &spell);
    // The fade side effects run for ANY holder. `SpellAuraHolder::_RemoveSpellAuraHolder` and every
    // `Aura::Handle*(apply = false)` it drives are plain `Unit` calls with no player test, and the
    // port's own APPLY side is already ungated (`apply_spell_auras` calls this with `true` for a
    // creature target). Gating only the removal left creatures half-applied forever: a stunned or
    // feared mob kept `UNIT_FLAG_STUNNED`/`UNIT_FLAG_PREVENT_ANIM` in its published flag word, a
    // Divine-Intervention-style `UNIT_FLAG_UNTARGETABLE` never cleared, a morph never reverted, an
    // Enlarge never shrank, and a damage-immunity holder stayed off every attacker's threat list.
    // Four separate fixes had to hoist their own removal ABOVE this gate to work around it — those
    // hoists stay (each is guarded and idempotent) but are no longer load-bearing.
    // upstream: classic/src/game/Spells/SpellAuras.cpp
    // `SpellAuraHolder::_RemoveSpellAuraHolder` (:5300-5387)
    world.aura_side_effects(holder, &spell, false);
    if spell.attributes & spells::SPELL_ATTR_COOLDOWN_ON_EVENT != 0 {
        start_event_cooldown(world, holder, spell_id, &spell);
    }
    // A channel a Jewellery statue feeds ends with the statue: it is unsummoned the moment the
    // channeled holder goes. upstream: `Unit::RemoveSpellAuraHolder` — `if (caster &&
    // IsChanneledSpell(aurSpellInfo))` and the caster is a `TOTEM_STATUE` → `statue->UnSummon()`.
    if spells::is_channeled(&spell) && world.sim.summons.statues.contains(&caster) {
        world.remove_temp_summon(caster, tokio::time::Instant::now());
    }
}

/// Strips the holder's auras of every spell this holder's aura effects trigger, when that trigger
/// spell lasts forever: Talisman of Ascendance (28200) stacks its permanent Ascendance (28204) and
/// Badge of the Swarmguard (26480) its permanent Insight of the Qiraji (26481), and the stacks end
/// with the 20-30 s parent. A periodic-trigger effect whose amplitude equals the parent's duration
/// is spared (upstream's 43680 rule). Every removal reaches this except a same-spell re-application,
/// which the port refreshes in place rather than removing (`AURA_REMOVE_BY_STACK` upstream).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::CleanupTriggeredSpells`
/// (:5395-5421), called from `SpellAuraHolder::_RemoveSpellAuraHolder` (:5310-5311)
fn cleanup_triggered_spells(
    world: &mut MapState,
    holder: ObjectGuid,
    spell: &spells::SpellTemplate,
) {
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const PERIODIC_TRIGGER_SPELL: u32 = 23;
    let parent_duration = world.sim.dbc.spell_duration_ms(spell.duration_index);
    let parent_infinite = world
        .sim
        .dbc
        .spell_duration_is_infinite(spell.duration_index);
    for ((&kind, &trigger), &amplitude) in spell
        .apply_aura
        .iter()
        .zip(&spell.effect_trigger_spell)
        .zip(&spell.amplitude)
    {
        if kind == 0 || trigger == 0 {
            continue;
        }
        let Some(trigger_spell) = world.sim.spell_store.get(trigger) else {
            continue;
        };
        if !world
            .sim
            .dbc
            .spell_duration_is_infinite(trigger_spell.duration_index)
        {
            continue;
        }
        // "needed for spell 43680, maybe others": `GetSpellDuration(m_spellProto) ==
        // EffectAmplitude[i]` on a periodic trigger — an infinite parent reads `-1`, never equal.
        if kind == PERIODIC_TRIGGER_SPELL && !parent_infinite && parent_duration == amplitude {
            continue;
        }
        remove_all_auras_of_spell(world, holder, trigger);
    }
}

/// A `SPELL_ATTR_COOLDOWN_ON_EVENT` spell (Stealth, Vanish, Prowl, Shadowmeld) starts its real
/// cooldown when its aura FADES, not when it is cast, and tells the client so.
///
/// The deferred cooldown stays PLAYER-holder only. Upstream starts it on the aura's CASTER
/// (`caster->AddCooldown(*GetSpellProto())`), which the caller is not given; keying it on the holder
/// is exact for the self-buff shape every 1.12 carrier has, and widening it to creature holders
/// would start the cooldown on the wrong unit whenever a player lands such an aura on a mob. Left as
/// the narrower, correct-where-it-fires approximation rather than made wrong for more units.
///
/// The same `AddCooldown` also starts it when a gameobject the spell conjured leaves its owner
/// (`Unit::RemoveGameObject`).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::_RemoveSpellAuraHolder`
/// (:5381-5386, `caster->AddCooldown`); classic/src/game/Entities/Unit.cpp
/// `Unit::RemoveGameObject` (:5778-5784)
pub(crate) fn start_event_cooldown(
    world: &mut MapState,
    holder: ObjectGuid,
    spell_id: u32,
    spell: &spells::SpellTemplate,
) {
    if !holder.is_player() {
        return;
    }
    let now = Instant::now();
    if spell.recovery_time > 0 {
        world.sim.cooldown_state.spell.insert(
            (holder, spell_id),
            now + Duration::from_millis(u64::from(spell.recovery_time)),
        );
    } else {
        // The far-future recast block from the cast falls away with the aura.
        world.sim.cooldown_state.spell.remove(&(holder, spell_id));
    }
    if spell.category != 0 && spell.category_recovery_ms > 0 {
        let ready = now + Duration::from_millis(u64::from(spell.category_recovery_ms));
        world.start_category_cooldown(holder, spell.category, spell_id, ready, now);
    }
    let (opcode, body) = wire::server::cooldowns::cooldown_event(spell_id, holder.raw());
    world.send_raw(holder, opcode, body);
}

/// What `CMSG_CANCEL_AURA` does with an aura that passed the attribute and positivity gates.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelAuraOpcode`
/// (its tail, from the `IsChanneledSpell` branch to `RemoveAurasDueToSpellByCancel`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CancelAuraAction {
    /// Drop the request: a channeled spell whose channel is not the one running, or an area aura
    /// somebody else cast.
    Refuse,
    /// Stop the channel instead of peeling the aura off — the channel's own teardown lifts it.
    InterruptChannel,
    /// The ordinary case: remove the aura.
    Remove,
}

/// Decides that tail, from the spell being cancelled, the aura's caster, the cancelling player and
/// the spell they are currently channeling (if any).
///
/// A channeled spell NEVER reaches the removal: upstream's `return` sits outside the inner "is this
/// the current channel" test, so cancelling a channeled spell's aura either interrupts the live
/// channel or does nothing at all. An area aura (`APPLY_AREA_AURA_PARTY` 35 / `_PET` 119) cast by
/// somebody else — a paladin's blessing aura, another warlock's imp Blood Pact — cannot be
/// right-clicked off; your own still can.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelAuraOpcode`,
/// over `SpellMgr.h` `IsChanneledSpell` / `HasAreaAuraEffect`
fn cancel_aura_action(
    spell: &spells::SpellTemplate,
    aura_caster: ObjectGuid,
    player: ObjectGuid,
    channeling: Option<u32>,
) -> CancelAuraAction {
    if spells::is_channeled(spell) {
        return if channeling == Some(spell.id) {
            CancelAuraAction::InterruptChannel
        } else {
            CancelAuraAction::Refuse
        };
    }
    if aura_caster != player && spells::has_area_group_aura(spell) {
        return CancelAuraAction::Refuse;
    }
    CancelAuraAction::Remove
}

/// Cancels one of the player's own auras: right-clicking a buff, or re-pressing a toggle
/// like Stealth (the client sends `CMSG_CANCEL_AURA`, not a second cast).
///
/// upstream: `WorldSession::HandleCancelAuraOpcode` — the hidden-icon (`SPELL_ATTR_EX_NO_AURA_ICON`) gate is skipped since an iconless aura offers
/// nothing to click. The channeled-spell and area-aura tails live in [`cancel_aura_action`].
pub(crate) fn cancel_aura(world: &mut MapState, player_guid: ObjectGuid, spell: u32) {
    /// `SPELL_ATTR_PASSIVE` / `SPELL_ATTR_NO_AURA_CANCEL`. upstream: SharedDefines.h.
    const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
    const SPELL_ATTR_NO_AURA_CANCEL: u32 = 0x8000_0000;
    let Some(template) = world.sim.spell_store.get(spell) else {
        return;
    };
    if template.attributes & (SPELL_ATTR_PASSIVE | SPELL_ATTR_NO_AURA_CANCEL) != 0 {
        return;
    }
    // "cant remove any auras while possessed": a player under a charm or a possess (Dominate Mind,
    // a raid boss's mind control) keeps every aura he wears. upstream: `HandleCancelAuraOpcode`
    // (:435-437 — `HasFlag(UNIT_FLAG_POSSESSED) || HasCharmer()`)
    if world
        .sim
        .controlled
        .get(player_guid)
        .is_some_and(|controlled| matches!(controlled.aspect, crate::pets::Aspect::Charmed(_)))
    {
        return;
    }
    let Some(cancelled) = world
        .sim
        .aura
        .book
        .of(player_guid)
        .iter()
        .find(|aura| aura.spell == spell)
    else {
        return;
    };
    // Only buffs are click-cancelable; shaking off a debuff would be a cheat. The one exception is
    // a player driving a possessed unit ("ignore for remote control state … except own aura
    // spells"): he may drop the aura of a spell that applies `SPELL_AURA_MOD_POSSESS` (2) or
    // `SPELL_AURA_MOD_POSSESS_PET` (128), ending his own possession. upstream:
    // `HandleCancelAuraOpcode` (:439-462)
    if !cancelled.is_positive() {
        /// `SPELL_AURA_MOD_POSSESS` / `SPELL_AURA_MOD_POSSESS_PET`. upstream: SpellAuraDefines.h.
        const MOD_POSSESS: u32 = 2;
        const MOD_POSSESS_PET: u32 = 128;
        let self_mover = world.client_mover(player_guid) == player_guid;
        let possess_spell = template
            .apply_aura
            .iter()
            .any(|&kind| kind == MOD_POSSESS || kind == MOD_POSSESS_PET);
        if self_mover || !possess_spell {
            return;
        }
    }
    let channeling = world.channel_slot_spell(player_guid);
    let action = cancel_aura_action(template, cancelled.caster, player_guid, channeling);
    match action {
        CancelAuraAction::Refuse => return,
        // The channel's own teardown lifts its auras and stops its ticks/visual. It is a CANCEL:
        // upstream reaches it through `InterruptSpell(CURRENT_CHANNELED_SPELL)` → `Spell::cancel`,
        // which also broadcasts `SendInterrupted(SPELL_FAILED_INTERRUPTED)` so observers stop
        // rendering the channel bar. upstream: `WorldSession::HandleCancelAuraOpcode`'s
        // "channeled spell case" (SpellHandler.cpp:474-479).
        CancelAuraAction::InterruptChannel => {
            world.cancel_spell_channel(player_guid);
            return;
        }
        CancelAuraAction::Remove => {}
    }
    // Every holder of the spell goes, each as a CANCEL. upstream: classic/src/game/Entities/
    // Unit.cpp `Unit::RemoveAurasDueToSpellByCancel` (:5098-5107)
    while world
        .sim
        .aura
        .book
        .of(player_guid)
        .iter()
        .any(|aura| aura.spell == spell)
    {
        remove_aura_with_mode(world, player_guid, spell, scripts::AuraRemoveMode::Cancel);
    }
}

/// Drops a player's persisted aura row once the aura is gone — the row belonging to `caster`'s
/// holder only. A cross-caster-stackable spell persists one row PER CASTER, so removing one
/// warlock's Corruption must not delete the other warlock's still-ticking copy.
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveAuras` (one `character_aura` row
/// per `SpellAuraHolder`, keyed by caster).
pub(crate) fn forget_saved_aura(
    world: &MapState,
    holder: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
) {
    if !holder.is_player() {
        return;
    }
    let (pool, counter, caster_raw) = (world.sim.pool.clone(), holder.counter(), caster.raw());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::delete_aura(&pool, counter, spell, caster_raw).await {
            tracing::error!(counter, spell, ?err, "could not delete saved aura");
        }
    });
}

/// The front half of an aura effect's value, shared by every path that builds a holder from a
/// spell — the cast landing and the login re-cast of the passive spellbook alike:
///
/// 1. a bound `AuraScript` may adjust the rolled value (the wards adding their Molten Shields /
///    Frost Warding absorb bonus) — `OnAuraValueCalculate`, run on the base-rolled amount before
///    the spellmod fold, like the C++ `Aura` constructor. The item the holder was cast FROM rides
///    along (`AuraCalcData::castItem`) — the Windfury Totem aura folds that weapon's enchantment
///    modifier into its value;
/// 2. `SPELLMOD_ALL_EFFECTS` scales every effect value (`CalculateSpellEffectValue`);
/// 3. the per-aura-kind value spellmods: SPEED on a speed aura (Permafrost, Improved Curse of
///    Exhaustion, Amplify Curse, the Ghost Wolf boots), HASTE on a haste/slow aura, and
///    `ATTACK_POWER` on an attack-power aura (Elemental Weapons, Improved Seal of the Crusader,
///    Libram of Fervor). Folded on the SIGNED amount — a slow is negative — and booked as a
///    `finalUse` so a charged modifier (Amplify Curse) is spent by the curse it shaped. Upstream
///    moved these calls out of the aura handlers into `CalculateAuraEffectValue`, which only the
///    cast-time stacking check reaches, so none of them applies to a landed aura there any more;
///    see `docs/porting/UPSTREAM_BUGS.md` U52. The port applies them where the handlers did, to
///    the aura's own amount.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (`OnAuraValueCalculate`) +
/// classic/src/game/Entities/Unit.cpp `Unit::CalculateSpellEffectValue` (`SPELLMOD_ALL_EFFECTS`) +
/// classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6066-6094), before
/// 1ffc3a574 `Aura::HandleAuraModIncreaseSpeed` / `…DecreaseSpeed` / `HandleAuraModAttackPower` /
/// `HandleModMeleeSpeedPct` …
pub(crate) fn fold_aura_effect_value(
    world: &mut MapState,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    index: usize,
    cast_item: Option<ObjectGuid>,
    kind: u32,
    value: &mut u32,
) {
    fold_aura_effect_value_from(
        world,
        caster,
        Some(caster),
        spell,
        index,
        cast_item,
        kind,
        value,
        true,
    );
}

/// The unit an aura of `spell` landing now is CALCULATED by — `Spell::GetAffectiveCaster`, which
/// `Spell::EffectApplyAura` hands `CreateAura`. For a cast made from a game object (the object's
/// trap spell through a stand-in, or a unit's cast naming the object as its original caster: a
/// gameobject-sourced dbscript cast) that is the object's owner, and `None` for an ownerless
/// object — "GO auras have caster == nullptr" — so the aura takes no caster's scripted value, value
/// spellmods or `SPELLMOD_ACTIVATION_TIME`. A cast relayed on behalf of a unit original caster
/// (`cast_triggered_for`: Kel'Thuzad's relays, the battleground relays) is calculated by that
/// unit while it is on the map, and by nobody once it has left. Any other cast is calculated by
/// its caster.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectApplyAura` (:1741-1746) over
/// classic/src/game/Spells/Spell.h `Spell::GetAffectiveCaster` (:616) and
/// classic/src/game/Spells/Spell.cpp `Spell::UpdateOriginalCasterPointer` (:6885-6898)
fn aura_value_caster(world: &MapState, caster: ObjectGuid, spell: u32) -> Option<ObjectGuid> {
    match world.sim.cast.casting_object {
        Some(scope) if scope.caster == caster && scope.spell == spell => {
            world.gameobject_owner(scope.object)
        }
        _ => match world.sim.cast.original_caster.get(&(caster, spell)) {
            // `ObjectAccessor::GetUnit(…, m_originalCasterGUID)`, `nullptr` once it has left.
            Some(&original) if original != caster => {
                world.sim.map.get(original).is_some().then_some(original)
            }
            _ => Some(caster),
        },
    }
}

/// [`fold_aura_effect_value`], with step 2 (`SPELLMOD_ALL_EFFECTS`) only when `all_effects` — a
/// value handed over from the cast's `damage` already took it in `Spell::CalculateDamage`.
#[expect(
    clippy::too_many_arguments,
    reason = "fold_aura_effect_value's inputs plus the aura's affective caster and whether the \
              value still owes ALL_EFFECTS"
)]
fn fold_aura_effect_value_from(
    world: &mut MapState,
    caster: ObjectGuid,
    value_caster: Option<ObjectGuid>,
    spell: &spells::SpellTemplate,
    index: usize,
    cast_item: Option<ObjectGuid>,
    kind: u32,
    value: &mut u32,
    all_effects: bool,
) {
    // `Aura::Aura`: `if (caster) damage = OnAuraValueCalculate(caster, …)`.
    if let Some(value_caster) = value_caster {
        world.apply_scripted_aura_amount(value_caster, spell.id, index, cast_item, value);
    }
    // `Spell::CalculateDamage` → `CalculateSpellEffectValue` runs on the unit caster itself.
    if all_effects {
        *value = world.modded_value(caster, spell, spells::SPELLMOD_ALL_EFFECTS, *value);
        // A creature's `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL` periodic damage / leech / absorb /
        // mana burn takes its level over the spell's, in the same `CalculateSpellEffectValue`.
        // upstream: classic/src/game/Entities/Object.cpp (:2975-3021)
        *value = world
            .creature_scaled_value(caster, spell, index, value.cast_signed())
            .cast_unsigned();
    }
    let Some(caster) = value_caster else {
        return;
    };
    if let Some(op) = aura_value_spellmod(kind) {
        let signed = i64::from(value.cast_signed());
        let modded = world.apply_spell_mods(caster, spell, op, signed);
        world.consume_spell_mods(caster, spell, op, signed);
        *value = i32::try_from(modded)
            .unwrap_or(value.cast_signed())
            .cast_unsigned();
    }
}

/// The spellmod op that scales an aura's own amount by its kind: `SPELLMOD_SPEED` for the speed
/// auras, `SPELLMOD_HASTE` for the attack-speed / haste / casting-speed auras, and
/// `SPELLMOD_ATTACK_POWER` for the attack-power auras. Any other kind has none.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue` (:6066-6094)
pub(super) const fn aura_value_spellmod(kind: u32) -> Option<u32> {
    /// `SPELL_AURA_MOD_ATTACKSPEED`, `MOD_INCREASE_SPEED`, `MOD_DECREASE_SPEED`,
    /// `MOD_CASTING_SPEED_NOT_STACK`, `MOD_ATTACK_POWER`, `MOD_RANGED_ATTACK_POWER`,
    /// `MOD_MELEE_HASTE`, `MOD_RANGED_HASTE`, `MOD_RANGED_AMMO_HASTE`, `MOD_ATTACK_POWER_PCT`,
    /// `MOD_RANGED_ATTACK_POWER_PCT`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_ATTACKSPEED: u32 = 9;
    const MOD_INCREASE_SPEED: u32 = 31;
    const MOD_DECREASE_SPEED: u32 = 33;
    const MOD_CASTING_SPEED_NOT_STACK: u32 = 65;
    const MOD_ATTACK_POWER: u32 = 99;
    const MOD_RANGED_ATTACK_POWER: u32 = 124;
    const MOD_MELEE_HASTE: u32 = 138;
    const MOD_RANGED_HASTE: u32 = 140;
    const MOD_RANGED_AMMO_HASTE: u32 = 141;
    const MOD_ATTACK_POWER_PCT: u32 = 166;
    const MOD_RANGED_ATTACK_POWER_PCT: u32 = 167;
    match kind {
        MOD_INCREASE_SPEED | MOD_DECREASE_SPEED => Some(spells::SPELLMOD_SPEED),
        MOD_CASTING_SPEED_NOT_STACK
        | MOD_ATTACKSPEED
        | MOD_MELEE_HASTE
        | MOD_RANGED_HASTE
        | MOD_RANGED_AMMO_HASTE => Some(spells::SPELLMOD_HASTE),
        MOD_ATTACK_POWER
        | MOD_ATTACK_POWER_PCT
        | MOD_RANGED_ATTACK_POWER
        | MOD_RANGED_ATTACK_POWER_PCT => Some(spells::SPELLMOD_ATTACK_POWER),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::apply_spell_auras;
    use super::{
        AURA_MOD_WATER_BREATHING, AURA_WATER_BREATHING, CancelAuraAction, NoStackOutcome,
        NoStackRemoval, cancel_aura_action, no_stack_removals, trigger_caster, trigger_target,
        water_breathing_multiplier,
    };
    use crate::auras::{self, ActiveAura};
    use crate::scripts;
    use crate::spells;
    use crate::world::ScriptCtx;
    use crate::world::harness::TestMap;

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    /// A paladin's party aura is saved on the paladin and never on the groupmates it reaches — the
    /// paladin's own `AreaAura` re-applies it, so a restored copy would be a permanent foreign aura
    /// nothing polices. A persistent area aura (a dynamic object's) is never saved, and a plain aura
    /// from another caster still is.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::IsSaveToDbAura` (:666)
    #[test]
    fn only_the_casters_own_area_aura_is_saved() {
        let (paladin, member) = (player(1), player(2));
        let mut devotion = spells::SpellTemplate::test_zeroed();
        devotion.id = 10_290;
        devotion.effect = [spells::EFFECT_APPLY_AREA_AURA_PARTY, 0, 0];
        devotion.apply_aura = [22, 0, 0];
        assert!(
            super::is_save_to_db_aura(&devotion, paladin, paladin),
            "the caster's own copy"
        );
        assert!(
            !super::is_save_to_db_aura(&devotion, paladin, member),
            "a groupmate's copy"
        );

        let mut blizzard_tick = spells::SpellTemplate::test_zeroed();
        blizzard_tick.effect = [27, 0, 0];
        blizzard_tick.apply_aura = [3, 0, 0];
        assert!(!super::is_save_to_db_aura(&blizzard_tick, paladin, paladin));

        let mut fortitude = spells::SpellTemplate::test_zeroed();
        fortitude.effect = [6, 0, 0];
        fortitude.apply_aura = [29, 0, 0];
        assert!(super::is_save_to_db_aura(&fortitude, paladin, member));
    }

    fn creature(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Unit, counter)
    }

    /// An aura carrying one modifier of `kind` with `amount`.
    fn aura(spell: u32, kind: u32, amount: i32) -> ActiveAura {
        ActiveAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell,
            caster: ObjectGuid::from_high_counter(HighGuid::Player, 1),
            cast_item: None,
            caster_level: 60,
            slot: 0,
            expires_at: None,
            periodic: Vec::new(),
            tick_clocks: Vec::new(),
            applied_at: std::time::Instant::now(),
            next_heartbeat_at: std::time::Instant::now(),
            modifiers: vec![(kind, 0, amount)],
            damage_done_unrestricted: false,
            interrupt_flags: 0,
            charges: 0,
            stacks: 1,
            triggered_by: None,
            diminish_group: crate::spells::DiminishingGroup::None,
            max_duration: None,
            magnet_used: false,
        }
    }

    /// Aura ids are read by number, so a constant declared with the wrong value silently reads a
    /// different aura while a name search reports the feature handled.
    ///
    /// upstream: classic/src/game/Spells/SpellAuraDefines.h
    #[test]
    fn the_water_breathing_aura_ids_match_the_upstream_enum() {
        // Arrange / Act / Assert — SpellAuraDefines.h:217 and :290.
        assert_eq!(AURA_WATER_BREATHING, 82, "SPELL_AURA_WATER_BREATHING");
        assert_eq!(
            AURA_MOD_WATER_BREATHING, 155,
            "SPELL_AURA_MOD_WATER_BREATHING"
        );
    }

    /// No breathing aura leaves the interval at its unmodified length.
    #[test]
    fn a_player_with_no_breathing_aura_breathes_for_the_configured_time() {
        // Arrange / Act
        let multiplier = water_breathing_multiplier(&[aura(1, 12, 0)]);

        // Assert
        assert!((multiplier - 1.0).abs() < f32::EPSILON, "{multiplier}");
    }

    /// Underwater Breathing (5227, the night elf racial) carries `+300`, and
    /// `GetTotalAuraMultiplier` folds that as `(100 + 300) / 100`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalAuraMultiplier`
    #[test]
    fn the_night_elf_racial_quadruples_the_breath_interval() {
        // Arrange / Act
        let multiplier = water_breathing_multiplier(&[aura(5227, AURA_MOD_WATER_BREATHING, 300)]);

        // Assert
        assert!((multiplier - 4.0).abs() < f32::EPSILON, "{multiplier}");
    }

    /// Two aura-155 holds multiply, exactly as `GetTotalAuraMultiplier` does.
    #[test]
    fn stacked_breathing_multipliers_multiply() {
        // Arrange / Act
        let multiplier = water_breathing_multiplier(&[
            aura(5227, AURA_MOD_WATER_BREATHING, 300),
            aura(20624, AURA_MOD_WATER_BREATHING, 200),
        ]);

        // Assert: 4.0 x 3.0.
        assert!((multiplier - 12.0).abs() < f32::EPSILON, "{multiplier}");
    }

    /// Water Breathing (82) is unlimited breath: a zero interval, which wins over any aura-155
    /// multiplier the holder also carries.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleWaterBreathing`
    #[test]
    fn an_unlimited_breathing_aura_zeroes_the_interval() {
        // Arrange / Act
        let alone = water_breathing_multiplier(&[aura(5697, AURA_WATER_BREATHING, -1)]);
        let with_racial = water_breathing_multiplier(&[
            aura(5227, AURA_MOD_WATER_BREATHING, 300),
            aura(5697, AURA_WATER_BREATHING, -1),
        ]);

        // Assert
        assert!(alone.abs() < f32::EPSILON, "{alone}");
        assert!(with_racial.abs() < f32::EPSILON, "{with_racial}");
    }

    /// Implicit targets are read by number, so a constant declared with the wrong value silently
    /// sends the trigger at the wrong unit while a name search reports the feature handled.
    ///
    /// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
    #[test]
    fn the_trigger_target_enumerators_match_the_upstream_enum() {
        // Arrange / Act / Assert — SpellTargetDefines.h:30, :49, :25, :45.
        assert_eq!(spells::TARGET_UNIT_ENEMY, 6, "TARGET_UNIT_ENEMY");
        assert_eq!(spells::TARGET_UNIT, 25, "TARGET_UNIT");
        assert_eq!(spells::TARGET_UNIT_CASTER, 1, "TARGET_UNIT_CASTER");
        // `TARGET_UNIT_FRIEND` (21, SpellTargetDefines.h:45) needs no constant of its own: it shares
        // the holder-casts-at-the-holder answer with every mode outside the enemy/any-unit arm, so
        // only 6 and 25 are load-bearing here.
    }

    /// Arcane Missiles (5143-5145, 8416-8417, 10211-10212, 25345) puts its periodic-trigger aura on
    /// the CASTER (effect 0 target A = `TARGET_UNIT_CASTER`), and every tick re-casts the missile
    /// (7268 for rank 1), whose own effect 0 target A is `TARGET_UNIT_ENEMY`. Upstream re-picks that
    /// tick's target as the caster's current target; firing it at the aura holder would land the
    /// mage's own missiles on the mage.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PickTargetsForSpellTrigger`
    #[test]
    fn an_enemy_targeted_trigger_fires_at_the_casters_target() {
        // Arrange
        let (holder, enemy) = (player(1), creature(2));

        // Act
        let picked = trigger_target(spells::TARGET_UNIT_ENEMY, Some(enemy), holder);

        // Assert
        assert_eq!(picked, Some(enemy));
    }

    /// `TARGET_UNIT` (25) — the "any unit" mode Mortal Strike's creature aura (9347 → 24573) and the
    /// knockback triggers use — takes the same arm.
    #[test]
    fn an_any_unit_trigger_also_fires_at_the_casters_target() {
        // Arrange
        let (holder, enemy) = (creature(3), player(4));

        // Act
        let picked = trigger_target(spells::TARGET_UNIT, Some(enemy), holder);

        // Assert
        assert_eq!(picked, Some(enemy));
    }

    /// A caster with nothing targeted leaves the trigger with no unit: upstream's `triggerTarget`
    /// stays null, `CastTriggeredSpell` skips `setUnitTarget`, and the enemy-targeted spell finds no
    /// unit to resolve. It must NOT fall back to the holder.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CastTriggeredSpell`
    /// (`if (data.target) targets.setUnitTarget(data.target);`)
    #[test]
    fn an_enemy_targeted_trigger_with_no_target_lands_nowhere() {
        // Arrange / Act
        let picked = trigger_target(spells::TARGET_UNIT_ENEMY, None, player(5));

        // Assert
        assert_eq!(picked, None);
    }

    /// `TARGET_UNIT_CASTER` / `TARGET_UNIT_FRIEND` triggers stay on the aura holder — the arm the
    /// port already had, kept byte-for-byte.
    #[test]
    fn a_caster_or_friend_targeted_trigger_stays_on_the_holder() {
        // Arrange
        const TARGET_UNIT_FRIEND: u32 = 21;
        let holder = player(6);

        // Act / Assert
        assert_eq!(
            trigger_target(spells::TARGET_UNIT_CASTER, Some(creature(7)), holder),
            Some(holder)
        );
        assert_eq!(
            trigger_target(TARGET_UNIT_FRIEND, Some(creature(7)), holder),
            Some(holder)
        );
    }

    /// Every other mode (the location and script-target arms, and a trigger with no implicit target
    /// at all) keeps the holder, which is what the port did for every mode before this fix.
    #[test]
    fn a_location_targeted_trigger_keeps_the_holder() {
        // Arrange — TARGET_LOCATION_CASTER_SRC (22), TARGET_UNIT_SCRIPT_NEAR_CASTER (38), NONE (0),
        // TARGET_LOCATION_CASTER_DEST (18): SpellTargetDefines.h:46, :62, :24, :42.
        let holder = creature(8);

        // Act / Assert
        for mode in [22, 38, 0, 18] {
            assert_eq!(trigger_target(mode, Some(player(9)), holder), Some(holder));
        }
    }

    /// The `TARGET_UNIT_FRIEND` / `TARGET_UNIT_CASTER` arm re-casts the trigger AS THE HOLDER
    /// (`triggerCaster = GetTarget()`), not as whoever applied the aura. Abolish Disease (552) and
    /// Abolish Poison (2893) are the archetype — the upstream comment on that arm names them: the
    /// priest casts the aura on a friend, and every dispel tick is the FRIEND's own cast.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PickTargetsForSpellTrigger`
    /// (`case TARGET_UNIT_FRIEND: case TARGET_UNIT_CASTER: triggerCaster = GetTarget();`)
    #[test]
    fn a_caster_or_friend_targeted_trigger_is_cast_by_the_holder() {
        // Arrange — SpellTargetDefines.h:45.
        const TARGET_UNIT_FRIEND: u32 = 21;
        let (holder, applier) = (player(10), creature(11));

        // Act / Assert
        assert_eq!(
            trigger_caster(spells::TARGET_UNIT_CASTER, Some(applier), holder),
            holder
        );
        assert_eq!(
            trigger_caster(TARGET_UNIT_FRIEND, Some(applier), holder),
            holder
        );
    }

    /// Every other mode keeps `Aura::TriggerSpell`'s initial `triggerCaster = triggerTarget`, i.e.
    /// the holder — `PickTargetsForSpellTrigger`'s default arm only nulls the TARGET, it never
    /// touches the caster.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell`
    /// (`Unit* triggerCaster = triggerTarget;`)
    #[test]
    fn a_location_targeted_trigger_is_also_cast_by_the_holder() {
        // Arrange — TARGET_LOCATION_CASTER_SRC (22), TARGET_UNIT_SCRIPT_NEAR_CASTER (38), NONE (0).
        let (holder, applier) = (creature(12), player(13));

        // Act / Assert
        for mode in [22, 38, 0, 18] {
            assert_eq!(trigger_caster(mode, Some(applier), holder), holder);
        }
    }

    /// Only the enemy/any-unit arm re-casts as the aura's own caster (`triggerCaster = GetCaster()`)
    /// — Arcane Missiles' missiles are the MAGE's cast, not the channel aura's.
    #[test]
    fn an_enemy_targeted_trigger_is_cast_by_the_auras_caster() {
        // Arrange
        let (holder, applier) = (player(14), creature(15));

        // Act / Assert
        assert_eq!(
            trigger_caster(spells::TARGET_UNIT_ENEMY, Some(applier), holder),
            applier
        );
        assert_eq!(
            trigger_caster(spells::TARGET_UNIT, Some(applier), holder),
            applier
        );
    }

    /// `if (!triggerCaster) triggerCaster = triggerTarget;` — a caster that has left the map leaves
    /// the holder standing in, on the one arm that consults the caster at all.
    #[test]
    fn a_departed_caster_leaves_the_holder_as_the_trigger_caster() {
        // Arrange
        let holder = creature(16);

        // Act / Assert
        assert_eq!(
            trigger_caster(spells::TARGET_UNIT_ENEMY, None, holder),
            holder
        );
    }

    /// A template carrying only the columns the cancel decision reads.
    fn cancelable(id: u32, effects: [i32; 3], attributes_ex: u32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = effects;
        spell.attributes_ex = attributes_ex;
        spell
    }

    /// Effect ids are read by number, so a constant declared with the wrong value would let a
    /// foreign party aura be right-clicked off while a name search reports the gate handled.
    ///
    /// upstream: classic/src/game/Spells/SpellEffectDefines.h `SpellEffects`
    /// (`SPELL_EFFECT_APPLY_AREA_AURA_PARTY = 35`, `_PET = 119`) via `SpellMgr.h`
    /// `IsAreaAuraEffect`
    #[test]
    fn the_area_aura_effect_ids_match_the_upstream_enum() {
        // Arrange / Act / Assert — SpellEffectDefines.h:61 and :145.
        let (me, other) = (player(1), player(2));
        for effect in [35, 119] {
            assert_eq!(
                cancel_aura_action(&cancelable(1, [effect, 0, 0], 0), other, me, None),
                CancelAuraAction::Refuse,
                "effect {effect}"
            );
        }
        // 27 is PERSISTENT_AREA_AURA — a dynobject aura, not one of the two `IsAreaAuraEffect` kinds.
        assert_eq!(
            cancel_aura_action(&cancelable(1, [27, 0, 0], 0), other, me, None),
            CancelAuraAction::Remove
        );
    }

    /// A party/pet area aura you did not cast (Blood Pact from another warlock's imp, a paladin
    /// blessing aura) cannot be right-clicked off.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleCancelAuraOpcode` ("not own area auras can't be cancelled")
    #[test]
    fn a_foreign_area_aura_cannot_be_cancelled() {
        // Arrange / Act / Assert
        assert_eq!(
            cancel_aura_action(&cancelable(1, [35, 0, 0], 0), player(2), player(1), None),
            CancelAuraAction::Refuse
        );
    }

    /// Your OWN area aura still cancels — the refusal is caster-scoped.
    #[test]
    fn your_own_area_aura_still_cancels() {
        // Arrange
        let me = player(1);

        // Act / Assert
        assert_eq!(
            cancel_aura_action(&cancelable(1, [35, 0, 0], 0), me, me, None),
            CancelAuraAction::Remove
        );
    }

    /// A plain buff from another caster (Power Word: Fortitude) is still cancelable — only the area
    /// kinds are protected.
    #[test]
    fn a_foreign_ordinary_buff_still_cancels() {
        // Arrange / Act / Assert
        assert_eq!(
            cancel_aura_action(&cancelable(1, [6, 0, 0], 0), player(2), player(1), None),
            CancelAuraAction::Remove
        );
    }

    /// Cancelling the aura of the spell the player is channeling interrupts the channel instead of
    /// peeling the aura off and leaving the channel running.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleCancelAuraOpcode` (the `CURRENT_CHANNELED_SPELL` branch)
    #[test]
    fn cancelling_a_live_channels_aura_interrupts_the_channel() {
        // Arrange — SPELL_ATTR_EX_CHANNELED_1 = 0x4.
        let me = player(1);

        // Act
        let action = cancel_aura_action(&cancelable(1, [6, 0, 0], 0x4), me, me, Some(1));

        // Assert
        assert_eq!(action, CancelAuraAction::InterruptChannel);
    }

    /// A channeled spell's aura when that channel is NOT running is refused outright: upstream's
    /// `return` sits outside the inner "is this the current channel" test, so a channeled spell
    /// never reaches `RemoveAurasDueToSpellByCancel`.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleCancelAuraOpcode` (`if (IsChanneledSpell(spellInfo)) { … return; }`)
    #[test]
    fn a_channeled_spells_aura_is_refused_when_nothing_is_channeling() {
        // Arrange
        let me = player(1);
        let spell = cancelable(1, [6, 0, 0], 0x40); // SPELL_ATTR_EX_CHANNELED_2

        // Act / Assert — nothing channeling, and channeling a DIFFERENT spell.
        assert_eq!(
            cancel_aura_action(&spell, me, me, None),
            CancelAuraAction::Refuse
        );
        assert_eq!(
            cancel_aura_action(&spell, me, me, Some(2)),
            CancelAuraAction::Refuse
        );
    }

    // ---------------------------------------------------------------------------------------
    // `Unit::RemoveNoStackAurasDueToAuraHolder` + the `SpellStacker` rule table.
    // ---------------------------------------------------------------------------------------

    /// `SPELL_EFFECT_APPLY_AURA`.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `TARGET_UNIT_FRIEND` — a helpful implicit target that is NOT caster-source-only.
    const TARGET_UNIT_FRIEND: u32 = 21;
    /// `TARGET_UNIT_ENEMY` — a harmful implicit target.
    const TARGET_UNIT_ENEMY: u32 = 6;
    /// `DISPEL_MAGIC`.
    const DISPEL_MAGIC: u32 = 1;
    /// `SPELL_ATTR_PASSIVE` (SpellDefines.h:36).
    const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
    /// `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` (SpellEffectDefines.h:61).
    const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;

    /// A one-effect aura spell aimed at a friendly unit (so it reads positive and is not
    /// caster-source-only).
    fn buff(id: u32, kind: u32, misc: i32, amount: i32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.apply_aura = [kind, 0, 0];
        spell.misc_value = [misc, 0, 0];
        spell.base_points = [amount, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
        spell
    }

    /// A one-effect aura spell aimed at an enemy (so it reads negative).
    fn debuff(id: u32, kind: u32, misc: i32, amount: i32) -> spells::SpellTemplate {
        let mut spell = buff(id, kind, misc, amount);
        spell.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        spell
    }

    /// An existing holder of `spell` from `caster` carrying one `(kind, amount)` modifier.
    fn holder(spell: u32, caster: ObjectGuid, kind: u32, amount: i32) -> ActiveAura {
        let mut aura = aura(spell, kind, amount);
        aura.caster = caster;
        aura
    }

    /// No rank chain in the fixture, so every spell sits at depth 0.
    fn flat_ranks(_: u32) -> u32 {
        0
    }

    /// A `spell_group` membership in group `id` under `rule`.
    fn group(id: u32, rule: spells::SpellGroupRule) -> spells::SpellGroupData {
        spells::SpellGroupData {
            mask: 1_u64 << (id - 1),
            rule,
        }
    }

    /// PIN — two ranks of one chain never coexist: the lower rank goes when the higher lands.
    /// Correct before this dispatch; must stay correct after.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    #[test]
    fn a_higher_rank_removes_the_lower_rank_already_up() {
        // Arrange: Renew R1/R2 shape — one priest chain, positive, same family flags.
        let mut rank1 = buff(139, 8, 0, 100);
        rank1.family_name = 6;
        rank1.family_flags = 0x40;
        let mut rank2 = buff(6074, 8, 0, 200);
        rank2.family_name = 6;
        rank2.family_flags = 0x40;
        let mut store = spells::SpellStore::from_templates([rank1.clone(), rank2.clone()]);
        store.augment_chains([(139, 6074)].into_iter());
        let priest = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &rank2,
            priest,
            None,
            None,
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[holder(139, priest, 8, 100)],
            true,
            &|id| u32::from(id == 6074),
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 139,
                caster: None
            }]
        );
    }

    /// PIN — a downrank is refused while the stronger rank holds.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`IsSimilarExistingAuraStronger` / `IsSpellHigherRankOfSpell` -> `return false`)
    #[test]
    fn a_downrank_is_refused_while_the_higher_rank_holds() {
        // Arrange
        let mut rank1 = buff(139, 8, 0, 100);
        rank1.family_name = 6;
        rank1.family_flags = 0x40;
        let mut rank2 = buff(6074, 8, 0, 200);
        rank2.family_name = 6;
        rank2.family_flags = 0x40;
        let mut store = spells::SpellStore::from_templates([rank1.clone(), rank2.clone()]);
        store.augment_chains([(139, 6074)].into_iter());
        let priest = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &rank1,
            priest,
            None,
            None,
            spells::DiminishingGroup::None,
            [100, 0, 0],
            &[holder(6074, priest, 8, 200)],
            true,
            &|id| u32::from(id == 6074),
        );

        // Assert
        assert!(outcome.blocked, "the stronger rank keeps its slot");
        assert!(outcome.removals.is_empty());
    }

    /// A refused holder displaces nothing. Upstream removes each conflicting holder as it walks and
    /// only later meets the stronger one that refuses the newcomer, so a refused downrank has
    /// already stripped an unrelated buff it shares a `UNIQUE` group with. Fixed here, see
    /// `UPSTREAM_BUGS.md` (A refused aura still strips the auras it would have replaced).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    #[test]
    fn a_refused_holder_removes_none_of_the_holders_it_would_displace() {
        // Arrange: Renew R1 is refused by the R2 already up, and also shares a UNIQUE group with
        // spell 50, which sorts — and so is walked — before the blocking R2.
        let mut rank1 = buff(139, 8, 0, 100);
        rank1.family_name = 6;
        rank1.family_flags = 0x40;
        let mut rank2 = buff(6074, 8, 0, 200);
        rank2.family_name = 6;
        rank2.family_flags = 0x40;
        let mate = buff(50, 22, 0, 40);
        let mut store =
            spells::SpellStore::from_templates([rank1.clone(), rank2.clone(), mate.clone()])
                .with_spell_groups([
                    (139, group(4, spells::SpellGroupRule::Unique)),
                    (50, group(4, spells::SpellGroupRule::Unique)),
                ]);
        store.augment_chains([(139, 6074)].into_iter());
        let priest = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &rank1,
            priest,
            None,
            None,
            spells::DiminishingGroup::None,
            [100, 0, 0],
            &[holder(50, priest, 22, 40), holder(6074, priest, 8, 200)],
            true,
            &|id| u32::from(id == 6074),
        );

        // Assert
        assert!(outcome.blocked, "the stronger rank keeps its slot");
        assert!(
            outcome.removals.is_empty(),
            "a refused holder must not strip the group-mate, got {:?}",
            outcome.removals
        );
    }

    /// PIN — a `UNIQUE` group member displaces the group regardless of caster (Food, Flask, Seal).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (the `spell_group` arm)
    #[test]
    fn a_unique_group_member_displaces_another_casters_member() {
        // Arrange: two members of group 4 (Flask Elixir), differing aura kinds so the rule table
        // itself never pairs them — only the group makes them exclusive.
        let old = buff(11390, 22, 0, 40);
        let new = buff(11406, 34, 0, 60);
        let store = spells::SpellStore::from_templates([old.clone(), new.clone()])
            .with_spell_groups([
                (11390, group(4, spells::SpellGroupRule::Unique)),
                (11406, group(4, spells::SpellGroupRule::Unique)),
            ]);
        let me = player(1);
        let other = player(2);

        // Act
        let outcome = no_stack_removals(
            &store,
            &new,
            me,
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(11390, other, 22, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 11390,
                caster: None
            }]
        );
    }

    /// An aura must not remove the aura that TRIGGERED it, in either direction. Upstream compares
    /// `SpellAuraHolder::m_triggeredBy` — the spell whose trigger effect cast the holder, which is a
    /// DIFFERENT field from the triggering *aura* — on both the existing holder and the incoming one,
    /// and skips the pair outright. Without it, a trigger effect whose child shares an exclusive
    /// spell group with its own parent evicts the parent mid-cast.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (:4988-4991)
    #[test]
    fn a_holder_never_removes_the_aura_that_triggered_it_nor_is_removed_by_it() {
        // Arrange: two members of one UNIQUE group — normally they displace each other.
        let parent = buff(4001, 22, 0, 40);
        let child = buff(4002, 34, 0, 60);
        let store = spells::SpellStore::from_templates([parent.clone(), child.clone()])
            .with_spell_groups([
                (4001, group(4, spells::SpellGroupRule::Unique)),
                (4002, group(4, spells::SpellGroupRule::Unique)),
            ]);
        let me = player(1);

        // Control: with no trigger relationship the group evicts the standing holder.
        let unrelated = no_stack_removals(
            &store,
            &child,
            me,
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(4001, me, 22, 40)],
            true,
            &flat_ranks,
        );
        assert_eq!(
            unrelated.removals,
            vec![NoStackRemoval {
                spell: 4001,
                caster: None
            }],
            "without a trigger relationship the group arm still evicts"
        );

        // Act: the STANDING holder was triggered by the incoming spell.
        let mut triggered_holder = holder(4001, me, 22, 40);
        triggered_holder.triggered_by = Some(4002);
        let existing_was_triggered = no_stack_removals(
            &store,
            &child,
            me,
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[triggered_holder],
            true,
            &flat_ranks,
        );

        // Act: the reverse — the INCOMING holder was triggered by the standing one.
        let incoming_was_triggered = no_stack_removals(
            &store,
            &child,
            me,
            None,
            Some(4001),
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(4001, me, 22, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert_eq!(
            existing_was_triggered,
            NoStackOutcome::default(),
            "an aura must not be removed by the aura it triggered"
        );
        assert_eq!(
            incoming_was_triggered,
            NoStackOutcome::default(),
            "nor may an aura remove the aura that triggered it"
        );
    }

    /// The diminishing-returns group is a uniqueness source: two holders of the same DR bucket
    /// cannot coexist even when the stacking rules would let them. `DIMINISHING_LIMITONLY` is
    /// excluded (it is a duration cap, not a real group), and so is `DIMINISHING_NONE`.
    ///
    /// The group is pinned on the holder at CAST time — `Spell::CanSpellDiminish()`, the miss
    /// condition and the triggered flag all feed it — so it is threaded in rather than recomputed.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (:5006-5012)
    #[test]
    fn two_holders_of_one_diminishing_returns_group_cannot_coexist() {
        // Arrange: two spells with nothing in common — different aura kinds, no group, no chain —
        // so only the DR bucket can make them exclusive.
        let standing = debuff(4101, 22, 0, 40);
        let incoming = debuff(4102, 34, 0, 60);
        let store = spells::SpellStore::from_templates([standing.clone(), incoming.clone()]);
        let me = player(1);
        let at = |group: spells::DiminishingGroup| {
            let mut aura = holder(4101, me, 22, 40);
            aura.diminish_group = group;
            aura
        };

        // Control: no DR bucket on either side — they coexist.
        assert_eq!(
            no_stack_removals(
                &store,
                &incoming,
                me,
                None,
                None,
                spells::DiminishingGroup::None,
                [60, 0, 0],
                &[at(spells::DiminishingGroup::None)],
                true,
                &flat_ranks,
            ),
            NoStackOutcome::default(),
            "two unrelated debuffs coexist"
        );

        // Act: the same bucket on both.
        let shared = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            None,
            spells::DiminishingGroup::ControlStun,
            [60, 0, 0],
            &[at(spells::DiminishingGroup::ControlStun)],
            true,
            &flat_ranks,
        );
        // Act: different buckets.
        let different = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            None,
            spells::DiminishingGroup::ControlStun,
            [60, 0, 0],
            &[at(spells::DiminishingGroup::Fear)],
            true,
            &flat_ranks,
        );
        // Act: LIMITONLY on both — a duration cap, explicitly not a uniqueness source.
        let limit_only = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            None,
            spells::DiminishingGroup::LimitOnly,
            [60, 0, 0],
            &[at(spells::DiminishingGroup::LimitOnly)],
            true,
            &flat_ranks,
        );

        // Assert
        assert_eq!(
            shared.removals,
            vec![NoStackRemoval {
                spell: 4101,
                caster: None
            }],
            "the shared DR bucket evicts the standing holder"
        );
        assert_eq!(
            different,
            NoStackOutcome::default(),
            "different DR buckets coexist"
        );
        assert_eq!(
            limit_only,
            NoStackOutcome::default(),
            "DIMINISHING_LIMITONLY is a duration cap, not a uniqueness source"
        );
    }

    /// A holder cast by a TALENT's trigger effect spares any existing aura that talent itself
    /// modifies — `IsSpellCanAffectSpell(triggeredBy, existing)`, i.e. any of the talent's spellmod
    /// affect masks overlapping the existing spell's family flags. Only for a pair that is not
    /// already unique.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (:5030-5031) -> classic/src/game/Spells/SpellMgr.cpp `SpellMgr::IsSpellCanAffectSpell`
    #[test]
    fn a_talent_triggered_holder_spares_the_auras_that_talent_affects() {
        // Arrange: two same-family, same-flag, same-aura spells — the multirank shape the stacking
        // rule table refuses to let coexist, with no spell group to make the pair "unique".
        let mut standing = buff(4201, 8, 0, 100);
        standing.family_name = 6;
        standing.family_flags = 0x40;
        let mut incoming = buff(4202, 8, 0, 200);
        incoming.family_name = 6;
        incoming.family_flags = 0x40;
        // The talent that triggered the incoming cast. `GetSpellAffectMask` falls back to
        // `EffectItemType`, so that column carries the family mask it modifies.
        let mut talent = buff(4203, 108, 0, 0);
        talent.family_name = 6;
        talent.item_type = [0x40, 0, 0];
        // A talent that modifies something else entirely.
        let mut other_talent = buff(4204, 108, 0, 0);
        other_talent.family_name = 6;
        other_talent.item_type = [0x8000, 0, 0];
        let store = spells::SpellStore::from_templates([
            standing.clone(),
            incoming.clone(),
            talent.clone(),
            other_talent.clone(),
        ]);
        let me = player(1);

        // Control: no trigger parent — the standing holder goes.
        let untriggered = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            None,
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[holder(4201, me, 8, 100)],
            true,
            &flat_ranks,
        );
        assert_eq!(
            untriggered.removals,
            vec![NoStackRemoval {
                spell: 4201,
                caster: None
            }],
            "the two non-stackable siblings normally displace each other"
        );

        // Act
        let affected = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            Some(4203),
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[holder(4201, me, 8, 100)],
            true,
            &flat_ranks,
        );
        let unaffected = no_stack_removals(
            &store,
            &incoming,
            me,
            None,
            Some(4204),
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[holder(4201, me, 8, 100)],
            true,
            &flat_ranks,
        );

        // Assert
        assert_eq!(
            affected,
            NoStackOutcome::default(),
            "the triggering talent affects the standing spell, so it is spared"
        );
        assert_eq!(
            unaffected.removals,
            vec![NoStackRemoval {
                spell: 4201,
                caster: None
            }],
            "a talent that affects something else spares nothing"
        );
    }

    /// PIN — a `UNIQUE_PER_CASTER` group leaves another caster's member alone (two paladins may
    /// each keep a Blessing on one target).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`personal && stackable` -> `continue`)
    #[test]
    fn a_unique_per_caster_group_leaves_another_casters_member() {
        // Arrange
        let old = buff(19740, 22, 0, 40);
        let new = buff(19742, 34, 0, 60);
        let store = spells::SpellStore::from_templates([old.clone(), new.clone()])
            .with_spell_groups([
                (19740, group(7, spells::SpellGroupRule::UniquePerCaster)),
                (19742, group(7, spells::SpellGroupRule::UniquePerCaster)),
            ]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &new,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(19740, player(2), 22, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(
            outcome.removals.is_empty(),
            "another paladin's blessing survives"
        );
    }

    /// PIN — the same caster's own `UNIQUE_PER_CASTER` member IS displaced, and only theirs.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`RemoveAurasByCasterSpell`)
    #[test]
    fn a_unique_per_caster_group_displaces_the_same_casters_member() {
        // Arrange
        let old = buff(19740, 22, 0, 40);
        let new = buff(19742, 34, 0, 60);
        let store = spells::SpellStore::from_templates([old.clone(), new.clone()])
            .with_spell_groups([
                (19740, group(7, spells::SpellGroupRule::UniquePerCaster)),
                (19742, group(7, spells::SpellGroupRule::UniquePerCaster)),
            ]);
        let paladin = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &new,
            paladin,
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(19740, paladin, 22, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 19740,
                caster: Some(paladin)
            }]
        );
    }

    /// PIN — a stronger similar member of an exclusive group refuses the weaker newcomer.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger`
    #[test]
    fn a_stronger_group_member_refuses_the_weaker_newcomer() {
        // Arrange: same aura kind, the existing one bigger.
        let strong = buff(11390, 29, 0, 40);
        let weak = buff(11406, 29, 0, 10);
        let store = spells::SpellStore::from_templates([strong.clone(), weak.clone()])
            .with_spell_groups([
                (11390, group(4, spells::SpellGroupRule::Unique)),
                (11406, group(4, spells::SpellGroupRule::Unique)),
            ]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &weak,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [10, 0, 0],
            &[holder(11390, player(1), 29, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(outcome.blocked);
    }

    /// PIN — two genuinely independent buffs coexist. The removal engine must not widen into a
    /// blanket "one buff wins": different aura kinds never pair, so nothing is touched.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarAuraEffect` (no similarity -> stack)
    #[test]
    fn two_unrelated_buffs_are_left_alone() {
        // Arrange: a +stamina buff meeting an armour buff.
        let mut stamina = buff(1243, 29, 3, 20);
        stamina.family_name = 6;
        stamina.family_flags = 0x08;
        let mut armour = buff(465, 22, 0, 40);
        armour.family_name = 10;
        armour.family_flags = 0x20_0000;
        let store = spells::SpellStore::from_templates([stamina.clone(), armour.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &stamina,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [20, 0, 0],
            &[holder(465, player(2), 22, 40)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// PIN — two periodic-damage auras never displace each other: the rule table returns true for
    /// `SPELL_AURA_PERIODIC_DAMAGE` before any of the exclusivity arms run.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SPELL_AURA_PERIODIC_DAMAGE` arm)
    #[test]
    fn two_dots_of_different_spells_still_stack() {
        // Arrange
        let mut corruption = debuff(172, 3, 0, 30);
        corruption.family_name = 5;
        corruption.family_flags = 0x02;
        let mut agony = debuff(980, 3, 0, 20);
        agony.family_name = 5;
        agony.family_flags = 0x400;
        let store = spells::SpellStore::from_templates([corruption.clone(), agony.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &corruption,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [30, 0, 0],
            &[holder(980, player(1), 3, 20)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// PIN — the cast-item guard on the multirank arm: an item-cast holder only displaces another
    /// rank that came from the SAME item, which is what lets two weapon enchants coexist. A
    /// same-caster application of another rank still displaces the earlier one when no item is
    /// involved, or when both came from the same item.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`if (const ObjectGuid& itemGuid = holder->GetCastItemGuid()) { if (itemGuid !=
    /// existing->GetCastItemGuid()) continue; }`)
    #[test]
    fn an_item_cast_rank_only_displaces_a_rank_from_the_same_item() {
        // Arrange: two ranks of one warlock DoT chain — periodic damage is always stackable, so the
        // multirank arm (and only it) decides, which is where the cast-item guard sits.
        let mut rank1 = debuff(172, 3, 0, 100);
        rank1.family_name = 5;
        rank1.family_flags = 0x02;
        let mut rank2 = debuff(6222, 3, 0, 200);
        rank2.family_name = 5;
        rank2.family_flags = 0x02;
        let mut store = spells::SpellStore::from_templates([rank1.clone(), rank2.clone()]);
        store.augment_chains([(172, 6222)].into_iter());
        let caster = player(1);
        let rank_of = |id: u32| u32::from(id == 6222);
        let left = ObjectGuid::from_high_counter(HighGuid::Item, 10);
        let right = ObjectGuid::from_high_counter(HighGuid::Item, 11);
        let from_item = |item: ObjectGuid| {
            let mut aura = holder(172, caster, 3, 100);
            aura.cast_item = Some(item);
            aura
        };

        // Act / Assert: no item on either side — the lower rank goes, caster-scoped.
        let outcome = no_stack_removals(
            &store,
            &rank2,
            caster,
            None,
            None,
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[holder(172, caster, 3, 100)],
            true,
            &rank_of,
        );
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 172,
                caster: Some(caster),
            }]
        );

        // A DIFFERENT item source: the standing enchant is left alone.
        let outcome = no_stack_removals(
            &store,
            &rank2,
            caster,
            Some(left),
            None,
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[from_item(right)],
            true,
            &rank_of,
        );
        assert!(!outcome.blocked);
        assert!(
            outcome.removals.is_empty(),
            "two weapons' enchants must coexist"
        );

        // The SAME item source: re-enchanting one weapon replaces its own rank.
        let outcome = no_stack_removals(
            &store,
            &rank2,
            caster,
            Some(left),
            None,
            spells::DiminishingGroup::None,
            [200, 0, 0],
            &[from_item(left)],
            true,
            &rank_of,
        );
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 172,
                caster: Some(caster),
            }]
        );
    }

    /// The attribute and effect numbers the no-stack pass branches on, checked by NUMBER against the
    /// oracle — a constant declared with the wrong bit silently reads a different flag while a name
    /// search reports the arm handled.
    ///
    /// upstream: classic/src/game/Spells/SpellDefines.h (`:34`, `:36`, `:77`, `:145`) +
    /// classic/src/game/Spells/SpellEffectDefines.h (`:61`)
    #[test]
    fn the_no_stack_attribute_numbers_match_the_upstream_enums() {
        // Arrange
        let mut probe = spells::SpellTemplate::test_zeroed();
        probe.attributes = SPELL_ATTR_PASSIVE;

        // Act / Assert
        assert_eq!(spells::SPELL_ATTR_IS_ABILITY, 0x10, "SPELL_ATTR_IS_ABILITY");
        assert!(spells::is_passive(&probe), "SPELL_ATTR_PASSIVE = 0x40");
        assert_eq!(
            spells::SPELL_ATTR_EX_AURA_UNIQUE,
            0x800,
            "SPELL_ATTR_EX_AURA_UNIQUE"
        );
        assert_eq!(
            spells::SPELL_ATTR_EX3_DOT_STACKING_RULE,
            0x80,
            "SPELL_ATTR_EX3_DOT_STACKING_RULE"
        );
        assert_eq!(
            EFFECT_APPLY_AREA_AURA_PARTY, 35,
            "SPELL_EFFECT_APPLY_AREA_AURA_PARTY"
        );
    }

    /// PIN — the `IsPassiveSpellStackableWithRanks` early-out: a passive that applies no aura at all
    /// (Riding, a pure `SPELL_EFFECT_SKILL` grant) skips the whole pass, so learning Journeyman
    /// leaves Apprentice standing. Clearing `SPELL_ATTR_PASSIVE` on the same fixture — the one-field
    /// contrast that isolates the arm — sends it through the multirank arm instead and the lower
    /// rank goes.
    ///
    /// Green on arrival: the arm was already ported. Note it is UNREACHABLE through today's call
    /// graph — `apply_spell_auras` routes every passive to `AuraBook::apply_passive` before this
    /// pass runs, while the reference has no such short-circuit — so it is pinned in its reference
    /// shape rather than for a behaviour a player can observe.
    ///
    /// Columns read from `vanilla.spell_template` on 2026-08-02.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`if (IsPassiveSpell(spellProto)) { if (IsPassiveSpellStackableWithRanks(spellProto)) return
    /// true; }`)
    #[test]
    fn a_passive_that_grants_no_aura_at_all_skips_the_whole_pass() {
        // Arrange: Riding Apprentice (33388) and Journeyman (33391) — passive, `SPELL_EFFECT_DUMMY`
        // + `SPELL_EFFECT_SKILL`, no `EffectApplyAuraName` on any slot.
        const EFFECT_DUMMY: i32 = 3;
        const EFFECT_SKILL: i32 = 118;
        let mut apprentice = spells::SpellTemplate::test_zeroed();
        apprentice.id = 33388;
        apprentice.attributes = SPELL_ATTR_PASSIVE;
        apprentice.effect = [EFFECT_DUMMY, EFFECT_SKILL, 0];
        apprentice.misc_value = [0, 762, 0];
        let mut journeyman = apprentice.clone();
        journeyman.id = 33391;
        journeyman.base_points = [0, 1, 0];
        let mut store =
            spells::SpellStore::from_templates([apprentice.clone(), journeyman.clone()]);
        store.augment_chains([(33388, 33391)].into_iter());
        let rider = player(1);
        let rank_of = |id: u32| u32::from(id == 33391);
        let held = holder(33388, rider, 0, 0);

        // Act: the passive as it really ships.
        let outcome = no_stack_removals(
            &store,
            &journeyman,
            rider,
            None,
            None,
            spells::DiminishingGroup::None,
            [0, 0, 0],
            std::slice::from_ref(&held),
            true,
            &rank_of,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(
            outcome.removals.is_empty(),
            "a skill-granting passive coexists with its own ranks"
        );

        // Act: the same fixture with the passive bit cleared — the early-out no longer fires.
        let mut active = journeyman.clone();
        active.attributes = 0;
        let outcome = no_stack_removals(
            &store,
            &active,
            rider,
            None,
            None,
            spells::DiminishingGroup::None,
            [0, 0, 0],
            std::slice::from_ref(&held),
            true,
            &rank_of,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 33388,
                caster: Some(rider),
            }],
            "without the early-out the multirank arm drops the lower rank"
        );
    }

    /// PIN — the passive filter's two `continue`s: another caster's passive is left alone, UNLESS
    /// the incoming spell carries a `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` effect (the experimental
    /// party carve-out), in which case the ranks fight and the standing one goes.
    ///
    /// Green on arrival: the arm was already ported. Synthetic ids — the fixture is the file's
    /// established "uncategorized `MOD_STAT` + `Dispel` Magic" shape, which the rule table separates,
    /// so the verdict turns on the filter and not on the stacker.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`if (!own && !IsSpellHaveEffect(spellProto, SPELL_EFFECT_APPLY_AREA_AURA_PARTY)) continue;`)
    #[test]
    fn another_casters_passive_survives_unless_the_newcomer_is_a_party_area_aura() {
        // Arrange: two ranks of one passive stat chain, held by DIFFERENT casters.
        let mut lower = buff(9000, 29, 0, 10);
        lower.attributes = SPELL_ATTR_PASSIVE;
        lower.dispel = DISPEL_MAGIC;
        let mut higher = buff(9001, 29, 0, 20);
        higher.attributes = SPELL_ATTR_PASSIVE;
        higher.dispel = DISPEL_MAGIC;
        let mut party = higher.clone();
        party.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AREA_AURA_PARTY, 0];
        let mut store = spells::SpellStore::from_templates([
            lower.clone(),
            higher.clone(),
            spells::SpellTemplate::test_zeroed(),
        ]);
        store.augment_chains([(9000, 9001)].into_iter());
        let rank_of = |id: u32| u32::from(id == 9001);
        let held = holder(9000, player(2), 29, 10);

        // Act: an ordinary passive from another caster.
        let outcome = no_stack_removals(
            &store,
            &higher,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [20, 0, 0],
            std::slice::from_ref(&held),
            true,
            &rank_of,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(
            outcome.removals.is_empty(),
            "a passive is non-stackable only against the SAME caster"
        );

        // Act: the same rank as a party area aura.
        let outcome = no_stack_removals(
            &store,
            &party,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [20, 0, 0],
            std::slice::from_ref(&held),
            true,
            &rank_of,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 9000,
                caster: None,
            }],
            "a party area aura is exempt from the same-caster filter"
        );
    }

    /// PIN — `SPELL_ATTR_EX_AURA_UNIQUE` on a holder of the SAME spell id. The arm is reachable only
    /// when the spell ALSO carries `SPELL_ATTR_EX3_DOT_STACKING_RULE`: without it the two casters'
    /// copies are already non-stackable, so the same-spell-id loop of `Unit::AddSpellAuraHolder`
    /// (this port: the refresh path) has removed the standing one before the pass ever runs.
    /// Measured on 2026-08-02: 90 spells in `vanilla.spell_template` carry `AURA_UNIQUE`, 8 carry
    /// the stacking rule, and ZERO carry both — so the second act's fixture is synthetic and the arm
    /// is dead against shipped 1.12 data. Pinned so an upstream data or attribute change cannot
    /// silently drop it.
    ///
    /// Green on arrival: the arm was already ported.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`unique = (personal || spellProto->HasAttribute(SPELL_ATTR_EX_AURA_UNIQUE))`)
    #[test]
    fn an_aura_unique_spell_is_one_per_target_even_when_it_stacks_per_caster() {
        // Arrange: Wandering Plague (3436) as it ships — `attributesEx` 2048, `attributesEx3` 0.
        // Columns read from `vanilla.spell_template` on 2026-08-02; only slot 0 is modelled.
        let mut plague = debuff(3436, 14, 1, 4);
        plague.attributes_ex = spells::SPELL_ATTR_EX_AURA_UNIQUE;
        plague.dispel = 3;
        let store = spells::SpellStore::from_templates([plague.clone()]);
        let held = holder(3436, player(2), 14, 4);

        // Act: the shipped shape — the refresh path owns the other caster's holder.
        let outcome = no_stack_removals(
            &store,
            &plague,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [4, 0, 0],
            std::slice::from_ref(&held),
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());

        // Act: the same spell made per-caster stackable, which is what exposes the arm.
        let mut per_caster = plague.clone();
        per_caster.attributes_ex3 = spells::SPELL_ATTR_EX3_DOT_STACKING_RULE;
        let store = spells::SpellStore::from_templates([per_caster.clone()]);
        let outcome = no_stack_removals(
            &store,
            &per_caster,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [4, 0, 0],
            std::slice::from_ref(&held),
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 3436,
                caster: None,
            }],
            "AURA_UNIQUE beats the per-caster stacking rule, for every caster"
        );
    }

    /// PIN — the `IsSpellWithCasterSourceTargetsOnly` exemption. Devotion Aura is self-cast
    /// (`EffectImplicitTargetA` = `TARGET_UNIT_CASTER`), so downranking it skips the
    /// stronger-existing / higher-rank checks entirely: Rank 1 lands and Rank 3 goes. The same
    /// fixture aimed at a friendly unit instead — the one-field contrast — is refused, exactly like
    /// the Renew downrank two tests up.
    ///
    /// Green on arrival: the arm was already ported. Columns read from `vanilla.spell_template` on
    /// 2026-08-02 (465/643: `Effect` 35, `EffectApplyAuraName` 22, `EffectMiscValue` 1,
    /// `EffectBasePoints` 54/274, `SpellFamilyName` 10, `EffectImplicitTargetA` 1).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`if (!IsSpellWithCasterSourceTargetsOnly(spellProto) &&
    /// !IsSpellWithCasterSourceTargetsOnly(existingSpellProto))`)
    #[test]
    fn a_self_only_downrank_is_not_refused_by_its_stronger_rank() {
        // Arrange
        const TARGET_UNIT_CASTER: u32 = 1;
        const AURA_MOD_RESISTANCE: u32 = 22;
        let mut low = buff(465, AURA_MOD_RESISTANCE, 1, 54);
        low.effect = [EFFECT_APPLY_AREA_AURA_PARTY, 0, 0];
        low.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        low.family_name = 10;
        low.family_flags = 64;
        let mut high = low.clone();
        high.id = 643;
        high.base_points = [274, 0, 0];
        let mut store = spells::SpellStore::from_templates([low.clone(), high.clone()]);
        store.augment_chains([(465, 643)].into_iter());
        let paladin = player(1);
        let rank_of = |id: u32| u32::from(id == 643);

        // Act: the shipped, self-targeted shape.
        let outcome = no_stack_removals(
            &store,
            &low,
            paladin,
            None,
            None,
            spells::DiminishingGroup::None,
            [54, 0, 0],
            &[holder(643, paladin, AURA_MOD_RESISTANCE, 274)],
            true,
            &rank_of,
        );

        // Assert
        assert!(
            !outcome.blocked,
            "a caster-source-only spell skips the stronger-rank refusal"
        );
        // `RemoveAurasDueToSpell`, not `RemoveAurasByCasterSpell`: two ranks of one resistance aura
        // are not stackable, so the block is entered with `personal == false` and the multirank arm
        // — the only thing that would have scoped the removal to this caster — never runs.
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 643,
                caster: None,
            }]
        );

        // Act: the same downrank aimed at somebody else.
        let mut targeted_low = low.clone();
        targeted_low.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
        let mut targeted_high = high.clone();
        targeted_high.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
        let mut store =
            spells::SpellStore::from_templates([targeted_low.clone(), targeted_high.clone()]);
        store.augment_chains([(465, 643)].into_iter());
        let outcome = no_stack_removals(
            &store,
            &targeted_low,
            paladin,
            None,
            None,
            spells::DiminishingGroup::None,
            [54, 0, 0],
            &[holder(643, paladin, AURA_MOD_RESISTANCE, 274)],
            true,
            &rank_of,
        );

        // Assert
        assert!(
            outcome.blocked,
            "without the exemption the stronger rank wins"
        );
        assert!(outcome.removals.is_empty());
    }

    /// Two `+Strength` scrolls do not stack: both are uncategorized (`SpellFamilyName == 0`) and
    /// share a non-zero `Dispel`, so the `MOD_STAT` arm separates them.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SPELL_AURA_MOD_STAT` positive arm, "Do not stack scrolls ... with each other")
    #[test]
    fn two_strength_scrolls_do_not_stack() {
        // Arrange: Scroll of Strength II and III — no family, DISPEL_MAGIC, same stat.
        let mut old = buff(8115, 29, 0, 8);
        old.dispel = DISPEL_MAGIC;
        let mut new = buff(8116, 29, 0, 11);
        new.dispel = DISPEL_MAGIC;
        let store = spells::SpellStore::from_templates([old.clone(), new.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &new,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [11, 0, 0],
            &[holder(8115, player(1), 29, 8)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked, "the newcomer is the stronger scroll");
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 8115,
                caster: None
            }]
        );
    }

    /// A scroll does not stack with the class buff that moves the same stat: exactly one of the two
    /// carries a `SpellFamilyName`, and they share a `Dispel` type.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// ("Do not stack player buffs with scrolls")
    #[test]
    fn a_scroll_does_not_stack_with_the_class_buff_for_the_same_stat() {
        // Arrange: Power Word: Fortitude meets Scroll of Stamina.
        let mut fortitude = buff(1243, 29, 3, 20);
        fortitude.family_name = 6;
        fortitude.family_flags = 0x08;
        fortitude.dispel = DISPEL_MAGIC;
        let mut scroll = buff(8091, 29, 3, 8);
        scroll.dispel = DISPEL_MAGIC;
        let store = spells::SpellStore::from_templates([fortitude.clone(), scroll.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &fortitude,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [20, 0, 0],
            &[holder(8091, player(2), 29, 8)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(
            !outcome.blocked,
            "the class buff is the stronger of the two"
        );
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 8091,
                caster: None
            }]
        );
    }

    /// Two attack-power debuffs from different class families do not stack (Curse of Weakness vs
    /// Demoralizing Shout): the arm only lets two UNCATEGORIZED debuffs coexist.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SPELL_AURA_MOD_ATTACK_POWER` arm)
    #[test]
    fn two_attack_power_debuffs_of_different_families_do_not_stack() {
        // Arrange
        let mut curse = debuff(702, 99, 0, -20);
        curse.family_name = 5;
        curse.family_flags = 0x80;
        let mut shout = debuff(1160, 99, 0, -30);
        shout.family_name = 4;
        shout.family_flags = 0x40;
        let store = spells::SpellStore::from_templates([curse.clone(), shout.clone()]);

        // Act: the incoming curse is the WEAKER of the two, so the stronger existing shout wins.
        let outcome = no_stack_removals(
            &store,
            &curse,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [-20, 0, 0],
            &[holder(1160, player(2), 99, -30)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(outcome.blocked, "the stronger existing debuff holds");
    }

    /// Two uncategorized attack-power debuffs DO stack — the same arm's escape hatch.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (`return (!entry->SpellFamilyName && !entry2->SpellFamilyName)`)
    #[test]
    fn two_uncategorized_attack_power_debuffs_stack() {
        // Arrange
        let first = debuff(9080, 99, 0, -20);
        let second = debuff(11976, 99, 0, -30);
        let store = spells::SpellStore::from_templates([first.clone(), second.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &first,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [-20, 0, 0],
            &[holder(11976, player(2), 99, -30)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// Two mounts never coexist: `SPELL_AURA_MOUNTED` is on the never-stacking list.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the never-stacking arm)
    #[test]
    fn a_second_mount_replaces_the_first() {
        // Arrange
        let old = buff(458, 78, 0, 60);
        let new = buff(6648, 78, 0, 100);
        let store = spells::SpellStore::from_templates([old.clone(), new.clone()]);
        let rider = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &new,
            rider,
            None,
            None,
            spells::DiminishingGroup::None,
            [100, 0, 0],
            &[holder(458, rider, 78, 60)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 458,
                caster: None
            }]
        );
    }

    /// Two shapeshift forms never coexist.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the never-stacking arm — `SPELL_AURA_MOD_SHAPESHIFT`)
    #[test]
    fn a_second_shapeshift_form_replaces_the_first() {
        // Arrange: Bear Form meeting Cat Form — same family, different flags, so `multirank` is
        // false and only the never-stacking arm can separate them.
        let mut bear = buff(5487, 36, 5, 0);
        bear.family_name = 7;
        bear.family_flags = 0x02;
        let mut cat = buff(768, 36, 1, 0);
        cat.family_name = 7;
        cat.family_flags = 0x04;
        let store = spells::SpellStore::from_templates([bear.clone(), cat.clone()]);
        let druid = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &cat,
            druid,
            None,
            None,
            spells::DiminishingGroup::None,
            [0, 0, 0],
            &[holder(5487, druid, 36, 0)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 5487,
                caster: None
            }]
        );
    }

    /// Two healing-reduction debuffs with DIFFERENT misc values do not stack (Mortal Strike vs
    /// Hex of Weakness).
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SPELL_AURA_MOD_HEALING_PCT` arm — `return (misc == misc2)`)
    #[test]
    fn two_healing_reduction_debuffs_with_different_misc_do_not_stack() {
        // Arrange
        let mut mortal = debuff(12294, 118, 0, -50);
        mortal.family_name = 4;
        mortal.family_flags = 0x20_0000;
        let mut hex = debuff(9035, 118, 1, -20);
        hex.family_name = 5;
        hex.family_flags = 0x1000;
        let store = spells::SpellStore::from_templates([mortal.clone(), hex.clone()]);

        // Act: the weaker hex lands over the stronger mortal strike.
        let outcome = no_stack_removals(
            &store,
            &hex,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [-20, 0, 0],
            &[holder(12294, player(2), 118, -50)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(outcome.blocked, "the stronger existing debuff holds");
    }

    /// PIN — a positive haste buff explicitly stacks with another one: the `MOD_MELEE_HASTE` arm
    /// returns true for positive effects, so the removal engine must leave both alone.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (`if (positive) return true;`)
    #[test]
    fn two_positive_haste_buffs_stack() {
        // Arrange
        let mut windfury = buff(8515, 138, 0, 20);
        windfury.family_name = 11;
        windfury.family_flags = 0x20_0000;
        let mut frenzy = buff(8599, 138, 0, 30);
        frenzy.family_name = 9;
        frenzy.family_flags = 0x80_0000;
        let store = spells::SpellStore::from_templates([windfury.clone(), frenzy.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &frenzy,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [30, 0, 0],
            &[holder(8515, player(1), 138, 20)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// A passive never fights an active. The verdict is settled BEFORE the rule table: the standing
    /// holder is passive and is not another rank of the newcomer, so the passive filter's second
    /// `continue` skips it — `SpellStacker`'s own `passive1 != passive2` short-circuit would agree,
    /// but never gets asked.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveNoStackAurasDueToAuraHolder`
    /// (`if (!sSpellMgr.IsSpellAnotherRankOfSpell(spellId, existingSpellId)) continue;`)
    #[test]
    fn a_passive_and_an_active_of_the_same_shape_coexist() {
        // Arrange: identical MOD_STAT shape, one flagged passive.
        let mut talent = buff(16929, 29, 0, 10);
        talent.attributes = 0x40; // SPELL_ATTR_PASSIVE
        talent.dispel = DISPEL_MAGIC;
        let mut scroll = buff(8115, 29, 0, 8);
        scroll.dispel = DISPEL_MAGIC;
        let store = spells::SpellStore::from_templates([talent.clone(), scroll.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &scroll,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [8, 0, 0],
            &[holder(16929, player(1), 29, 10)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// Two Well Fed buffs are exempt from the stack rules against a non-Well-Fed spell, so a food
    /// buff never displaces (or is displaced by) an ordinary stat buff.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the `SpellGroupId::WELL_FED` carve-out)
    #[test]
    fn a_well_fed_buff_is_exempt_from_the_stat_rules() {
        // Arrange: the Well Fed spell is group 3; the scroll is in some other group so BOTH have
        // group data, which is what the reference requires to reach the carve-out.
        let mut well_fed = buff(19705, 29, 0, 6);
        well_fed.dispel = DISPEL_MAGIC;
        let mut scroll = buff(8115, 29, 0, 8);
        scroll.dispel = DISPEL_MAGIC;
        let store = spells::SpellStore::from_templates([well_fed.clone(), scroll.clone()])
            .with_spell_groups([
                (19705, group(3, spells::SpellGroupRule::Unique)),
                (8115, group(4, spells::SpellGroupRule::Unique)),
            ]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &well_fed,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [6, 0, 0],
            &[holder(8115, player(1), 29, 8)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert!(outcome.removals.is_empty());
    }

    /// Measured, not argued: the real 1.12 `spell_template` columns for Arcane Intellect (10157)
    /// and Scroll of Intellect (8096) — both `SPELL_AURA_MOD_STAT` on `EffectMiscValue` 3
    /// (Intellect), both `Dispel` 1 (Magic), one with a `SpellFamilyName` and one without. That is
    /// exactly the "do not stack player buffs with scrolls" arm, and the scroll is the weaker of
    /// the two so it is the one that goes.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    #[test]
    fn arcane_intellect_displaces_a_scroll_of_intellect() {
        // Arrange — columns read from `vanilla.spell_template` on 2026-08-02.
        let mut arcane = spells::SpellTemplate::test_zeroed();
        arcane.id = 10157;
        arcane.family_name = 3;
        arcane.family_flags = 1024;
        arcane.dispel = 1;
        arcane.attributes = 65536;
        arcane.effect = [6, 0, 0];
        arcane.apply_aura = [29, 0, 0];
        arcane.misc_value = [3, 0, 0];
        arcane.base_points = [30, 0, 0];
        arcane.implicit_target_a = [21, 0, 0];
        let mut scroll = spells::SpellTemplate::test_zeroed();
        scroll.id = 8096;
        scroll.dispel = 1;
        scroll.attributes = 65536;
        scroll.effect = [6, 0, 0];
        scroll.apply_aura = [29, 0, 0];
        scroll.misc_value = [3, 0, 0];
        scroll.base_points = [3, 0, 0];
        scroll.implicit_target_a = [21, 0, 0];
        let store = spells::SpellStore::from_templates([arcane.clone(), scroll.clone()]);

        // Act
        let outcome = no_stack_removals(
            &store,
            &arcane,
            player(1),
            None,
            None,
            spells::DiminishingGroup::None,
            [31, 0, 0],
            &[holder(8096, player(1), 29, 4)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 8096,
                caster: None
            }]
        );
    }

    /// Measured, not argued: Brown Horse (458) and Chestnut Mare (6648) as the live data carries
    /// them — `SPELL_AURA_MOUNTED`, `TARGET_UNIT_CASTER`, no family. Mounting a second horse drops
    /// the first, and the caster-source-only exemption means the stronger-aura guard never runs.
    ///
    /// upstream: classic/src/game/Spells/SpellStacking.cpp `SpellStacker::IsStackableAuraEffect`
    /// (the never-stacking arm) + classic/src/game/Spells/SpellMgr.h
    /// `IsSpellWithCasterSourceTargetsOnly`
    #[test]
    fn a_second_horse_unseats_the_first() {
        // Arrange — columns read from `vanilla.spell_template` on 2026-08-02.
        let mut brown = spells::SpellTemplate::test_zeroed();
        brown.id = 458;
        brown.attributes = 269_582_608;
        brown.effect = [6, 0, 0];
        brown.apply_aura = [78, 0, 0];
        brown.misc_value = [284, 0, 0];
        brown.implicit_target_a = [1, 0, 0];
        let mut mare = brown.clone();
        mare.id = 6648;
        mare.misc_value = [4269, 0, 0];
        let store = spells::SpellStore::from_templates([brown.clone(), mare.clone()]);
        let rider = player(1);

        // Act
        let outcome = no_stack_removals(
            &store,
            &mare,
            rider,
            None,
            None,
            spells::DiminishingGroup::None,
            [60, 0, 0],
            &[holder(458, rider, 78, 60)],
            true,
            &flat_ranks,
        );

        // Assert
        assert!(!outcome.blocked);
        assert_eq!(
            outcome.removals,
            vec![NoStackRemoval {
                spell: 458,
                caster: None
            }]
        );
    }

    /// `RemoveNoStackAurasDueToAuraHolder` runs for EVERY holder, passive included — that is why it
    /// opens with `IsPassiveSpellStackableWithRanks` and carries a passive non-stackable filter.
    /// Routing passives around the pass left BOTH ranks of a passive talent in the book after a
    /// rank-up, so both sets of modifiers applied: silent stat inflation.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder` ->
    /// `Unit::RemoveNoStackAurasDueToAuraHolder` (`IsPassiveSpell` early-out at :4945 and the
    /// passive non-stackable filter at :4975)
    #[tokio::test]
    async fn a_passive_rank_up_drops_the_lower_rank_instead_of_keeping_both() {
        /// `SPELL_ATTR_PASSIVE`. upstream: SharedDefines.h.
        const PASSIVE: u32 = 0x40;
        const RANK1: u32 = 90101;
        const RANK2: u32 = 90102;

        // Arrange: a two-rank passive talent — an APPLY_AURA passive, so
        // `IsPassiveSpellStackableWithRanks` is false and the pass really walks the holders.
        let talent = |id: u32, amount: i32| {
            let mut template = spells::SpellTemplate::test_zeroed();
            template.id = id;
            template.attributes = PASSIVE;
            template.effect[0] = EFFECT_APPLY_AURA;
            template.apply_aura[0] = crate::auras::AURA_MOD_INCREASE_SPEED;
            template.base_points[0] = amount;
            template
        };
        let rank1 = talent(RANK1, 10);
        let rank2 = talent(RANK2, 20);
        let mut fixture = TestMap::new();
        {
            let mut store = spells::SpellStore::from_templates([rank1.clone(), rank2.clone()]);
            store.augment_chains(std::iter::once((RANK1, RANK2)));
            fixture.map().sim.spell_store = std::sync::Arc::new(store);
        }
        let student = fixture.spawn_player(|_| {});
        apply_spell_auras(
            fixture.map(),
            student,
            student,
            &rank1,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            fixture.map().sim.aura.book.of(student).len(),
            1,
            "rank 1 is up"
        );

        // Act: the talent is ranked up.
        apply_spell_auras(
            fixture.map(),
            student,
            student,
            &rank2,
            0,
            spells::ALL_EFFECTS,
        );

        // Assert: only the higher rank survives.
        let held: Vec<u32> = fixture
            .map()
            .sim
            .aura
            .book
            .of(student)
            .iter()
            .map(|aura| aura.spell)
            .collect();
        assert_eq!(
            held,
            vec![RANK2],
            "the lower passive rank must go — both ranks means both sets of modifiers"
        );

        // Act: and a downrank is refused while the higher rank holds.
        apply_spell_auras(
            fixture.map(),
            student,
            student,
            &rank1,
            0,
            spells::ALL_EFFECTS,
        );
        let held: Vec<u32> = fixture
            .map()
            .sim
            .aura
            .book
            .of(student)
            .iter()
            .map(|aura| aura.spell)
            .collect();
        assert_eq!(held, vec![RANK2], "the stronger existing rank wins");
    }

    /// `Unit::AddSpellAuraHolder` runs `RemoveNoStackAurasDueToAuraHolder` FIRST and only reaches
    /// the `TRACK_AURA_TYPE_SINGLE_TARGET` scan if it survived — the no-stack refusal `return
    /// false`s out before the tracking map is ever touched. So a mage who downranks Polymorph onto
    /// a target already holding the higher rank keeps the sheep it already has out: the refused
    /// application must not break the caster's prior single-target aura off its old victim.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder` (:4792-4801)
    #[tokio::test]
    async fn a_refused_application_does_not_break_the_casters_other_single_target_aura() {
        /// `MECHANIC_POLYMORPH`. upstream: classic/src/game/Spells/SpellMgr.h `Mechanics`
        const MECHANIC_POLYMORPH: u32 = 17;
        /// `SPELLFAMILY_MAGE`.
        const SPELLFAMILY_MAGE: u32 = 3;
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: classic/src/game/Spells/SpellDefines.h
        const EFFECT_APPLY_AURA: i32 = 6;
        /// Polymorph ranks 1 and 2.
        const POLYMORPH_R1: u32 = 118;
        const POLYMORPH_R2: u32 = 12824;

        // Arrange — two ranks of one single-target spell, chained, the higher one stronger.
        let sheep = |id: u32, amount: i32| {
            let mut template = spells::SpellTemplate::test_zeroed();
            template.id = id;
            template.mechanic = MECHANIC_POLYMORPH;
            template.family_name = SPELLFAMILY_MAGE;
            template.family_flags = 0x0100_0000;
            template.effect[0] = EFFECT_APPLY_AURA;
            template.apply_aura[0] = crate::auras::AURA_MOD_DECREASE_SPEED;
            template.base_points[0] = amount;
            template
        };
        let rank1 = sheep(POLYMORPH_R1, 10);
        let rank2 = sheep(POLYMORPH_R2, 20);
        let mut fixture = TestMap::new().with_spells([rank1.clone(), rank2.clone()]);
        {
            let mut store = spells::SpellStore::from_templates([rank1.clone(), rank2.clone()]);
            store.augment_chains(std::iter::once((POLYMORPH_R1, POLYMORPH_R2)));
            fixture.map().sim.spell_store = std::sync::Arc::new(store);
        }
        let mage = fixture.spawn_player(|_| {});
        let rival = fixture.spawn_player(|_| {});
        let first_sheep = fixture.spawn_creature(|_| {});
        let second_sheep = fixture.spawn_creature(|_| {});
        // The mage's sheep is out on the first target…
        apply_spell_auras(
            fixture.map(),
            mage,
            first_sheep,
            &rank2,
            0,
            spells::ALL_EFFECTS,
        );
        // …and a rival already has the HIGHER rank on the second.
        apply_spell_auras(
            fixture.map(),
            rival,
            second_sheep,
            &rank2,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(fixture.map().sim.aura.book.of(first_sheep).len(), 1);

        // Act — the mage downranks onto the second target. The no-stack pass refuses it.
        apply_spell_auras(
            fixture.map(),
            mage,
            second_sheep,
            &rank1,
            0,
            spells::ALL_EFFECTS,
        );

        // Assert — refused, and the mage's ORIGINAL sheep is still standing.
        let landed: Vec<u32> = fixture
            .map()
            .sim
            .aura
            .book
            .of(second_sheep)
            .iter()
            .map(|held| held.spell)
            .collect();
        assert_eq!(
            landed,
            vec![POLYMORPH_R2],
            "the weaker downrank must be refused"
        );
        let kept: Vec<u32> = fixture
            .map()
            .sim
            .aura
            .book
            .of(first_sheep)
            .iter()
            .map(|held| held.spell)
            .collect();
        assert_eq!(
            kept,
            vec![POLYMORPH_R2],
            "a refused application never reaches the single-target tracking scan"
        );
    }

    /// `Aura::HandleManaShield` is the aura's only apply-side behaviour: the pool grows by **half**
    /// the caster's advertised spell-power benefit for the spell's school, level-penalised. The
    /// gate is `SPELLFAMILY_MAGE` plus the Mana Shield family flag (0x8000), so the non-mage
    /// carriers of aura 97 — the Shield Generator (27759) and "Mana Shield (PT)" (8373), both
    /// `SpellFamilyName` 0 — take the bare rolled pool.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleManaShield` (:5063-5094)
    #[tokio::test]
    async fn mana_shield_pools_grow_by_half_the_casters_spell_power() {
        /// `SPELL_EFFECT_APPLY_AURA`.
        const EFFECT_APPLY_AURA: i32 = 6;
        /// `SPELL_AURA_MOD_DAMAGE_DONE`.
        const MOD_DAMAGE_DONE: u32 = 13;
        /// `SPELL_SCHOOL_ARCANE` and its mask.
        const SCHOOL_ARCANE: u8 = 6;
        const SCHOOL_MASK_ARCANE: i32 = 64;

        // Arrange — Mana Shield rank 1: a 120-point pool, arcane, mage family, spell level 20 (so
        // the level penalty is exactly 1.0 and the arithmetic stays legible).
        let mut shield = spells::SpellTemplate::test_zeroed();
        shield.id = 1463;
        shield.school = SCHOOL_ARCANE;
        shield.spell_level = 20;
        shield.family_name = spells::SPELLFAMILY_MAGE;
        shield.family_flags = 0x0000_0000_0000_8000;
        shield.effect[0] = EFFECT_APPLY_AURA;
        shield.apply_aura[0] = auras::AURA_MANA_SHIELD;
        shield.misc_value[0] = 1;
        shield.base_points[0] = 119;
        shield.base_dice[0] = 1;
        shield.effect_multiple_value[0] = 2.0;
        // The same aura on a non-mage carrier (the Shield Generator's family is 0).
        let mut generator = shield.clone();
        generator.id = 27759;
        generator.family_name = 0;
        generator.family_flags = 0;
        // +100 arcane spell damage, worn as a passive.
        let mut power = spells::SpellTemplate::test_zeroed();
        power.id = 90_501;
        power.apply_aura[0] = MOD_DAMAGE_DONE;
        power.misc_value[0] = SCHOOL_MASK_ARCANE;

        let mut fixture =
            TestMap::new().with_spells([shield.clone(), generator.clone(), power.clone()]);
        let mage = fixture.spawn_player(|_| {});
        fixture.map().sim.aura.book.apply_passive(
            mage,
            &power,
            [(MOD_DAMAGE_DONE, 100), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );

        // Act
        apply_spell_auras(fixture.map(), mage, mage, &shield, 0, spells::ALL_EFFECTS);

        // Assert — 120 rolled + ⌊100 x 0.5 x 1.0⌋ = 170.
        assert_eq!(
            fixture
                .map()
                .sim
                .aura
                .book
                .aura_modifier_amount(mage, 1463, auras::AURA_MANA_SHIELD),
            Some(170),
            "the pool takes +50% of the caster's advertised spell power"
        );

        // And the non-mage carrier of the same aura takes nothing.
        let generator_unit = fixture.spawn_player(|_| {});
        fixture.map().sim.aura.book.apply_passive(
            generator_unit,
            &power,
            [(MOD_DAMAGE_DONE, 100), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );
        apply_spell_auras(
            fixture.map(),
            generator_unit,
            generator_unit,
            &generator,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            fixture.map().sim.aura.book.aura_modifier_amount(
                generator_unit,
                27759,
                auras::AURA_MANA_SHIELD
            ),
            Some(120),
            "the family gate keeps the bonus off non-mage carriers"
        );
    }

    /// A creature's aura removal never reached the fade side effects: `on_aura_removed` opened with
    /// a player gate, so every `Aura::Handle*(apply = false)` was skipped for a mob while the APPLY
    /// half ran for it unconditionally. The mob kept whatever the apply half wrote — a stunned or
    /// sapped add broadcast `UNIT_FLAG_STUNNED` to every observer for the rest of its life, and a
    /// Divine-Intervention-shaped `UNIT_FLAG_UNTARGETABLE` never came off, so nothing could ever
    /// attack it again.
    ///
    /// Upstream's `SpellAuraHolder::_RemoveSpellAuraHolder` makes no player/creature distinction —
    /// it is a `Unit` method calling `Unit` handlers.
    ///
    /// Four earlier fixes hoisted their own removal above the gate to work around it (bind-sight,
    /// Beast Lore, Hunter's Mark, the charm/fear un-suppress); each is idempotent, so this test also
    /// covers them running twice.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp
    /// `SpellAuraHolder::_RemoveSpellAuraHolder` (:5300-5387) driving
    /// `Aura::HandleModStun` (:2478-2506) and `Aura::HandleModUnattackable` (:2585)
    #[tokio::test]
    async fn a_creature_sheds_its_aura_flags_when_the_aura_fades() {
        /// Hammer of Justice — `SPELL_AURA_MOD_STUN`.
        const HAMMER_OF_JUSTICE: u32 = 853;
        /// Divine Intervention — `SPELL_AURA_MOD_UNATTACKABLE` (93).
        const DIVINE_INTERVENTION: u32 = 19753;
        /// `SPELL_AURA_MOD_UNATTACKABLE`. upstream: SpellAuraDefines.h (handler slot 93).
        const AURA_MOD_UNATTACKABLE: u32 = 93;
        /// `UNIT_FLAG_STUNNED`. upstream: classic/src/game/Entities/Unit.h:487.
        const UNIT_FLAG_STUNNED: u32 = 0x0004_0000;
        /// `UNIT_FLAG_UNTARGETABLE`. upstream: classic/src/game/Entities/Unit.h:482.
        const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;

        let spell = |id: u32, kind: u32| {
            let mut template = spells::SpellTemplate::test_zeroed();
            template.id = id;
            template.effect = [APPLY_AURA, 0, 0];
            template.apply_aura = [kind, 0, 0];
            // A named unit, so the aura lands on the STRUCK unit rather than defaulting to the
            // caster the way a doubly-`TARGET_NONE` `APPLY_AURA` does.
            template.implicit_target_a = [21, 0, 0];
            template
        };
        let stun = spell(HAMMER_OF_JUSTICE, auras::AURA_MOD_STUN);
        let sanctuary = spell(DIVINE_INTERVENTION, AURA_MOD_UNATTACKABLE);
        let mut fixture = TestMap::new().with_spells([stun.clone(), sanctuary.clone()]);
        let paladin = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|_| {});
        let flags = |fixture: &mut TestMap| match fixture.map().sim.map.get(mob) {
            Some(crate::entities::Entity::Creature(creature)) => creature.unit_flags,
            _ => 0,
        };

        // Act — both land on the creature.
        apply_spell_auras(fixture.map(), paladin, mob, &stun, 0, spells::ALL_EFFECTS);
        apply_spell_auras(
            fixture.map(),
            paladin,
            mob,
            &sanctuary,
            0,
            spells::ALL_EFFECTS,
        );

        // Assert — the apply half has always run for a creature, so both flags are up…
        let held = flags(&mut fixture);
        assert!(
            held & UNIT_FLAG_STUNNED != 0,
            "the stun writes UNIT_FLAG_STUNNED on a creature"
        );
        assert!(
            held & UNIT_FLAG_UNTARGETABLE != 0,
            "the unattackable aura writes UNIT_FLAG_UNTARGETABLE on a creature"
        );

        // Act — and they fade.
        super::remove_aura(fixture.map(), mob, HAMMER_OF_JUSTICE);
        super::remove_aura(fixture.map(), mob, DIVINE_INTERVENTION);

        // Assert — so does everything they wrote.
        let held = flags(&mut fixture);
        assert_eq!(
            held & (UNIT_FLAG_STUNNED | UNIT_FLAG_UNTARGETABLE),
            0,
            "a creature's fade side effects run too: no flag outlives its aura"
        );
    }

    // ---------------------------------------------------------------------------------------
    // `Unit::RemoveAllAurasOnEvade`.
    // ---------------------------------------------------------------------------------------

    /// The sweep a creature runs as it leaves combat drops the fight's leftovers and keeps exactly
    /// what the reference's predicate spares — a charmed unit stays charmed, an
    /// `IGNORE_EVADE`/`AURA_STAYS_AFTER_COMBAT` aura stays up, and so does a hand-listed id.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAllAurasOnEvade`
    #[tokio::test]
    async fn an_evade_sheds_the_fights_auras_and_keeps_the_five_spared_kinds() {
        // Arrange — one of each arm of `IsSpellRemovedOnEvade`, plus a plain debuff.
        const CORRUPTION: u32 = 172;
        const ENSLAVE_DEMON: u32 = 1098;
        const MIND_CONTROL: u32 = 605;
        const IGNORES_EVADE: u32 = 90_601;
        const STAYS_AFTER_COMBAT: u32 = 90_602;
        /// "Thrash", `IsSpellRemovedOnEvade`'s hand-kept list (SpellMgr.h:544).
        const THRASH: u32 = 8876;

        let corruption = debuff(CORRUPTION, auras::AURA_PERIODIC_DAMAGE, 0, 30);
        let mut enslave = debuff(ENSLAVE_DEMON, auras::AURA_MOD_CHARM, 0, 0);
        enslave.apply_aura = [auras::AURA_MOD_CHARM, 0, 0];
        let mut mind_control = debuff(MIND_CONTROL, auras::AURA_MOD_POSSESS, 0, 0);
        mind_control.apply_aura = [auras::AURA_MOD_POSSESS, 0, 0];
        let mut ignores = debuff(IGNORES_EVADE, auras::AURA_PERIODIC_DAMAGE, 0, 1);
        ignores.attributes_serverside = spells::SPELL_ATTR_SS_IGNORE_EVADE;
        let mut stays = debuff(STAYS_AFTER_COMBAT, auras::AURA_PERIODIC_DAMAGE, 0, 1);
        stays.attributes_ex = spells::SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT;
        let thrash = buff(THRASH, auras::AURA_MOD_INCREASE_SPEED, 0, 10);

        let mut fixture = TestMap::new().with_spells([
            corruption.clone(),
            enslave.clone(),
            mind_control.clone(),
            ignores.clone(),
            stays.clone(),
            thrash.clone(),
        ]);
        let caster = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|_| {});
        for spell in [&corruption, &ignores, &stays, &thrash] {
            apply_spell_auras(fixture.map(), caster, mob, spell, 0, spells::ALL_EFFECTS);
        }
        // Charm and possess go in as bare holders: their apply half hands the unit over to a
        // controller (a DB-backed path the offline fixture has no pool for), and what is under
        // test is the sweep's predicate, not the handover.
        for spell in [&enslave, &mind_control] {
            fixture.map().sim.aura.book.apply_passive(
                mob,
                spell,
                [(0, 0); 3],
                std::time::Instant::now(),
                None,
                None,
            );
        }
        let held = |fixture: &mut TestMap, spell: u32| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(mob)
                .iter()
                .any(|aura| aura.spell == spell)
        };
        assert!(
            held(&mut fixture, CORRUPTION),
            "the fixture applied them all"
        );

        // Act
        super::remove_all_auras_on_evade(fixture.map(), mob);

        // Assert
        assert!(
            !held(&mut fixture, CORRUPTION),
            "a plain combat debuff is swept"
        );
        assert!(
            held(&mut fixture, ENSLAVE_DEMON),
            "SPELL_AURA_MOD_CHARM survives the evade"
        );
        assert!(
            held(&mut fixture, MIND_CONTROL),
            "SPELL_AURA_MOD_POSSESS survives the evade"
        );
        assert!(
            held(&mut fixture, IGNORES_EVADE),
            "SPELL_ATTR_SS_IGNORE_EVADE survives the evade"
        );
        assert!(
            held(&mut fixture, STAYS_AFTER_COMBAT),
            "SPELL_ATTR_EX_AURA_STAYS_AFTER_COMBAT survives the evade"
        );
        assert!(
            held(&mut fixture, THRASH),
            "a hand-kept id (8876 Thrash) survives the evade"
        );
    }

    /// Amplify / Dampen Magic and Wound Poison ride each PERIODIC HEAL tick, not just direct heals
    /// — and they ride it on EVERY tick, so one that lands after the `HoT` still reaches its later
    /// ticks.
    ///
    /// `Aura::PeriodicTick`'s `PERIODIC_HEAL` arm runs the amount through
    /// `SpellHealingBonusTaken` (`SpellAuras.cpp:4720`), whose flat term is the aura-115 sum over the
    /// HOLDER masked by school (`Unit.cpp:7590-7599`). The port first folded only the caster's
    /// `MOD_HEALING_DONE` (135) and spirit into the periodic bake, then baked the taken step in at
    /// apply, where an Amplify Magic cast a second after the Renew never reached it.
    ///
    /// Every fixture field set below is load-bearing, and leaving any at its `test_zeroed()` default
    /// greens this vacuously: `school` 0 would miss the `misc = 126` magic mask, `dmg_class` 0 skips
    /// the whole fold, a zero `bonus_coefficient` makes `spell_power_delta` return 0 whatever the
    /// benefit is, and a zero-rolled aura is dropped by the `kind == 0` guard.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4720) over
    /// classic/src/game/Entities/Unit.cpp `Unit::SpellHealingBonusTaken` (:7543, :7590-7599)
    #[tokio::test]
    async fn a_healing_taken_aura_rides_each_periodic_heal_tick() {
        /// `SPELL_AURA_PERIODIC_HEAL`.
        const PERIODIC_HEAL: u32 = 8;
        /// `SPELL_AURA_MOD_HEALING` — the target-side flat term.
        const MOD_HEALING: u32 = 115;
        /// `SPELL_SCHOOL_MASK_HOLY`.
        const SCHOOL_HOLY: u8 = 2;
        /// Amplify Magic's own mask: the six magic schools.
        const MAGIC_MASK: i32 = 126;

        // A Renew-shaped HoT: holy, a real damage class, and a non-zero coefficient.
        let mut renew = spells::SpellTemplate::test_zeroed();
        renew.id = 6074;
        renew.school = SCHOOL_HOLY;
        renew.dmg_class = 1;
        renew.effect[0] = 6; // SPELL_EFFECT_APPLY_AURA
        renew.apply_aura[0] = PERIODIC_HEAL;
        renew.amplitude[0] = 1_000;
        renew.duration_index = DR_DURATION_INDEX;
        renew.spell_level = 20;
        renew.base_points[0] = 43;
        renew.base_dice[0] = 1;
        renew.bonus_coefficient[0] = 0.5;

        // Amplify Magic, worn by the TARGET: +200 healing taken across the magic schools.
        let mut amplify = spells::SpellTemplate::test_zeroed();
        amplify.id = 10_170;
        amplify.effect[0] = 6;
        amplify.apply_aura[0] = MOD_HEALING;
        amplify.misc_value[0] = MAGIC_MASK;

        let healed = |with_amplify: bool| {
            let mut fixture = diminishing_fixture([renew.clone(), amplify.clone()]);
            // Caster and holder are the same unit: `SpellHealingBonusTaken`'s flat term reads the
            // HOLDER's auras, and a self-cast keeps the fixture to the one thing under test.
            let caster = fixture.spawn_creature(|creature| {
                creature.max_health = 5_000;
                creature.health = 1_000;
            });
            let start = super::Instant::now();
            apply_spell_auras(
                fixture.map(),
                caster,
                caster,
                &renew,
                0,
                spells::ALL_EFFECTS,
            );
            // Amplify Magic lands AFTER the HoT.
            if with_amplify {
                fixture.map().sim.aura.book.apply_passive(
                    caster,
                    &amplify,
                    [(MOD_HEALING, 200), (0, 0), (0, 0)],
                    std::time::Instant::now(),
                    None,
                    None,
                );
            }
            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(1_500),
            );
            fixture
                .map()
                .sim
                .map
                .get(caster)
                .map_or(0, crate::entities::Entity::health)
                - 1_000
        };

        let bare = healed(false);
        let amplified = healed(true);
        assert_eq!(bare, 44, "the bare tick heals its roll");
        // 200 x 0.5 coefficient = +100 on the tick.
        assert_eq!(
            amplified - bare,
            100,
            "an Amplify Magic cast after the Renew rides its next tick"
        );
    }

    /// A damage-taken debuff that lands AFTER a `DoT` shapes the `DoT`'s later ticks: the holder's
    /// `SpellDamageBonusTaken` runs on every tick. A +50% shadow-taken debuff (five-stack Shadow
    /// Weaving shape, rounded to an exact float) on a 100-a-tick Shadow Word: Pain makes the next
    /// tick 150; the port froze the taken side at apply (100).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4553-4561)
    #[tokio::test]
    async fn a_damage_taken_debuff_after_a_dot_scales_its_later_ticks() {
        /// `SPELL_AURA_PERIODIC_DAMAGE`, `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN`.
        const PERIODIC_DAMAGE: u32 = 3;
        const MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
        /// `SPELL_SCHOOL_SHADOW`.
        const SCHOOL_SHADOW: u8 = 5;
        let mut pain = spells::SpellTemplate::test_zeroed();
        pain.id = 589;
        pain.school = SCHOOL_SHADOW;
        pain.dmg_class = 1;
        pain.effect[0] = 6;
        pain.apply_aura[0] = PERIODIC_DAMAGE;
        pain.amplitude[0] = 1_000;
        pain.duration_index = DR_DURATION_INDEX;
        pain.spell_level = 60;
        pain.base_points[0] = 99;
        pain.base_dice[0] = 1;
        let mut weaving = spells::SpellTemplate::test_zeroed();
        weaving.id = 15_258;
        weaving.effect[0] = 6;
        weaving.apply_aura[0] = MOD_DAMAGE_PERCENT_TAKEN;
        weaving.misc_value[0] = 1 << SCHOOL_SHADOW;
        let mut fixture = diminishing_fixture([pain.clone(), weaving.clone()]);
        let priest = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|creature| {
            creature.max_health = 5_000;
            creature.health = 5_000;
        });
        let start = super::Instant::now();
        apply_spell_auras(fixture.map(), priest, victim, &pain, 0, spells::ALL_EFFECTS);
        // Shadow Weaving lands after the DoT.
        fixture.map().sim.aura.book.apply_passive(
            victim,
            &weaving,
            [(MOD_DAMAGE_PERCENT_TAKEN, 50), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_500),
        );

        assert_eq!(
            fixture
                .map()
                .sim
                .map
                .get(victim)
                .map(crate::entities::Entity::health),
            Some(5_000 - 150),
            "100 x 1.5 on the tick after the debuff landed"
        );
    }

    /// Drain Life (`PERIODIC_LEECH`) takes the caster's spell power: the done step is folded into
    /// the leech amount at apply exactly as for a plain `DoT`. 50 base + 200 shadow damage × 0.5 =
    /// 150 a tick; the port gated the fold on aura kinds 3 and 8 and ticked for the bare 50.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicLeech` (:3252-3271)
    #[tokio::test]
    async fn drain_life_ticks_take_the_casters_spell_power() {
        /// `SPELL_AURA_PERIODIC_LEECH`, `SPELL_AURA_MOD_DAMAGE_DONE`.
        const PERIODIC_LEECH: u32 = 53;
        const MOD_DAMAGE_DONE: u32 = 13;
        const SCHOOL_SHADOW: u8 = 5;
        let mut drain = spells::SpellTemplate::test_zeroed();
        drain.id = 689;
        drain.school = SCHOOL_SHADOW;
        drain.dmg_class = 1;
        drain.effect[0] = 6;
        drain.apply_aura[0] = PERIODIC_LEECH;
        drain.amplitude[0] = 1_000;
        drain.duration_index = DR_DURATION_INDEX;
        drain.spell_level = 60;
        drain.base_points[0] = 49;
        drain.base_dice[0] = 1;
        drain.bonus_coefficient[0] = 0.5;
        let mut gear = spells::SpellTemplate::test_zeroed();
        gear.id = 90_401;
        gear.apply_aura[0] = MOD_DAMAGE_DONE;
        gear.misc_value[0] = 1 << SCHOOL_SHADOW;
        let mut fixture = diminishing_fixture([drain.clone(), gear.clone()]);
        let warlock = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|creature| {
            creature.max_health = 5_000;
            creature.health = 5_000;
        });
        fixture.map().sim.aura.book.apply_passive(
            warlock,
            &gear,
            [(MOD_DAMAGE_DONE, 200), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );
        let start = super::Instant::now();
        apply_spell_auras(
            fixture.map(),
            warlock,
            victim,
            &drain,
            0,
            spells::ALL_EFFECTS,
        );

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_500),
        );

        assert_eq!(
            fixture
                .map()
                .sim
                .map
                .get(victim)
                .map(crate::entities::Entity::health),
            Some(5_000 - 150),
            "50 + 200 x 0.5 per leech tick"
        );
    }

    /// A 100-a-tick `PERIODIC_DAMAGE` row of `dmg_class` / `school` with a 1 s amplitude.
    fn dot_row(id: u32, dmg_class: u8, school: u8) -> spells::SpellTemplate {
        const PERIODIC_DAMAGE: u32 = 3;
        let mut dot = spells::SpellTemplate::test_zeroed();
        dot.id = id;
        dot.school = school;
        dot.dmg_class = dmg_class;
        dot.effect[0] = 6;
        dot.apply_aura[0] = PERIODIC_DAMAGE;
        dot.amplitude[0] = 1_000;
        dot.duration_index = DR_DURATION_INDEX;
        dot.spell_level = 60;
        dot.base_points[0] = 99;
        dot.base_dice[0] = 1;
        dot
    }

    /// Lays `dot` from `caster` on a 5000-health creature carrying `victim_auras`, ticks once, and
    /// returns the damage the tick dealt.
    fn one_dot_tick(
        fixture: &mut TestMap,
        caster: ObjectGuid,
        dot: &spells::SpellTemplate,
        victim_auras: &[(spells::SpellTemplate, u32, u32)],
        applications: u32,
    ) -> u32 {
        let victim = fixture.spawn_creature(|creature| {
            creature.max_health = 5_000;
            creature.health = 5_000;
        });
        for (aura, kind, amount) in victim_auras {
            fixture.map().sim.aura.book.apply_passive(
                victim,
                aura,
                [(*kind, *amount), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
        }
        let start = super::Instant::now();
        for _ in 0..applications {
            apply_spell_auras(fixture.map(), caster, victim, dot, 0, spells::ALL_EFFECTS);
        }
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_500),
        );
        5_000
            - fixture
                .map()
                .sim
                .map
                .get(victim)
                .map_or(5_000, crate::entities::Entity::health)
    }

    /// A melee-class DOT takes the MELEE taken step on every tick: Rend (dmg class MELEE) on a
    /// victim under a +50% `MOD_MELEE_DAMAGE_TAKEN_PCT` ticks for 150, where the spell taken step
    /// the port ran for every DOT ignored that aura and ticked for 100.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4552-4561 —
    /// `MeleeDamageBonusTaken` for a non-magic DOT) → classic/src/game/Entities/Unit.cpp
    /// `Unit::MeleeDamageBonusTaken` (`SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT`)
    #[tokio::test]
    async fn a_melee_class_dot_tick_takes_the_melee_taken_percent() {
        /// `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT`.
        const MOD_MELEE_DAMAGE_TAKEN_PCT: u32 = 126;
        let rend = dot_row(772, spells::DAMAGE_CLASS_MELEE, 0);
        let mut exposed = spells::SpellTemplate::test_zeroed();
        exposed.id = 90_501;
        exposed.apply_aura[0] = MOD_MELEE_DAMAGE_TAKEN_PCT;
        let mut fixture = diminishing_fixture([rend.clone(), exposed.clone()]);
        let warrior = fixture.spawn_player(|_| {});

        let dealt = one_dot_tick(
            &mut fixture,
            warrior,
            &rend,
            &[(exposed, MOD_MELEE_DAMAGE_TAKEN_PCT, 50)],
            1,
        );

        assert_eq!(dealt, 150, "100 x 1.5 melee damage taken");
    }

    /// A damage-class-NONE bleed takes the melee taken step too (Deep Wounds' shape), while a
    /// class-NONE tick that is not a bleed stays on the spell step and ignores the melee-taken
    /// percent.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4552-4555 —
    /// `isNotBleed = GetEffectMechanic(...) != MECHANIC_BLEED`)
    #[tokio::test]
    async fn a_class_none_bleed_takes_the_melee_taken_step_and_a_non_bleed_does_not() {
        const MOD_MELEE_DAMAGE_TAKEN_PCT: u32 = 126;
        const MECHANIC_BLEED: u32 = 15;
        let mut bleed = dot_row(12_721, spells::DAMAGE_CLASS_NONE, 0);
        bleed.effect_mechanic[0] = MECHANIC_BLEED;
        let plain = dot_row(90_502, spells::DAMAGE_CLASS_NONE, 0);
        let mut exposed = spells::SpellTemplate::test_zeroed();
        exposed.id = 90_501;
        exposed.apply_aura[0] = MOD_MELEE_DAMAGE_TAKEN_PCT;
        let mut fixture = diminishing_fixture([bleed.clone(), plain.clone(), exposed.clone()]);
        let warrior = fixture.spawn_player(|_| {});
        let victim_auras = [(exposed, MOD_MELEE_DAMAGE_TAKEN_PCT, 50)];

        let bleed_tick = one_dot_tick(&mut fixture, warrior, &bleed, &victim_auras, 1);
        let plain_tick = one_dot_tick(&mut fixture, warrior, &plain, &victim_auras, 1);

        assert_eq!(bleed_tick, 150, "the bleed takes the melee-taken percent");
        assert_eq!(plain_tick, 100, "a non-bleed class-NONE tick does not");
    }

    /// A melee-class DOT takes the MELEE done step at apply: a weapon-restricted
    /// `MOD_DAMAGE_PERCENT_DONE` (+10% physical, two-handed swords only — Two-Handed Weapon
    /// Specialization's shape) counts for a Rend from a warrior wielding a two-handed sword. The
    /// spell done step the port ran skips every item-bound percent aura, so the tick stayed 100.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicDamage` (:3221-3231)
    /// → classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone` (:7497-7510, "used
    /// weapon fits aura requirements")
    #[tokio::test]
    async fn a_melee_class_dot_takes_a_weapon_restricted_done_percent() {
        /// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`.
        const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
        /// `ITEM_SUBCLASS_WEAPON_SWORD2`.
        const SWORD_2H: u8 = 8;
        let rend = dot_row(772, spells::DAMAGE_CLASS_MELEE, 0);
        let mut spec = spells::SpellTemplate::test_zeroed();
        spec.id = 12_163;
        spec.apply_aura[0] = MOD_DAMAGE_PERCENT_DONE;
        spec.misc_value[0] = 1; // SPELL_SCHOOL_MASK_NORMAL
        spec.equipped_item_class = 2; // ITEM_CLASS_WEAPON
        spec.equipped_item_subclass_mask = 1 << SWORD_2H;
        let mut fixture = diminishing_fixture([rend.clone(), spec.clone()]);
        let warrior = fixture.spawn_player(|player| {
            let mut sword = crate::entities::OwnedItem::test_dummy(1);
            sword.bag = crate::inventory::BUILTIN_BAG;
            sword.slot = 15; // EQUIPMENT_SLOT_MAINHAND
            sword.item_class = 2;
            sword.item_subclass = SWORD_2H;
            player.items.push(sword);
        });
        fixture.map().sim.aura.book.apply_passive(
            warrior,
            &spec,
            [(MOD_DAMAGE_PERCENT_DONE, 10), (0, 0), (0, 0)],
            std::time::Instant::now(),
            None,
            None,
        );

        let dealt = one_dot_tick(&mut fixture, warrior, &rend, &[], 1);

        assert_eq!(
            dealt, 110,
            "100 x 1.10 from the fitting weapon specialization"
        );
    }

    /// The per-tick taken step counts its flat term once per stack: a three-stack shadow DOT
    /// (100 a stack) under a +100 shadow `MOD_DAMAGE_TAKEN` at a 0.5 coefficient ticks for
    /// `300 + 50 × 3 = 450`. The port added the flat once (350).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4556,
    /// `GetStackAmount()`) → classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusTaken`
    /// (`(pdamage + TakenTotal * int32(stack)) * TakenTotalMod`)
    #[tokio::test]
    async fn a_stacked_dots_taken_flat_counts_once_per_stack() {
        /// `SPELL_AURA_MOD_DAMAGE_TAKEN`.
        const MOD_DAMAGE_TAKEN: u32 = 14;
        const SCHOOL_SHADOW: u8 = 5;
        let mut dot = dot_row(90_503, spells::DAMAGE_CLASS_MAGIC, SCHOOL_SHADOW);
        dot.stack_amount = 3;
        dot.bonus_coefficient[0] = 0.5;
        let mut vulnerable = spells::SpellTemplate::test_zeroed();
        vulnerable.id = 90_504;
        vulnerable.apply_aura[0] = MOD_DAMAGE_TAKEN;
        vulnerable.misc_value[0] = 1 << SCHOOL_SHADOW;
        let mut fixture = diminishing_fixture([dot.clone(), vulnerable.clone()]);
        let caster = fixture.spawn_creature(|_| {});

        let dealt = one_dot_tick(
            &mut fixture,
            caster,
            &dot,
            &[(vulnerable, MOD_DAMAGE_TAKEN, 100)],
            3,
        );

        assert_eq!(dealt, 450, "3 x 100 + 3 x (100 x 0.5)");
    }

    /// A leech's heal-back runs the beneficiary's FULL healing-taken step — the flat `MOD_HEALING`
    /// (+100 shadow at a 0.5 coefficient: +50) as well as the percent — and folds the caster's
    /// `SPELLMOD_ALL_EFFECTS` into the dealt damage first (+50%: 100 → 150). The port applied only
    /// the percent.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (:4674-4680)
    #[tokio::test]
    async fn a_leech_heal_back_takes_the_flat_healing_and_the_all_effects_spellmod() {
        /// `SPELL_AURA_PERIODIC_LEECH`, `SPELL_AURA_MOD_HEALING`, `SPELL_AURA_ADD_PCT_MODIFIER`.
        const PERIODIC_LEECH: u32 = 53;
        const MOD_HEALING: u32 = 115;
        const ADD_PCT_MODIFIER: u32 = 108;
        const SCHOOL_SHADOW: u8 = 5;
        const WARLOCK_FAMILY: u32 = 5;
        let mut drain = spells::SpellTemplate::test_zeroed();
        drain.id = 689;
        drain.school = SCHOOL_SHADOW;
        drain.dmg_class = 1;
        drain.family_name = WARLOCK_FAMILY;
        drain.family_flags = 0x1;
        drain.effect[0] = 6;
        drain.apply_aura[0] = PERIODIC_LEECH;
        drain.amplitude[0] = 1_000;
        drain.duration_index = DR_DURATION_INDEX;
        drain.spell_level = 60;
        drain.base_points[0] = 99;
        drain.base_dice[0] = 1;
        drain.bonus_coefficient[0] = 0.5;
        let mut amplify = spells::SpellTemplate::test_zeroed();
        amplify.id = 90_505;
        amplify.apply_aura[0] = MOD_HEALING;
        amplify.misc_value[0] = 1 << SCHOOL_SHADOW;
        let mut all_effects = spells::SpellTemplate::test_zeroed();
        all_effects.id = 90_506;
        all_effects.family_name = WARLOCK_FAMILY;
        all_effects.effect[0] = 6;
        all_effects.apply_aura[0] = ADD_PCT_MODIFIER;
        all_effects.misc_value[0] = spells::SPELLMOD_ALL_EFFECTS.cast_signed();
        all_effects.item_type[0] = 0x1;
        let healed_by_a_tick = |with_spellmod: bool| {
            let mut fixture =
                diminishing_fixture([drain.clone(), amplify.clone(), all_effects.clone()]);
            let warlock = fixture.spawn_player(|player| {
                player.max_health = 5_000;
                player.health = 1_000;
            });
            fixture.map().sim.aura.book.apply_passive(
                warlock,
                &amplify,
                [(MOD_HEALING, 100), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
            let victim = fixture.spawn_creature(|creature| {
                creature.max_health = 5_000;
                creature.health = 5_000;
            });
            let start = super::Instant::now();
            apply_spell_auras(
                fixture.map(),
                warlock,
                victim,
                &drain,
                0,
                spells::ALL_EFFECTS,
            );
            // The spellmod lands after the drain, so it shapes the heal-back, not the rolled tick.
            if with_spellmod {
                fixture.map().sim.aura.book.apply_passive(
                    warlock,
                    &all_effects,
                    [(ADD_PCT_MODIFIER, 50), (0, 0), (0, 0)],
                    std::time::Instant::now(),
                    None,
                    None,
                );
            }
            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(1_500),
            );
            fixture
                .map()
                .sim
                .map
                .get(warlock)
                .map_or(0, crate::entities::Entity::health)
                - 1_000
        };

        assert_eq!(healed_by_a_tick(false), 150, "100 dealt + 100 x 0.5 flat");
        assert_eq!(
            healed_by_a_tick(true),
            200,
            "100 x 150% dealt + 100 x 0.5 flat"
        );
    }

    /// Clearing a unit's whole aura book (a despawn here) drops the per-unit aura bookkeeping with
    /// it: the health-ratio keepers it held and the area-aura copies it held. A despawned unit gets
    /// no later refresh or beat of its own, so the port left both behind.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveAllAuras` (the holders and their
    /// `AreaAura` instances go together)
    #[tokio::test]
    async fn clearing_a_units_auras_drops_its_keepers_and_area_copies() {
        let mut fixture = diminishing_fixture([]);
        let caster = fixture.spawn_player(|_| {});
        let bear = fixture.spawn_creature(|_| {});
        let map = fixture.map();
        map.sim
            .aura
            .health_keepers
            .insert(bear, vec![(1_178, super::HealthKeep::Percent)]);
        map.sim
            .aura
            .party_area_copies
            .insert((bear, caster, 10_293), 10_293);
        map.sim
            .aura
            .pet_area_copies
            .insert((bear, caster, 23_785), 23_785);
        map.sim.aura.party_area_sources.insert((bear, 10_293));
        // A copy the bear CAST onto someone else stays tracked: the beat strips it.
        map.sim
            .aura
            .party_area_copies
            .insert((caster, bear, 10_293), 10_293);

        map.despawn_creature(bear, super::Instant::now());

        let state = &fixture.map().sim.aura;
        assert!(!state.health_keepers.contains_key(&bear));
        assert!(
            !state
                .party_area_copies
                .contains_key(&(bear, caster, 10_293))
        );
        assert!(!state.pet_area_copies.contains_key(&(bear, caster, 23_785)));
        assert!(!state.party_area_sources.contains(&(bear, 10_293)));
        assert!(
            state
                .party_area_copies
                .contains_key(&(caster, bear, 10_293)),
            "the copy the bear cast is left for the beat to strip"
        );
    }

    /// Health Funnel's shape: a `POWER_HEALTH` spell with `manaPerSecond` 52 and
    /// `SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS`, its aura 88 held by the casting warlock.
    fn health_funnel() -> spells::SpellTemplate {
        /// `SPELL_AURA_MOD_HEALTH_REGEN_PERCENT`.
        const MOD_HEALTH_REGEN_PERCENT: u32 = 88;
        let mut funnel = spells::SpellTemplate::test_zeroed();
        funnel.id = 11_695;
        funnel.power_type = spells::POWER_HEALTH;
        funnel.mana_per_second = 52;
        funnel.attributes_ex2 = 0x808;
        funnel.effect[0] = 6;
        funnel.apply_aura[0] = MOD_HEALTH_REGEN_PERCENT;
        funnel.duration_index = DR_DURATION_INDEX;
        funnel
    }

    /// The caster's own holder pays `manaPerSecond` from its health every second; one the caster
    /// laid on ANOTHER unit pays nothing under `NO_TARGET_PER_SECOND_COSTS`. The port never loaded
    /// the column, so a warlock funnelled 153 HP/s into the pet for free.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::Update` (:5683-5712)
    #[tokio::test]
    async fn a_health_funnel_holder_pays_its_health_every_second() {
        let funnel = health_funnel();
        let mut fixture = diminishing_fixture([funnel.clone()]);
        let warlock = fixture.spawn_creature(|creature| {
            creature.max_health = 3_000;
            creature.health = 3_000;
        });
        let pet = fixture.spawn_creature(|creature| {
            creature.max_health = 3_000;
            creature.health = 3_000;
        });
        let start = super::Instant::now();
        apply_spell_auras(
            fixture.map(),
            warlock,
            warlock,
            &funnel,
            0,
            spells::ALL_EFFECTS,
        );
        apply_spell_auras(fixture.map(), warlock, pet, &funnel, 0, spells::ALL_EFFECTS);

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(2_200),
        );

        let health = |fixture: &mut TestMap, unit| {
            fixture
                .map()
                .sim
                .map
                .get(unit)
                .map(crate::entities::Entity::health)
        };
        assert_eq!(
            health(&mut fixture, warlock),
            Some(3_000 - 2 * 52),
            "two seconds of upkeep from the caster's own holder"
        );
        assert_eq!(
            health(&mut fixture, pet),
            Some(3_000),
            "the target's holder is exempt"
        );
    }

    /// A holder that cannot afford the next second of health loses the aura instead of paying.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::Update`
    /// (`if (GetTarget()->GetHealth() <= (uint32)manaPerSecond) RemoveAurasDueToSpell(...)`)
    #[tokio::test]
    async fn a_health_funnel_ends_when_the_caster_cannot_pay() {
        let funnel = health_funnel();
        let mut fixture = diminishing_fixture([funnel.clone()]);
        let warlock = fixture.spawn_creature(|creature| {
            creature.max_health = 3_000;
            creature.health = 52;
        });
        let start = super::Instant::now();
        apply_spell_auras(
            fixture.map(),
            warlock,
            warlock,
            &funnel,
            0,
            spells::ALL_EFFECTS,
        );

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );

        assert_eq!(
            fixture
                .map()
                .sim
                .map
                .get(warlock)
                .map(crate::entities::Entity::health),
            Some(52),
            "the unaffordable second is not paid"
        );
        assert!(
            !fixture
                .map()
                .sim
                .aura
                .book
                .of(warlock)
                .iter()
                .any(|aura| aura.spell == funnel.id),
            "the aura is cancelled instead"
        );
    }

    /// The unaffordable second also `FinishSpell(CURRENT_GENERIC_SPELL)`s a cast still on its bar:
    /// `Spell::finish(true)` without the cast ever landing, which still runs the finish tail — a
    /// spell flagged `CANCELS_AUTO_ATTACK_COMBAT` stops the caster's auto-attack. The port dropped
    /// the pending cast and skipped the tail.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::Update` (:5700-5704) →
    /// classic/src/game/Entities/Unit.cpp `Unit::FinishSpell` → classic/src/game/Spells/Spell.cpp
    /// `Spell::finish` (`SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` → `AttackStop`)
    #[tokio::test]
    async fn a_health_funnel_that_cannot_pay_finishes_the_cast_on_the_bar() {
        /// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT`.
        const CANCELS_AUTO_ATTACK_COMBAT: u32 = 0x0010_0000;
        let funnel = health_funnel();
        let mut stop_swinging = spells::SpellTemplate::test_zeroed();
        stop_swinging.id = 90_510;
        stop_swinging.attributes = CANCELS_AUTO_ATTACK_COMBAT;
        let mut fixture = diminishing_fixture([funnel.clone(), stop_swinging.clone()]);
        let warlock = fixture.spawn_creature(|creature| {
            creature.max_health = 3_000;
            creature.health = 52;
        });
        let victim = fixture.spawn_creature(|creature| creature.faction = 14);
        let start = super::Instant::now();
        fixture.map().begin_attack(warlock, victim, start);
        assert!(fixture.map().sim.melee.state.contains_key(&warlock));
        fixture.map().sim.cast.pending.insert(
            warlock,
            crate::world::cast_state::PendingCast {
                spell: stop_swinging.id,
                target: victim,
                cost: 0,
                complete_at: start + std::time::Duration::from_secs(5),
                item: None,
                item_target: None,
                pushbacks: 0,
                cast_ms: 5_000,
                dest: None,
                source: None,
                target_mask: 0,
                channel_only: false,
                pet_cast: false,
                do_not_proc: false,
                hide_in_combat_log: false,
                ignore_hit: false,
                ignore_costs: false,
                ignore_cooldowns: false,
                triggered_by: None,
            },
        );
        apply_spell_auras(
            fixture.map(),
            warlock,
            warlock,
            &funnel,
            0,
            spells::ALL_EFFECTS,
        );

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );

        assert!(!fixture.map().sim.cast.pending.contains_key(&warlock));
        assert!(
            !fixture.map().sim.melee.state.contains_key(&warlock),
            "the finished cast's tail stopped the auto-attack"
        );
    }

    /// When a holder goes, the auras of the spells its effects trigger go too if those last forever:
    /// Talisman of Ascendance's 20 s use (28200, a proc aura triggering 28204) takes its permanent
    /// Ascendance stacks with it. A trigger with a real duration is left to run out on its own.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::CleanupTriggeredSpells`
    /// (:5395-5421)
    #[tokio::test]
    async fn removing_a_trinket_aura_strips_its_permanent_triggered_stacks() {
        /// `SPELL_AURA_PROC_TRIGGER_SPELL`, `SPELL_AURA_MOD_DAMAGE_DONE`.
        const PROC_TRIGGER_SPELL: u32 = 42;
        const MOD_DAMAGE_DONE: u32 = 13;
        /// `SpellDuration.dbc` row 21: infinite.
        const INFINITE: u32 = 21;
        let mut talisman = spells::SpellTemplate::test_zeroed();
        talisman.id = 28_200;
        talisman.effect[0] = 6;
        talisman.apply_aura[0] = PROC_TRIGGER_SPELL;
        talisman.effect_trigger_spell[0] = 28_204;
        talisman.duration_index = DR_DURATION_INDEX;
        let mut ascendance = spells::SpellTemplate::test_zeroed();
        ascendance.id = 28_204;
        ascendance.effect[0] = 6;
        ascendance.apply_aura[0] = MOD_DAMAGE_DONE;
        ascendance.base_points[0] = 39;
        ascendance.base_dice[0] = 1;
        ascendance.duration_index = INFINITE;
        // The control: the same shape whose trigger has a finite duration.
        let mut finite_parent = talisman.clone();
        finite_parent.id = 90_410;
        finite_parent.effect_trigger_spell[0] = 90_411;
        let mut finite_trigger = ascendance.clone();
        finite_trigger.id = 90_411;
        finite_trigger.duration_index = DR_DURATION_INDEX;
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| {
                for (index, duration) in [(DR_DURATION_INDEX, 20_000_i32), (INFINITE, -1)] {
                    dbc.spell_durations.rows.push(
                        wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                            id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                                index,
                            ),
                            duration,
                            duration_per_level: 0,
                            max_duration: duration,
                        },
                    );
                }
            })
            .with_spells([
                talisman.clone(),
                ascendance.clone(),
                finite_parent.clone(),
                finite_trigger.clone(),
            ]);
        let mage = fixture.spawn_creature(|_| {});
        for spell in [&talisman, &ascendance, &finite_parent, &finite_trigger] {
            apply_spell_auras(fixture.map(), mage, mage, spell, 0, spells::ALL_EFFECTS);
        }

        super::remove_aura(fixture.map(), mage, talisman.id);
        super::remove_aura(fixture.map(), mage, finite_parent.id);

        let held = |fixture: &mut TestMap, spell: u32| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(mage)
                .iter()
                .any(|aura| aura.spell == spell)
        };
        assert!(
            !held(&mut fixture, ascendance.id),
            "the permanent Ascendance stacks leave with the talisman"
        );
        assert!(
            held(&mut fixture, finite_trigger.id),
            "a trigger with a real duration is left alone"
        );
    }

    /// Anger Management (12296: aura 85, misc 1 = rage, 15) ticks for `15 * 3 / 5 = 9` rage units,
    /// and only while the warrior is in combat. The port added the full 15 on every tick, in or out
    /// of a fight, so an idle warrior kept generating rage.
    ///
    /// The cadence is `HandleModPowerRegen`'s: the FIRST tick lands 5 s after the aura applies
    /// (`m_periodicTimer = 5000`), every later one on the 3 s period a rage holder gets. The port
    /// armed the first tick at one period (3 s).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick`
    /// (`SPELL_AURA_MOD_POWER_REGEN`: `if (powerType == POWER_RAGE && target->IsInCombat())
    /// target->ModifyPower(powerType, m_modifier.m_amount * 3 / 5)`) / `Aura::HandleModPowerRegen`
    /// (:3626-3647)
    #[tokio::test]
    async fn anger_management_ticks_three_fifths_and_only_in_combat() {
        /// `SPELL_AURA_MOD_POWER_REGEN`.
        const MOD_POWER_REGEN: u32 = 85;
        /// `SPELL_ATTR_PASSIVE`.
        const SPELL_ATTR_PASSIVE: u32 = 0x40;
        const CLASS_WARRIOR: u8 = 1;
        let mut anger = spells::SpellTemplate::test_zeroed();
        anger.id = 12_296;
        anger.attributes = SPELL_ATTR_PASSIVE;
        anger.effect[0] = 6;
        anger.apply_aura[0] = MOD_POWER_REGEN;
        anger.misc_value[0] = 1;
        anger.base_points[0] = 14;
        anger.base_dice[0] = 1;
        let rage_at = |in_combat: bool, after_ms: &[u64]| -> Vec<u32> {
            let mut fixture = TestMap::new().with_spells([anger.clone()]);
            let warrior = fixture.spawn_player(|player| {
                player.class = CLASS_WARRIOR;
                player.max_power = 1_000;
                player.power = 0;
            });
            let start = super::Instant::now();
            if in_combat {
                fixture
                    .map()
                    .sim
                    .player_combat_until
                    .insert(warrior, start + std::time::Duration::from_secs(60));
            }
            super::add_aura(fixture.map(), warrior, anger.id);
            after_ms
                .iter()
                .map(|&ms| {
                    super::process_auras(
                        fixture.map(),
                        start + std::time::Duration::from_millis(ms),
                    );
                    match fixture.map().sim.map.get(warrior) {
                        Some(crate::entities::Entity::Player(player)) => player.power,
                        _ => u32::MAX,
                    }
                })
                .collect()
        };

        assert_eq!(
            rage_at(true, &[3_100, 5_100, 8_200]),
            vec![0, 9, 18],
            "first tick at 5 s, then every 3 s, 15 * 3 / 5 each in combat"
        );
        assert_eq!(
            rage_at(false, &[5_100, 8_200]),
            vec![0, 0],
            "nothing out of combat"
        );
    }

    /// Bear Form's passive (1178: +600 max health) keeps the druid's health PERCENT both ways: half
    /// health at 3000 is 1800 of 3600 in bear and 1500 of 3000 again on leaving it. The port kept the
    /// absolute 1500 (42%) going in.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
    /// (`case 1178: case 9635:` — `SetHealthPercent(pct)` around the stat change)
    #[tokio::test]
    async fn bear_form_keeps_the_health_percent_both_ways() {
        /// `SPELL_AURA_MOD_INCREASE_HEALTH`, `SPELL_ATTR_PASSIVE`.
        const MOD_INCREASE_HEALTH: u32 = 34;
        const SPELL_ATTR_PASSIVE: u32 = 0x40;
        let mut bear = spells::SpellTemplate::test_zeroed();
        bear.id = 1178;
        bear.attributes = SPELL_ATTR_PASSIVE;
        bear.effect[0] = 6;
        bear.apply_aura[0] = MOD_INCREASE_HEALTH;
        bear.base_points[0] = 599;
        bear.base_dice[0] = 1;
        let mut fixture = TestMap::new().with_spells([bear.clone()]);
        let druid = fixture.spawn_player(|player| {
            player.class = 11;
            player.base_health = 3_000;
            player.stats.stamina = 0;
        });
        super::refresh_aura_modifiers(fixture.map(), druid);
        let vitals = |fixture: &mut TestMap| match fixture.map().sim.map.get(druid) {
            Some(crate::entities::Entity::Player(player)) => (player.health, player.max_health),
            _ => (0, 0),
        };
        assert_eq!(vitals(&mut fixture).1, 3_000, "the fixture's max health");
        if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(druid)
        {
            player.health = 1_500;
        }

        apply_spell_auras(fixture.map(), druid, druid, &bear, 0, spells::ALL_EFFECTS);
        let in_bear = vitals(&mut fixture);
        super::remove_aura(fixture.map(), druid, bear.id);
        let out_of_bear = vitals(&mut fixture);

        assert_eq!(in_bear, (1_800, 3_600), "50% of the bear maximum");
        assert_eq!(out_of_bear, (1_500, 3_000), "50% again after leaving bear");
    }

    /// Two `MOD_INCREASE_HEALTH_PERCENT` auras on a player multiply, as every `TOTAL_PCT` slot
    /// does: +10% and +20% on a 1000-health base make 1320, not the 1300 the port's summed percent
    /// gave. The creature path already multiplied.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealthPercent`
    /// (`HandleStatModifier(UNIT_MOD_HEALTH, TOTAL_PCT, …)`) → classic/src/game/Entities/StatSystem.cpp
    /// `Player::UpdateMaxHealth` (`value *= GetModifierValue(unitMod, TOTAL_PCT)`)
    #[tokio::test]
    async fn stacked_max_health_percent_auras_multiply_on_a_player() {
        /// `SPELL_AURA_MOD_INCREASE_HEALTH_PERCENT`.
        const MOD_INCREASE_HEALTH_PERCENT: u32 = 133;
        let mut ten = spells::SpellTemplate::test_zeroed();
        ten.id = 90_430;
        ten.apply_aura[0] = MOD_INCREASE_HEALTH_PERCENT;
        let twenty = spells::SpellTemplate {
            id: 90_431,
            ..ten.clone()
        };
        let mut fixture = TestMap::new().with_spells([ten.clone(), twenty.clone()]);
        let warrior = fixture.spawn_player(|player| {
            player.base_health = 1_000;
            player.stats.stamina = 0;
        });
        for (spell, amount) in [(&ten, 10), (&twenty, 20)] {
            fixture.map().sim.aura.book.apply_passive(
                warrior,
                spell,
                [(MOD_INCREASE_HEALTH_PERCENT, amount), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
        }

        super::refresh_aura_modifiers(fixture.map(), warrior);

        let max_health = match fixture.map().sim.map.get(warrior) {
            Some(crate::entities::Entity::Player(player)) => player.max_health,
            _ => 0,
        };
        assert_eq!(max_health, 1_320, "1000 x 1.1 x 1.2");
    }

    /// A fixture for the periodic-dummy tests: `SpellDuration.dbc` row 21 is permanent (`-1`) and
    /// `SpellRadius.dbc` row 12 reaches 100 yards, the two rows Separation Anxiety names.
    fn periodic_dummy_fixture(spells: impl IntoIterator<Item = spells::SpellTemplate>) -> TestMap {
        TestMap::new()
            .with_dbc(|dbc| {
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(21),
                        duration: -1,
                        duration_per_level: 0,
                        max_duration: -1,
                    },
                );
                dbc.push_spell_radius(12, 100.0);
            })
            .with_spells(spells)
    }

    /// Separation Anxiety's live rows: 23487 (Garr) / 21094 (Majordomo) are a zero-amplitude
    /// `SPELL_AURA_DUMMY` on the boss's adds within radius 12, and 23492 / 21095 the self-cast
    /// enrage (`MOD_DAMAGE_PERCENT_DONE`) a stray add gains.
    fn separation_anxiety_spells(anxiety: u32, enrage: u32) -> [spells::SpellTemplate; 2] {
        /// `SPELL_AURA_DUMMY`, `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`, `TARGET_UNIT_CASTER`.
        const DUMMY: u32 = 4;
        const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
        const TARGET_UNIT_CASTER: u32 = 1;
        let mut aura = spells::SpellTemplate::test_zeroed();
        aura.id = anxiety;
        aura.effect[0] = 6;
        aura.apply_aura[0] = DUMMY;
        aura.radius_index[0] = 12;
        aura.duration_index = 21;
        let mut rage = spells::SpellTemplate::test_zeroed();
        rage.id = enrage;
        rage.effect[0] = 6;
        rage.apply_aura[0] = MOD_DAMAGE_PERCENT_DONE;
        rage.misc_value[0] = 1;
        rage.base_points[0] = 299;
        rage.implicit_target_a[0] = TARGET_UNIT_CASTER;
        rage.duration_index = 21;
        [aura, rage]
    }

    /// Separation Anxiety ticks every 5 s although its DBC amplitude is 0, and each tick enrages
    /// an add that has strayed beyond the radius from its living boss (Garr's 23487 -> 23492,
    /// Majordomo's 21094 -> 21095). An add inside the radius is left alone.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 21094: case
    /// 23487:` — `m_isPeriodic`, 5 s) and `Aura::PeriodicDummyTick` (the same arms)
    #[tokio::test]
    async fn separation_anxiety_enrages_an_add_that_strays_from_its_boss() {
        for (anxiety, enrage) in [(23_487_u32, 23_492_u32), (21_094, 21_095)] {
            let [aura, rage] = separation_anxiety_spells(anxiety, enrage);
            let mut fixture = periodic_dummy_fixture([aura.clone(), rage]);
            let boss = fixture.spawn_creature(|_| {});
            let near = fixture.spawn_creature(|creature| creature.position.x += 20.0);
            let far = fixture.spawn_creature(|creature| creature.position.x += 150.0);
            let start = super::Instant::now();
            for add in [near, far] {
                apply_spell_auras(fixture.map(), boss, add, &aura, 0, spells::ALL_EFFECTS);
            }
            let enraged = |fixture: &mut TestMap, add| {
                fixture
                    .map()
                    .sim
                    .aura
                    .book
                    .of(add)
                    .iter()
                    .any(|held| held.spell == enrage)
            };

            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(4_000),
            );
            assert!(!enraged(&mut fixture, far), "{anxiety}: no tick before 5 s");

            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(5_100),
            );
            assert!(
                enraged(&mut fixture, far),
                "{anxiety}: the stray add enrages"
            );
            assert!(
                !enraged(&mut fixture, near),
                "{anxiety}: the add at heel does not"
            );
        }
    }

    /// A dead boss no longer enrages his strays: the tick's `caster->IsAlive()` gate.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicDummyTick` (`case 23487`)
    #[tokio::test]
    async fn separation_anxiety_is_silent_once_the_boss_is_dead() {
        let [aura, rage] = separation_anxiety_spells(23_487, 23_492);
        let mut fixture = periodic_dummy_fixture([aura.clone(), rage]);
        let boss = fixture.spawn_creature(|_| {});
        let far = fixture.spawn_creature(|creature| creature.position.x += 150.0);
        let start = super::Instant::now();
        apply_spell_auras(fixture.map(), boss, far, &aura, 0, spells::ALL_EFFECTS);
        if let Some(crate::entities::Entity::Creature(creature)) =
            fixture.map().sim.map.get_mut(boss)
        {
            creature.health = 0;
        }

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(5_100),
        );

        assert!(
            !fixture
                .map()
                .sim
                .aura
                .book
                .of(far)
                .iter()
                .any(|held| held.spell == 23_492)
        );
    }

    /// Haunting Spirits (7057) is forced onto a 30 s period, and a third of its ticks cast the spell
    /// its amount names on the holder.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 7057`) and
    /// `Aura::PeriodicDummyTick` (`case 7057: if (roll_chance_i(33)) CastSpell(target, m_amount)`)
    #[tokio::test]
    async fn haunting_spirits_ticks_every_thirty_seconds_and_sometimes_haunts() {
        /// `SPELL_AURA_DUMMY`, `SPELL_AURA_MOD_STUN`, `TARGET_UNIT_CASTER`.
        const DUMMY: u32 = 4;
        const MOD_STUN: u32 = 12;
        const TARGET_UNIT_CASTER: u32 = 1;
        const HAUNTING_SPIRITS: u32 = 7057;
        const HAUNT: u32 = 90_057;
        let mut curse = spells::SpellTemplate::test_zeroed();
        curse.id = HAUNTING_SPIRITS;
        curse.effect[0] = 6;
        curse.apply_aura[0] = DUMMY;
        curse.base_points[0] = i32::try_from(HAUNT).expect("fits") - 1;
        curse.base_dice[0] = 1;
        curse.duration_index = 21;
        let mut haunt = spells::SpellTemplate::test_zeroed();
        haunt.id = HAUNT;
        haunt.effect[0] = 6;
        haunt.apply_aura[0] = MOD_STUN;
        haunt.implicit_target_a[0] = TARGET_UNIT_CASTER;
        haunt.duration_index = 21;
        let mut fixture = periodic_dummy_fixture([curse.clone(), haunt]);
        let caster = fixture.spawn_creature(|_| {});
        let start = super::Instant::now();
        let mut haunted = 0;
        for _ in 0..60 {
            let victim = fixture.spawn_player(|_| {});
            apply_spell_auras(
                fixture.map(),
                caster,
                victim,
                &curse,
                0,
                spells::ALL_EFFECTS,
            );
            let interval = fixture
                .map()
                .sim
                .aura
                .book
                .of(victim)
                .iter()
                .find(|held| held.spell == HAUNTING_SPIRITS)
                .and_then(|held| held.periodic.first().map(|entry| entry.3));
            assert_eq!(interval, Some(std::time::Duration::from_secs(30)));
            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(30_100),
            );
            haunted += usize::from(
                fixture
                    .map()
                    .sim
                    .aura
                    .book
                    .of(victim)
                    .iter()
                    .any(|held| held.spell == HAUNT),
            );
        }
        assert!(
            (1..60).contains(&haunted),
            "33% of the ticks haunt ({haunted}/60)"
        );
    }

    /// Curse of the Bleakheart (6946) is forced onto a 5 s period, and one tick in twenty has the
    /// HOLDER cast its corruption (6945) on itself as a custom spell whose effect-1 base points are
    /// the curse's own effect-1 value — zero on the live row, so the 6945 school damage rolls
    /// `0 - baseDice + irand(baseDice, dieSides)` (0..=24), not its template 8..=32. The dice still
    /// roll on top of a custom seed.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (`case 6946: periodictime =
    /// 5 * IN_MILLISECONDS`) and `Aura::PeriodicDummyTick` (`case 6946: if (roll_chance_i(5))
    /// target->CastCustomSpell(nullptr, 6945, nullptr, &damageValue, …)`), over
    /// classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue`
    #[tokio::test]
    async fn curse_of_the_bleakheart_self_casts_its_corruption_with_the_curse_effect_one_value() {
        /// `SPELL_AURA_DUMMY`, `SPELL_AURA_MOD_STUN`, `TARGET_UNIT_CASTER`,
        /// `SPELL_EFFECT_SCHOOL_DAMAGE`, `SPELL_EFFECT_APPLY_AURA`.
        const DUMMY: u32 = 4;
        const MOD_STUN: u32 = 12;
        const TARGET_UNIT_CASTER: u32 = 1;
        const SCHOOL_DAMAGE: i32 = 2;
        const APPLY_AURA: i32 = 6;
        const BLEAKHEART: u32 = 6946;
        const CORRUPTION: u32 = 6945;
        let mut curse = spells::SpellTemplate::test_zeroed();
        curse.id = BLEAKHEART;
        curse.effect[0] = APPLY_AURA;
        curse.apply_aura[0] = DUMMY;
        curse.duration_index = 21;
        // The proc's template damage is far above what the custom seed lets through, so a cast
        // that ignored the seed is caught.
        let mut proc = spells::SpellTemplate::test_zeroed();
        proc.id = CORRUPTION;
        proc.effect[0] = APPLY_AURA;
        proc.apply_aura[0] = MOD_STUN;
        proc.implicit_target_a[0] = TARGET_UNIT_CASTER;
        proc.base_points[0] = -1;
        proc.base_dice[0] = 1;
        proc.die_sides[0] = 1;
        proc.effect[1] = SCHOOL_DAMAGE;
        proc.implicit_target_a[1] = TARGET_UNIT_CASTER;
        proc.base_points[1] = 1_000;
        proc.base_dice[1] = 1;
        proc.die_sides[1] = 25;
        proc.duration_index = 21;
        let mut fixture = periodic_dummy_fixture([curse.clone(), proc]);
        let caster = fixture.spawn_creature(|_| {});
        let mut procs = 0;
        let mut largest_hit = 0;
        for _ in 0..300 {
            let victim = fixture.spawn_player(|player| {
                player.max_health = 50_000;
                player.health = 50_000;
            });
            // Each holder's own clock: the 5 s tick is due 5 s after ITS application.
            let applied = super::Instant::now();
            apply_spell_auras(
                fixture.map(),
                caster,
                victim,
                &curse,
                0,
                spells::ALL_EFFECTS,
            );
            let interval = fixture
                .map()
                .sim
                .aura
                .book
                .of(victim)
                .iter()
                .find(|held| held.spell == BLEAKHEART)
                .and_then(|held| held.periodic.first().map(|entry| entry.3));
            assert_eq!(interval, Some(std::time::Duration::from_secs(5)));
            super::process_auras(
                fixture.map(),
                applied + std::time::Duration::from_millis(5_100),
            );
            let Some(proc_caster) = fixture
                .map()
                .sim
                .aura
                .book
                .of(victim)
                .iter()
                .find(|held| held.spell == CORRUPTION)
                .map(|held| held.caster)
            else {
                continue;
            };
            procs += 1;
            assert_eq!(
                proc_caster, victim,
                "the holder casts the corruption itself"
            );
            let health = match fixture.map().sim.map.get(victim) {
                Some(crate::entities::Entity::Player(player)) => player.health,
                _ => panic!("the victim is a player"),
            };
            let lost = 50_000 - health;
            assert!(lost <= 24, "custom bp1 = 0 rolls 0..=24, lost {lost}");
            largest_hit = largest_hit.max(lost);
        }
        assert!(
            (1..300).contains(&procs),
            "5% of the ticks corrupt ({procs}/300)"
        );
        assert!(largest_hit > 0, "the dice roll on top of the custom seed");
    }

    /// Mutate Bug (802, +300% `MOD_INCREASE_HEALTH_PERCENT`) grants its holder the max-health gain
    /// as current health on apply — a wounded bug at 500/1000 becomes 3500/4000, not 500/4000 —
    /// and its removal leaves current health to the plain clamp.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealthPercent`
    /// (`case 802: if (apply) target->ModifyHealth(target->GetMaxHealth() - oldMaxHealth)`)
    #[tokio::test]
    async fn mutate_bug_grants_its_max_health_gain_as_current_health() {
        /// `SPELL_AURA_MOD_INCREASE_HEALTH_PERCENT`.
        const MOD_INCREASE_HEALTH_PERCENT: u32 = 133;
        const MUTATE_BUG: u32 = 802;
        const OTHER: u32 = 90_802;
        let mut mutate = spells::SpellTemplate::test_zeroed();
        mutate.id = MUTATE_BUG;
        mutate.apply_aura[0] = MOD_INCREASE_HEALTH_PERCENT;
        let other = spells::SpellTemplate {
            id: OTHER,
            ..mutate.clone()
        };
        let mut fixture = TestMap::new().with_spells([mutate.clone(), other.clone()]);
        let health = |fixture: &mut TestMap, unit| match fixture.map().sim.map.get(unit) {
            Some(crate::entities::Entity::Creature(creature)) => {
                (creature.health, creature.max_health)
            }
            _ => (0, 0),
        };
        let wounded = |fixture: &mut TestMap| {
            fixture.spawn_creature(|creature| {
                creature.max_health = 1_000;
                creature.health = 500;
            })
        };
        let bug = wounded(&mut fixture);
        let plain = wounded(&mut fixture);
        for (unit, spell) in [(bug, &mutate), (plain, &other)] {
            fixture.map().sim.aura.book.apply_passive(
                unit,
                spell,
                [(MOD_INCREASE_HEALTH_PERCENT, 300), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
            super::refresh_aura_modifiers(fixture.map(), unit);
        }

        assert_eq!(
            health(&mut fixture, bug),
            (3_500, 4_000),
            "the 3000 gain heals"
        );
        assert_eq!(
            health(&mut fixture, plain),
            (500, 4_000),
            "any other +300% leaves current health alone"
        );

        super::remove_aura(fixture.map(), bug, MUTATE_BUG);
        assert_eq!(
            health(&mut fixture, bug),
            (1_000, 1_000),
            "removal only clamps into the shrunken pool"
        );
    }

    /// Mortal Strike's creature aura (9347) aims its 24573 trigger at the HOLDER's top-aggro unit
    /// ("expected selection current fight target"), not at the caster's selection: a creature that
    /// has selected nobody still strikes whoever tops its threat list, and never the runner-up.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell` (`case 9347`,
    /// :1163-1173 — `SelectAttackingTarget(ATTACKING_TARGET_TOPAGGRO, 0, triggeredSpellInfo)`)
    #[tokio::test]
    async fn mortal_strikes_aura_strikes_the_holders_top_aggro_unit() {
        /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`, `SPELL_AURA_MOD_HEALING_PCT`, `TARGET_UNIT`.
        const PERIODIC_TRIGGER: u32 = 23;
        const MOD_HEALING_PCT: u32 = 118;
        const TARGET_UNIT: u32 = 25;
        const MORTAL_STRIKE_AURA: u32 = 9347;
        const MORTAL_STRIKE: u32 = 24_573;
        let mut aura = spells::SpellTemplate::test_zeroed();
        aura.id = MORTAL_STRIKE_AURA;
        aura.effect[0] = 6;
        aura.apply_aura[0] = PERIODIC_TRIGGER;
        aura.effect_trigger_spell[0] = MORTAL_STRIKE;
        aura.amplitude[0] = 1_000;
        aura.implicit_target_a[0] = TARGET_UNIT;
        aura.duration_index = DR_DURATION_INDEX;
        let mut strike = spells::SpellTemplate::test_zeroed();
        strike.id = MORTAL_STRIKE;
        strike.effect[0] = 6;
        strike.apply_aura[0] = MOD_HEALING_PCT;
        strike.base_points[0] = -51;
        strike.base_dice[0] = 1;
        strike.implicit_target_a[0] = spells::TARGET_UNIT_ENEMY;
        strike.range_index = 2; // SPELL_RANGE_IDX_COMBAT, as 24573 carries
        strike.duration_index = DR_DURATION_INDEX;
        let mut fixture = diminishing_fixture([aura.clone(), strike]);
        let ogre = fixture.spawn_creature(|creature| creature.faction = 14);
        let tank = fixture.spawn_player(|_| {});
        let healer = fixture.spawn_player(|_| {});
        let table = fixture
            .map()
            .sim
            .threat_state
            .table
            .entry(ogre)
            .or_default();
        table.insert(tank, 1_000.0);
        table.insert(healer, 10.0);
        let start = super::Instant::now();
        apply_spell_auras(fixture.map(), ogre, ogre, &aura, 0, spells::ALL_EFFECTS);

        fixture.map().sim.cast.ignore_hit_calculation = true;
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );
        fixture.map().sim.cast.ignore_hit_calculation = false;

        let holds = |fixture: &mut TestMap, unit| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(unit)
                .iter()
                .any(|aura| aura.spell == MORTAL_STRIKE)
        };
        assert!(holds(&mut fixture, tank), "the top-aggro unit is struck");
        assert!(!holds(&mut fixture, healer), "the runner-up is not");
    }

    /// A spell a periodic trigger aura casts records that aura as its `triggeredBy`: the aura
    /// holder it applies carries the periodic aura's spell as its trigger parent, as
    /// `Aura::CastTriggeredSpell` constructs the `Spell` with `GetSpellProto()` (and `Unit::CastSpell`
    /// sets `triggeredBy = triggeredByAura->GetSpellProto()` for a proc).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CastTriggeredSpell` (:863),
    /// classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1484-1490),
    /// classic/src/game/Spells/Spell.cpp `Spell::DoAllEffectOnTarget` (:1445)
    #[tokio::test]
    async fn a_periodic_triggered_holder_records_its_triggering_aura() {
        /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`, `SPELL_AURA_DUMMY`, `TARGET_UNIT_CASTER`.
        const PERIODIC_TRIGGER: u32 = 23;
        const DUMMY: u32 = 4;
        const TARGET_UNIT_CASTER: u32 = 1;
        const PULSE: u32 = 900_300;
        const MARK: u32 = 900_301;
        let mut pulse = spells::SpellTemplate::test_zeroed();
        pulse.id = PULSE;
        pulse.effect[0] = 6;
        pulse.apply_aura[0] = PERIODIC_TRIGGER;
        pulse.effect_trigger_spell[0] = MARK;
        pulse.amplitude[0] = 1_000;
        pulse.implicit_target_a[0] = TARGET_UNIT_CASTER;
        pulse.duration_index = DR_DURATION_INDEX;
        let mut mark = spells::SpellTemplate::test_zeroed();
        mark.id = MARK;
        mark.effect[0] = 6;
        mark.apply_aura[0] = DUMMY;
        mark.implicit_target_a[0] = TARGET_UNIT_CASTER;
        mark.duration_index = DR_DURATION_INDEX;
        let mut fixture = diminishing_fixture([pulse.clone(), mark]);
        let ogre = fixture.spawn_creature(|creature| creature.faction = 14);
        let start = super::Instant::now();
        apply_spell_auras(fixture.map(), ogre, ogre, &pulse, 0, spells::ALL_EFFECTS);

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );

        let parents: Vec<Option<u32>> = fixture
            .map()
            .sim
            .aura
            .book
            .of(ogre)
            .iter()
            .filter(|aura| aura.spell == MARK)
            .map(|aura| aura.triggered_by)
            .collect();
        assert_eq!(parents, vec![Some(PULSE)]);
    }

    /// A stamina `MOD_TOTAL_STAT_PERCENTAGE` from a `SPELL_ATTR_IS_ABILITY` spell (Heart of the
    /// Wild's shape) rescales current health with the new maximum; the same aura without the
    /// attribute only clamps.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModTotalPercentStat` (:3566-3571)
    #[tokio::test]
    async fn a_stamina_percent_ability_rescales_current_health() {
        /// `SPELL_AURA_MOD_TOTAL_STAT_PERCENTAGE`, `SPELL_ATTR_PASSIVE`.
        const MOD_TOTAL_STAT_PERCENTAGE: u32 = 137;
        const SPELL_ATTR_PASSIVE: u32 = 0x40;
        let mut heart = spells::SpellTemplate::test_zeroed();
        heart.id = 24_899;
        heart.attributes = SPELL_ATTR_PASSIVE | spells::SPELL_ATTR_IS_ABILITY;
        heart.effect[0] = 6;
        heart.apply_aura[0] = MOD_TOTAL_STAT_PERCENTAGE;
        heart.misc_value[0] = 2; // STAT_STAMINA
        heart.base_points[0] = 19;
        heart.base_dice[0] = 1;
        let mut plain = heart.clone();
        plain.id = 90_420;
        plain.attributes = SPELL_ATTR_PASSIVE;
        let health_after = |spell: &spells::SpellTemplate| {
            let mut fixture = TestMap::new().with_spells([spell.clone()]);
            let druid = fixture.spawn_player(|player| {
                player.class = 11;
                player.base_health = 1_000;
                player.stats.stamina = 100;
            });
            super::refresh_aura_modifiers(fixture.map(), druid);
            if let Some(crate::entities::Entity::Player(player)) =
                fixture.map().sim.map.get_mut(druid)
            {
                // 1000 + 20 + 80 x 10 = 1820 at 100 stamina; half of it.
                assert_eq!(player.max_health, 1_820, "the fixture's max health");
                player.health = 910;
            }
            apply_spell_auras(fixture.map(), druid, druid, spell, 0, spells::ALL_EFFECTS);
            match fixture.map().sim.map.get(druid) {
                Some(crate::entities::Entity::Player(player)) => (player.health, player.max_health),
                _ => (0, 0),
            }
        };

        // 120 stamina: 1000 + 20 + 100 x 10 = 2020, and 2020 x 910 / 1820 = 1010.
        assert_eq!(
            health_after(&heart),
            (1_010, 2_020),
            "rescaled with the maximum"
        );
        assert_eq!(
            health_after(&plain),
            (910, 2_020),
            "no IS_ABILITY: clamped only"
        );
    }

    /// `SPELLMOD_DOT` scales a periodic tick's done total — the rolled base PLUS the caster's spell
    /// power — not the bare roll: Shadow Mastery's +10% reaches the +shadow damage a Corruption
    /// tick carries. 137 base + 200 × 0.5 = 237, × 1.10 = 260 (the port's 137 × 1.10 + 100 = 250).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` (:7099-7103 —
    /// `tmpDamage = (pdamage + DoneTotal) * DoneTotalMod; ApplySpellMod(..., SPELLMOD_DOT,
    /// tmpDamage)`), run per `Aura::PeriodicTick`
    #[tokio::test]
    async fn the_dot_spellmod_scales_a_ticks_spell_power_too() {
        /// `SPELL_AURA_PERIODIC_DAMAGE`, `SPELL_AURA_MOD_DAMAGE_DONE`, `ADD_PCT_MODIFIER`.
        const PERIODIC_DAMAGE: u32 = 3;
        const MOD_DAMAGE_DONE: u32 = 13;
        /// Corruption's family bit, the one Shadow Mastery's affect mask names.
        const CORRUPTION_FLAG: u32 = 0x2;
        let mut corruption = spells::SpellTemplate::test_zeroed();
        corruption.id = 25_311;
        corruption.school = 5; // shadow
        corruption.dmg_class = 1;
        corruption.family_name = spells::SPELLFAMILY_WARLOCK;
        corruption.family_flags = u64::from(CORRUPTION_FLAG);
        corruption.effect[0] = 6;
        corruption.apply_aura[0] = PERIODIC_DAMAGE;
        corruption.spell_level = 60;
        corruption.base_points[0] = 136;
        corruption.base_dice[0] = 1;
        corruption.bonus_coefficient[0] = 0.5;
        let mut gear = spells::SpellTemplate::test_zeroed();
        gear.id = 90_400;
        gear.apply_aura[0] = MOD_DAMAGE_DONE;
        gear.misc_value[0] = 32; // shadow
        let mut mastery = spells::SpellTemplate::test_zeroed();
        mastery.id = 18_275;
        mastery.family_name = spells::SPELLFAMILY_WARLOCK;
        mastery.apply_aura[0] = auras::AURA_ADD_PCT_MODIFIER;
        mastery.misc_value[0] = i32::try_from(spells::SPELLMOD_DOT).expect("op fits");
        mastery.item_type = [CORRUPTION_FLAG, 0, 0];
        let mut fixture =
            TestMap::new().with_spells([corruption.clone(), gear.clone(), mastery.clone()]);
        let warlock = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        for (spell, kind, amount) in [
            (&gear, MOD_DAMAGE_DONE, 200),
            (&mastery, auras::AURA_ADD_PCT_MODIFIER, 10),
        ] {
            fixture.map().sim.aura.book.apply_passive(
                warlock,
                spell,
                [(kind, amount), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
        }

        apply_spell_auras(
            fixture.map(),
            warlock,
            victim,
            &corruption,
            0,
            spells::ALL_EFFECTS,
        );

        let tick = fixture
            .map()
            .sim
            .aura
            .book
            .of(victim)
            .iter()
            .filter(|aura| aura.spell == corruption.id)
            .flat_map(|aura| &aura.periodic)
            .find(|&&(kind, ..)| kind == PERIODIC_DAMAGE)
            .map(|&(_, amount, _, _)| amount);
        assert_eq!(tick, Some(260), "(137 + 100) x 1.10");
    }

    /// Improved Fire Totems: the shaman's `SPELLMOD_ACTIVATION_TIME` (-2 s on Fire Nova's family
    /// bit) shortens the periodic-trigger period of the Fire Nova aura his TOTEM casts on itself —
    /// the spellmod owner of a totem is its shaman — from 4 s to 2 s.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (:280-286) over
    /// classic/src/game/Entities/Totem.cpp `Totem::GetSpellModOwner` (:193-199)
    #[tokio::test]
    async fn improved_fire_totems_shortens_the_fire_nova_period_a_totem_casts() {
        /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
        const PERIODIC_TRIGGER_SPELL: u32 = 23;
        /// Fire Nova's family bit (`spell_affect` 16086 effect 0).
        const FIRE_NOVA_FLAG: u32 = 0x20;
        let mut fire_nova = spells::SpellTemplate::test_zeroed();
        fire_nova.id = 8443;
        fire_nova.family_name = spells::SPELLFAMILY_SHAMAN;
        fire_nova.family_flags = u64::from(FIRE_NOVA_FLAG);
        fire_nova.effect[0] = 6;
        fire_nova.apply_aura[0] = PERIODIC_TRIGGER_SPELL;
        fire_nova.amplitude[0] = 4_000;
        fire_nova.effect_trigger_spell[0] = 8349;
        let mut talent = spells::SpellTemplate::test_zeroed();
        talent.id = 16_544;
        talent.family_name = spells::SPELLFAMILY_SHAMAN;
        talent.apply_aura[0] = auras::AURA_ADD_FLAT_MODIFIER;
        talent.misc_value[0] = i32::try_from(spells::SPELLMOD_ACTIVATION_TIME).expect("op fits");
        talent.item_type = [FIRE_NOVA_FLAG, 0, 0];
        let mut fixture = TestMap::new().with_spells([fire_nova.clone(), talent.clone()]);
        let shaman = fixture.spawn_player(|_| {});
        let totem = fixture.spawn_creature(|_| {});
        fixture.map().sim.totem_owner.insert(totem, shaman);
        fixture.map().sim.aura.book.apply_passive(
            shaman,
            &talent,
            [
                (auras::AURA_ADD_FLAT_MODIFIER, (-2_000_i32).cast_unsigned()),
                (0, 0),
                (0, 0),
            ],
            std::time::Instant::now(),
            None,
            None,
        );

        apply_spell_auras(
            fixture.map(),
            totem,
            totem,
            &fire_nova,
            0,
            spells::ALL_EFFECTS,
        );

        let interval = fixture
            .map()
            .sim
            .aura
            .book
            .of(totem)
            .iter()
            .find(|aura| aura.spell == fire_nova.id)
            .and_then(|aura| aura.periodic.first().map(|entry| entry.3));
        assert_eq!(
            interval,
            Some(std::time::Duration::from_secs(2)),
            "the 4 s period less the totem owner's -2 s Improved Fire Totems"
        );
    }

    /// The aura-value spellmods land on the aura's own amount: Permafrost's flat −11
    /// `SPELLMOD_SPEED` deepens Frostbolt's −40% slow to −51%, and Elemental Weapons' +20%
    /// `SPELLMOD_ATTACK_POWER` raises a Rockbiter attack-power aura from 100 to 120.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CalculateAuraEffectValue`
    /// (:6066-6094); before 1ffc3a574 the same `ApplySpellMod` calls sat in the speed and
    /// attack-power aura handlers (see `docs/porting/UPSTREAM_BUGS.md` U52)
    #[tokio::test]
    async fn speed_and_attack_power_spellmods_scale_the_aura_amount() {
        /// `SPELL_AURA_MOD_DECREASE_SPEED`, `SPELL_AURA_MOD_ATTACK_POWER`.
        const MOD_DECREASE_SPEED: u32 = 33;
        const MOD_ATTACK_POWER: u32 = 99;
        /// Frostbolt's and Rockbiter's family bits.
        const FROSTBOLT_FLAG: u32 = 0x20;
        const ROCKBITER_FLAG: u32 = 0x0040_0000;
        let mut frostbolt = spells::SpellTemplate::test_zeroed();
        frostbolt.id = 116;
        frostbolt.family_name = spells::SPELLFAMILY_MAGE;
        frostbolt.family_flags = u64::from(FROSTBOLT_FLAG);
        frostbolt.effect[0] = 6;
        frostbolt.apply_aura[0] = MOD_DECREASE_SPEED;
        frostbolt.base_points[0] = -41;
        frostbolt.base_dice[0] = 1;
        let mut permafrost = spells::SpellTemplate::test_zeroed();
        permafrost.id = 12_571;
        permafrost.family_name = spells::SPELLFAMILY_MAGE;
        permafrost.apply_aura[0] = auras::AURA_ADD_FLAT_MODIFIER;
        permafrost.misc_value[0] = i32::try_from(spells::SPELLMOD_SPEED).expect("op fits");
        permafrost.item_type = [FROSTBOLT_FLAG, 0, 0];
        let mut rockbiter = spells::SpellTemplate::test_zeroed();
        rockbiter.id = 16_313;
        rockbiter.family_name = spells::SPELLFAMILY_SHAMAN;
        rockbiter.family_flags = u64::from(ROCKBITER_FLAG);
        rockbiter.effect[0] = 6;
        rockbiter.apply_aura[0] = MOD_ATTACK_POWER;
        rockbiter.base_points[0] = 99;
        rockbiter.base_dice[0] = 1;
        let mut weapons = spells::SpellTemplate::test_zeroed();
        weapons.id = 29_080;
        weapons.family_name = spells::SPELLFAMILY_SHAMAN;
        weapons.apply_aura[0] = auras::AURA_ADD_PCT_MODIFIER;
        weapons.misc_value[0] = i32::try_from(spells::SPELLMOD_ATTACK_POWER).expect("op fits");
        weapons.item_type = [ROCKBITER_FLAG, 0, 0];
        let mut fixture = TestMap::new().with_spells([
            frostbolt.clone(),
            permafrost.clone(),
            rockbiter.clone(),
            weapons.clone(),
        ]);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        for (spell, kind, amount) in [
            (&permafrost, auras::AURA_ADD_FLAT_MODIFIER, -11_i32),
            (&weapons, auras::AURA_ADD_PCT_MODIFIER, 20),
        ] {
            fixture.map().sim.aura.book.apply_passive(
                caster,
                spell,
                [(kind, amount.cast_unsigned()), (0, 0), (0, 0)],
                std::time::Instant::now(),
                None,
                None,
            );
        }

        apply_spell_auras(
            fixture.map(),
            caster,
            victim,
            &frostbolt,
            0,
            spells::ALL_EFFECTS,
        );
        apply_spell_auras(
            fixture.map(),
            caster,
            caster,
            &rockbiter,
            0,
            spells::ALL_EFFECTS,
        );

        let amount_of = |fixture: &mut TestMap, unit, spell: u32, kind: u32| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(unit)
                .iter()
                .filter(|aura| aura.spell == spell)
                .flat_map(|aura| &aura.modifiers)
                .find(|&&(k, ..)| k == kind)
                .map(|&(.., amount)| amount)
        };
        assert_eq!(
            amount_of(&mut fixture, victim, frostbolt.id, MOD_DECREASE_SPEED),
            Some(-51),
            "-40 then Permafrost's -11"
        );
        assert_eq!(
            amount_of(&mut fixture, caster, rockbiter.id, MOD_ATTACK_POWER),
            Some(120),
            "100 x 1.20"
        );
    }

    /// A damage-over-time tick on a school-immune target deals nothing and reports the immunity.
    ///
    /// The port applied every periodic effect unconditionally: a `DoT`, a leech, an energize and a
    /// power-burn all landed in full on a target upstream refuses outright. Upstream carries the
    /// guard on seven separate arms of `Aura::PeriodicTick`, in three different shapes — damage
    /// immunity on the damaging arms, school immunity on the health/power ones, and `OBS_MOD_HEALTH`
    /// alone exempting a self-cast ("first aid confirmed to work through immune when selfcast") —
    /// which is why they are not collapsed into a single check here.
    ///
    /// This became testable only once creature school immunity loaded at all: its loader decoded a
    /// `bigint` as `i32` and silently dropped all 237 templates, so an "immune" creature was never
    /// actually immune. A test written against this before that fix would have passed for the wrong
    /// reason.
    ///
    /// Mutation: dropping the guard from the `PERIODIC_DAMAGE` arm fails this test.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (the `IsImmuneToDamage`
    /// guard) + classic/src/game/Entities/Unit.cpp `Unit::SendSpellOrDamageImmune`
    #[tokio::test]
    async fn a_dot_tick_on_a_school_immune_target_deals_nothing() {
        /// `SPELL_AURA_PERIODIC_DAMAGE`.
        const PERIODIC_DAMAGE: u32 = 3;
        /// `SPELL_SCHOOL_FIRE`, and the mask a fire-immune template carries.
        const SCHOOL_FIRE: u8 = 2;
        const FIRE_MASK: u32 = 1 << SCHOOL_FIRE;
        /// The immune creature's template entry.
        const IMMUNE_ENTRY: u32 = 4321;
        /// The vulnerable control's entry.
        const NORMAL_ENTRY: u32 = 4322;

        let mut immolate = spells::SpellTemplate::test_zeroed();
        immolate.id = 348;
        immolate.school = SCHOOL_FIRE;
        immolate.apply_aura = [PERIODIC_DAMAGE, 0, 0];
        immolate.amplitude = [1_000, 0, 0];

        let mut fixture = TestMap::new().with_spells([immolate.clone()]);
        let caster = fixture.spawn_player(|_| {});
        let immune = fixture.spawn_creature(|creature| {
            creature.entry = IMMUNE_ENTRY;
            creature.max_health = 5_000;
            creature.health = 5_000;
        });
        let vulnerable = fixture.spawn_creature(|creature| {
            creature.entry = NORMAL_ENTRY;
            creature.max_health = 5_000;
            creature.health = 5_000;
        });
        // Template immunity is keyed by the entry encoded in the guid, which `spawn_creature` now
        // builds from the entry `build` chose — so these two are genuinely distinguishable.
        assert_eq!(immune.entry(), IMMUNE_ENTRY);
        assert_eq!(vulnerable.entry(), NORMAL_ENTRY);
        fixture.map().sim.school_immunities =
            std::sync::Arc::new([(IMMUNE_ENTRY, FIRE_MASK)].into_iter().collect());

        let start = super::Instant::now();
        for victim in [immune, vulnerable] {
            fixture.map().sim.aura.book.apply(
                &auras::Application {
                    effect_mask: crate::spells::ALL_EFFECTS,
                    target: victim,
                    caster,
                    spell: &immolate,
                    positive: false,
                    duration_ms: 60_000,
                    rolled: [(PERIODIC_DAMAGE, 500), (0, 0), (0, 0)],
                    caster_level: 60,
                    stacks_across_casters: true,
                    cast_item: None,
                    triggered_by: None,
                    diminish_group: spells::DiminishingGroup::None,
                },
                start.into_std(),
            );
        }

        // Act: one tick past the amplitude.
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );

        let health_of = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
            Some(crate::entities::Entity::Creature(creature)) => creature.health,
            _ => 0,
        };
        // The control proves the tick really fired — without it, a test that only asserted the
        // immune creature was untouched would pass on a DoT that never ticked at all.
        assert!(
            health_of(&mut fixture, vulnerable) < 5_000,
            "the control must actually take the DoT tick"
        );
        assert_eq!(
            health_of(&mut fixture, immune),
            5_000,
            "a fire DoT must not tick on a fire-immune creature"
        );
    }

    /// A `HoT` tick draws healing threat: every creature hating the healed unit takes
    /// `gain × 0.5` on the in-combat healer, exactly as a direct heal does. A tick on a holder at
    /// full health draws none (the arm `break`s before the assist).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick`
    /// (`PERIODIC_HEAL`/`OBS_MOD_HEALTH` arm, :4699 full-health break, :4739-4740 threatAssist)
    #[tokio::test]
    async fn a_hot_tick_draws_healing_threat_from_the_holders_haters() {
        /// `SPELL_AURA_PERIODIC_HEAL`.
        const PERIODIC_HEAL: u32 = 8;
        let mut renew = spells::SpellTemplate::test_zeroed();
        renew.id = 6074;
        renew.school = 1;
        renew.apply_aura = [PERIODIC_HEAL, 0, 0];
        renew.amplitude = [3_000, 0, 0];

        let mut fixture = TestMap::new().with_spells([renew.clone()]);
        let priest = fixture.spawn_player(|_| {});
        let tank = fixture.spawn_player(|player| {
            player.max_health = 5_000;
            player.health = 1_000;
        });
        let mob = fixture.spawn_creature(|creature| creature.faction = 21);
        let start = super::Instant::now();
        {
            let map = fixture.map();
            map.sim
                .threat_state
                .table
                .entry(mob)
                .or_default()
                .insert(tank, 100.0);
            // The priest is in combat (upstream: `pCaster->IsInCombat()`).
            map.sim
                .player_combat_until
                .insert(priest, start + std::time::Duration::from_secs(60));
            map.sim.aura.book.apply(
                &auras::Application {
                    effect_mask: crate::spells::ALL_EFFECTS,
                    target: tank,
                    caster: priest,
                    spell: &renew,
                    positive: true,
                    duration_ms: 15_000,
                    rolled: [(PERIODIC_HEAL, 200), (0, 0), (0, 0)],
                    caster_level: 60,
                    stacks_across_casters: true,
                    cast_item: None,
                    triggered_by: None,
                    diminish_group: spells::DiminishingGroup::None,
                },
                start.into_std(),
            );
        }

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(3_100),
        );

        let threat = fixture
            .map()
            .sim
            .threat_state
            .table
            .get(&mob)
            .and_then(|list| list.get(&priest))
            .copied()
            .unwrap_or(0.0);
        assert!(
            (threat - 100.0).abs() < 0.01,
            "a 200-point Renew tick draws 200 × 0.5 = 100 threat, got {threat}"
        );
    }

    /// A native `AuraScript` hears its aura leave on EVERY removal path, not only when the duration
    /// runs out — and it is told which path, so a handler written for one departure stays silent on
    /// the others. Before this, `remove_aura` (cancel, replace, unequip, evade, interrupt, the last
    /// stack dropping) removed the aura without ever calling the script, so scripted cleanup
    /// silently never ran off the expiry path.
    ///
    /// The mode matters as much as the call: upstream's `AURA_REMOVE_BY_DEFAULT` is a DIFFERENT
    /// value from `AURA_REMOVE_BY_EXPIRE`, and handlers branch on it — the taming rod despawns its
    /// beast only on `EXPIRE`, so reporting a cancel as an expiry would despawn beasts that should
    /// stay standing.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:676-691) →
    /// `Aura::OnApply` (:6128) → `SpellScript::OnApply(aura, apply)`, reached from
    /// `Unit::RemoveAurasDueToSpell`, whose remove mode defaults to `AURA_REMOVE_BY_DEFAULT`
    /// (classic/src/game/Entities/Unit.h:1912).
    #[tokio::test]
    async fn a_cancelled_aura_tells_its_script_it_left_by_default_not_by_expiry() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// The probe spell — Mark of the Wild, any plain buff will do.
        const PROBE_SPELL: u32 = 1126;
        /// The probe's "never called" reading, distinct from every real mode.
        const UNCALLED: u32 = 0;

        /// Records how the aura left, as a `u32` so the probe stays `&self` like the C++ `const`
        /// hook without reaching for a lock.
        struct RemovalProbe(Arc<AtomicU32>);
        impl RemovalProbe {
            fn code(mode: scripts::AuraRemoveMode) -> u32 {
                match mode {
                    scripts::AuraRemoveMode::Default => 1,
                    scripts::AuraRemoveMode::Expire => 2,
                    scripts::AuraRemoveMode::Death => 3,
                    scripts::AuraRemoveMode::Dispel => 4,
                    scripts::AuraRemoveMode::Cancel => 5,
                }
            }
        }
        impl scripts::AuraScript for RemovalProbe {
            fn on_remove(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
                mode: scripts::AuraRemoveMode,
                _eff_index: usize,
            ) {
                self.0.store(Self::code(mode), Ordering::Relaxed);
            }
        }

        // Arrange
        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.id = PROBE_SPELL;
        buff.effect = [APPLY_AURA, 0, 0];
        buff.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        buff.implicit_target_a = [21, 0, 0];
        let seen = Arc::new(AtomicU32::new(UNCALLED));
        let mut fixture = TestMap::new()
            .with_spells([buff.clone()])
            .with_aura_scripts([(
                PROBE_SPELL,
                Box::new(RemovalProbe(Arc::clone(&seen))) as Box<dyn scripts::AuraScript>,
            )]);
        let druid = fixture.spawn_player(|_| {});
        let target = fixture.spawn_creature(|_| {});
        apply_spell_auras(fixture.map(), druid, target, &buff, 0, spells::ALL_EFFECTS);
        assert_eq!(
            seen.load(Ordering::Relaxed),
            UNCALLED,
            "the probe must not have fired on the apply"
        );

        // Act
        super::remove_aura(fixture.map(), target, PROBE_SPELL);

        // Assert
        assert_eq!(
            seen.load(Ordering::Relaxed),
            RemovalProbe::code(scripts::AuraRemoveMode::Default),
            "a deliberate removal reaches the script as AURA_REMOVE_BY_DEFAULT"
        );
    }

    /// An aura script hears one apply and one removal per `Aura` — per aura-bearing effect slot the
    /// holder was built with — each naming its effect index, so a two-aura holder raises two of
    /// each and a holder whose second slot the cast stripped raises one.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::ApplyModifier` (:676-691) →
    /// `Aura::OnApply` (:6128), run once per `Aura` the holder carries; scripts filter on
    /// `aura->GetEffIndex()` (`SealOfTheCrusader`, Paladin.cpp:27)
    #[tokio::test]
    async fn an_aura_script_hears_each_aura_of_its_holder_by_effect_index() {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// The probe spell.
        const PROBE_SPELL: u32 = 1126;

        /// Reports `(applied, effect index)` for every hook call.
        struct EffectProbe(std::sync::mpsc::Sender<(bool, usize)>);
        impl scripts::AuraScript for EffectProbe {
            fn on_apply(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
                let _ = self.0.send((true, eff_index));
            }
            fn on_remove(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
                _mode: scripts::AuraRemoveMode,
                eff_index: usize,
            ) {
                let _ = self.0.send((false, eff_index));
            }
        }

        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.id = PROBE_SPELL;
        buff.effect = [APPLY_AURA, APPLY_AURA, 0];
        buff.apply_aura = [auras::AURA_MOD_STUN, auras::AURA_MOD_ROOT, 0];
        buff.implicit_target_a = [21, 21, 0];
        for (mask, heard) in [
            (spells::ALL_EFFECTS, vec![0, 1]),
            // The cast stripped slot 1: only slot 0 carries an `Aura`.
            (0b001, vec![0]),
        ] {
            let (sender, events) = std::sync::mpsc::channel();
            let mut fixture = TestMap::new()
                .with_spells([buff.clone()])
                .with_aura_scripts([(
                    PROBE_SPELL,
                    Box::new(EffectProbe(sender)) as Box<dyn scripts::AuraScript>,
                )]);
            let caster = fixture.spawn_player(|_| {});
            let target = fixture.spawn_creature(|_| {});

            // Act
            apply_spell_auras(fixture.map(), caster, target, &buff, 0, mask);
            let applied: Vec<_> = events.try_iter().collect();
            super::remove_aura(fixture.map(), target, PROBE_SPELL);
            let removed: Vec<_> = events.try_iter().collect();

            // Assert
            assert_eq!(
                applied,
                heard.iter().map(|&index| (true, index)).collect::<Vec<_>>(),
                "mask {mask:#b}: one apply per Aura"
            );
            assert_eq!(
                removed,
                heard
                    .iter()
                    .map(|&index| (false, index))
                    .collect::<Vec<_>>(),
                "mask {mask:#b}: one removal per Aura"
            );
        }
    }

    /// A PASSIVE holder runs its aura script's `OnApply` as it lands, exactly like a visible one —
    /// and only when a holder is actually built: re-landing the same passive from the same source
    /// is a no-op in the book, so it must not raise a second apply.
    ///
    /// The port's passive branch of `apply_spell_auras` returned straight after filing the hidden
    /// aura, so an item passive with a script (Ashbringer 28282 casting its 28442 reaction) never
    /// heard its apply, while the matching removal did dispatch `on_remove`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::AddSpellAuraHolder` →
    /// `SpellAuraHolder::ApplyAuraModifiers(true)` → classic/src/game/Spells/SpellAuras.cpp
    /// `Aura::ApplyModifier` (:676-691) → `Aura::OnApply` — no passive exception on the way.
    #[tokio::test]
    async fn a_passive_holder_runs_its_aura_script_on_apply() {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// The probe spell (Ashbringer's item passive).
        const PROBE_SPELL: u32 = 28_282;

        /// Reports `(applied, effect index)` for every hook call.
        struct EffectProbe(std::sync::mpsc::Sender<(bool, usize)>);
        impl scripts::AuraScript for EffectProbe {
            fn on_apply(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
                let _ = self.0.send((true, eff_index));
            }
            fn on_remove(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
                _mode: scripts::AuraRemoveMode,
                eff_index: usize,
            ) {
                let _ = self.0.send((false, eff_index));
            }
        }

        // Arrange
        let mut passive = spells::SpellTemplate::test_zeroed();
        passive.id = PROBE_SPELL;
        passive.attributes = SPELL_ATTR_PASSIVE;
        passive.effect = [APPLY_AURA, 0, 0];
        passive.apply_aura = [auras::AURA_DUMMY, 0, 0];
        passive.implicit_target_a = [1, 0, 0];
        let (sender, events) = std::sync::mpsc::channel();
        let mut fixture = TestMap::new()
            .with_spells([passive.clone()])
            .with_aura_scripts([(
                PROBE_SPELL,
                Box::new(EffectProbe(sender)) as Box<dyn scripts::AuraScript>,
            )]);
        let wielder = fixture.spawn_player(|_| {});

        // Act
        apply_spell_auras(
            fixture.map(),
            wielder,
            wielder,
            &passive,
            0,
            spells::ALL_EFFECTS,
        );
        let applied: Vec<_> = events.try_iter().collect();
        apply_spell_auras(
            fixture.map(),
            wielder,
            wielder,
            &passive,
            0,
            spells::ALL_EFFECTS,
        );
        let reapplied: Vec<_> = events.try_iter().collect();
        super::remove_aura(fixture.map(), wielder, PROBE_SPELL);
        let removed: Vec<_> = events.try_iter().collect();

        // Assert
        assert_eq!(
            applied,
            vec![(true, 0)],
            "the passive holder's Aura heard its apply"
        );
        assert!(
            reapplied.is_empty(),
            "a no-op re-landing builds no holder: {reapplied:?}"
        );
        assert_eq!(removed, vec![(false, 0)], "and its removal");
    }

    /// A **player** dying sheds their auras as `AURA_REMOVE_BY_DEATH`, exactly as a creature's
    /// death already did.
    ///
    /// `Unit::RemoveAllAurasOnDeath` is one function, called from `Creature::SetDeathState` and
    /// `Player::SetDeathState` alike, and it passes `AURA_REMOVE_BY_DEATH` on both. The port had
    /// two hand-written copies of the shed loop and only the creature one dispatched the script
    /// hook: a Curse of Doom that killed its *player* victim summoned no Doomguard, and every
    /// other death-keyed `on_remove` was dead on half the game's units. Nothing about the C++
    /// distinguishes the two — the divergence was purely that the port had duplicated the loop.
    ///
    /// The probe is checked on BOTH halves in one test so the two loops cannot drift apart again,
    /// and against `Default` specifically — a test that only asserted "the script fired" would
    /// pass on a dispatch that named the wrong mode, which is the bug the whole `AuraRemoveMode`
    /// argument exists to prevent.
    ///
    /// Mutation-checked: deleting the dispatch from the player death path, or naming any mode
    /// other than `Death` on either path, fails this test and only this test.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp [`Unit::RemoveAllAurasOnDeath`] (:5457) —
    /// `RemoveSpellAuraHolder(iter->second, AURA_REMOVE_BY_DEATH)`.
    #[tokio::test]
    async fn a_dying_holder_tells_its_script_the_aura_left_by_death() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// The probe spell — any plain aura will do.
        const PROBE_SPELL: u32 = 1126;
        /// The probe's "never called" reading, distinct from every real mode.
        const UNCALLED: u32 = 0;

        /// Records how the aura left, as a `u32` so the probe stays `&self`.
        struct DeathProbe(Arc<AtomicU32>);
        impl DeathProbe {
            fn code(mode: scripts::AuraRemoveMode) -> u32 {
                match mode {
                    scripts::AuraRemoveMode::Default => 1,
                    scripts::AuraRemoveMode::Expire => 2,
                    scripts::AuraRemoveMode::Death => 3,
                    scripts::AuraRemoveMode::Dispel => 4,
                    scripts::AuraRemoveMode::Cancel => 5,
                }
            }
        }
        impl scripts::AuraScript for DeathProbe {
            fn on_remove(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
                mode: scripts::AuraRemoveMode,
                _eff_index: usize,
            ) {
                self.0.store(Self::code(mode), Ordering::Relaxed);
            }
        }

        /// Builds a fixture whose `PROBE_SPELL` reports its removal mode into `seen`.
        fn fixture(seen: &Arc<AtomicU32>) -> (TestMap, spells::SpellTemplate) {
            let mut buff = spells::SpellTemplate::test_zeroed();
            buff.id = PROBE_SPELL;
            buff.effect = [APPLY_AURA, 0, 0];
            buff.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
            buff.implicit_target_a = [21, 0, 0];
            let map = TestMap::new()
                .with_spells([buff.clone()])
                .with_aura_scripts([(
                    PROBE_SPELL,
                    Box::new(DeathProbe(Arc::clone(seen))) as Box<dyn scripts::AuraScript>,
                )]);
            (map, buff)
        }

        // Arrange: the aura on a PLAYER — the half that never dispatched.
        let seen = Arc::new(AtomicU32::new(UNCALLED));
        let (mut map, buff) = fixture(&seen);
        let caster = map.spawn_player(|_| {});
        let victim = map.spawn_player(|_| {});
        apply_spell_auras(map.map(), caster, victim, &buff, 0, spells::ALL_EFFECTS);
        assert_eq!(
            seen.load(Ordering::Relaxed),
            UNCALLED,
            "arrange: the probe must not have fired on the apply"
        );

        // Act
        map.map()
            .kill_player(victim, false, super::super::DurabilityLoss::No);

        // Assert
        assert_eq!(
            seen.load(Ordering::Relaxed),
            DeathProbe::code(scripts::AuraRemoveMode::Death),
            "a player's death reaches the script as AURA_REMOVE_BY_DEATH"
        );

        // …and the creature half still does the same, so the two loops stay in step.
        let seen = Arc::new(AtomicU32::new(UNCALLED));
        let (mut map, buff) = fixture(&seen);
        let caster = map.spawn_player(|_| {});
        let beast = map.spawn_creature(|_| {});
        apply_spell_auras(map.map(), caster, beast, &buff, 0, spells::ALL_EFFECTS);
        map.map()
            .kill_creature(beast, caster, tokio::time::Instant::now());
        assert_eq!(
            seen.load(Ordering::Relaxed),
            DeathProbe::code(scripts::AuraRemoveMode::Death),
            "a creature's death still reaches the script as AURA_REMOVE_BY_DEATH"
        );
    }

    /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
    const DISPEL_PROBE_APPLY_AURA: i32 = 6;
    /// The dispel probe's debuff spell.
    const DISPEL_PROBE_SPELL: u32 = 1126;
    /// `MECHANIC_ROOT`, the mechanic the probe carries. upstream: SharedDefines.h `Mechanics`.
    const ROOT_MECHANIC: u32 = 7;
    /// The spell doing the dispelling — Cleanse; only its id reaches the script registry.
    const CLEANSE_SPELL: u32 = 4987;
    /// The dispel probe's "never called" reading, distinct from every real mode.
    const DISPEL_UNCALLED: u32 = 0;

    /// Records how the aura left, as a `u32` so the probe stays `&self` like the C++ `const` hook.
    struct DispelProbe(std::sync::Arc<std::sync::atomic::AtomicU32>);

    impl DispelProbe {
        fn code(mode: scripts::AuraRemoveMode) -> u32 {
            match mode {
                scripts::AuraRemoveMode::Default => 1,
                scripts::AuraRemoveMode::Expire => 2,
                scripts::AuraRemoveMode::Death => 3,
                scripts::AuraRemoveMode::Dispel => 4,
                scripts::AuraRemoveMode::Cancel => 5,
            }
        }
    }

    impl scripts::AuraScript for DispelProbe {
        fn on_remove(
            &self,
            _ctx: &mut ScriptCtx<'_>,
            _caster: ObjectGuid,
            mode: scripts::AuraRemoveMode,
            _eff_index: usize,
        ) {
            self.0
                .store(Self::code(mode), std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The probe debuff: two stacks, `DISPEL_MAGIC`, rooting — dispellable by both the plain and
    /// the mechanic effect.
    fn dispel_probe_debuff() -> spells::SpellTemplate {
        let mut debuff = spells::SpellTemplate::test_zeroed();
        debuff.id = DISPEL_PROBE_SPELL;
        debuff.effect = [DISPEL_PROBE_APPLY_AURA, 0, 0];
        debuff.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        debuff.implicit_target_a = [21, 0, 0];
        debuff.dispel = DISPEL_MAGIC;
        debuff.mechanic = ROOT_MECHANIC;
        debuff.stack_amount = 2;
        debuff
    }

    /// A map carrying the probe debuff and its script, plus the shared "how did it leave" cell.
    fn dispel_fixture(
        debuff: &spells::SpellTemplate,
    ) -> (TestMap, std::sync::Arc<std::sync::atomic::AtomicU32>) {
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(DISPEL_UNCALLED));
        let map = TestMap::new()
            .with_spells([debuff.clone()])
            .with_aura_scripts([(
                DISPEL_PROBE_SPELL,
                Box::new(DispelProbe(std::sync::Arc::clone(&seen))) as Box<dyn scripts::AuraScript>,
            )]);
        (map, seen)
    }

    /// The number of stacks of the probe debuff `holder` carries.
    fn probe_stacks(map: &mut TestMap, holder: ObjectGuid) -> Option<u32> {
        map.map()
            .sim
            .aura
            .book
            .of(holder)
            .iter()
            .find(|aura| aura.spell == DISPEL_PROBE_SPELL)
            .map(|aura| aura.stacks)
    }

    /// `SPELL_EFFECT_DISPEL` tells the script the aura was DISPELLED, not plainly removed — and
    /// only on the stack that empties the holder.
    ///
    /// This mode had no producer anywhere in the port: the enum arm existed, scripts branched on
    /// it, and nothing ever passed it. Huhuran's Noxious Poison is the content that cares — it
    /// deals 3000 nature damage when dispelled and 500 when it merely expires — so every raid
    /// dispel of it was silently paying the expire price.
    ///
    /// Only the LAST stack carries a mode, because only the last stack removes the holder:
    /// upstream reaches `RemoveSpellAuraHolder(holder, AURA_REMOVE_BY_DISPEL)` inside
    /// `if (holder->ModStackAmount(-stackAmount, nullptr))`, which is true exactly when the holder
    /// is spent. The two-stack arrange pins that: the first strip must say nothing.
    ///
    /// Mutation-checked: passing `Default` from `dispel`, or dispatching on the intermediate stack
    /// drop, fails this test and only this test.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EvaluateResultLists` (:2588) →
    /// classic/src/game/Entities/Unit.cpp `Unit::RemoveAuraHolderDueToSpellByDispel` (:5092).
    #[tokio::test]
    async fn a_dispelled_aura_tells_its_script_it_was_dispelled() {
        use std::sync::atomic::Ordering;

        // Arrange: two stacks of the probe debuff on a player who can cleanse themselves.
        let debuff = dispel_probe_debuff();
        let (mut fixture, seen) = dispel_fixture(&debuff);
        let cleanser = fixture.spawn_player(|_| {});
        for _ in 0..2 {
            apply_spell_auras(
                fixture.map(),
                cleanser,
                cleanser,
                &debuff,
                0,
                spells::ALL_EFFECTS,
            );
        }
        assert_eq!(
            probe_stacks(&mut fixture, cleanser),
            Some(2),
            "arrange: two stacks, so the first strip cannot be the last"
        );

        // Act: a self-cleanse — friendly to the target, so the `DISPEL_MAGIC` polarity gate lets a
        // NEGATIVE aura through (a hostile purge would take buffs instead). Strength one, twice,
        // so the intermediate drop is observed on its own.
        let magic = i32::try_from(DISPEL_MAGIC).unwrap_or(0);
        fixture
            .map()
            .dispel(cleanser, cleanser, CLEANSE_SPELL, magic, 1);
        assert_eq!(
            seen.load(Ordering::Relaxed),
            DISPEL_UNCALLED,
            "an intermediate stack drop removes no holder, so it names no mode"
        );
        fixture
            .map()
            .dispel(cleanser, cleanser, CLEANSE_SPELL, magic, 1);

        // Assert
        assert_eq!(
            probe_stacks(&mut fixture, cleanser),
            None,
            "arrange check: the dispel actually stripped the holder"
        );
        assert_eq!(
            seen.load(Ordering::Relaxed),
            DispelProbe::code(scripts::AuraRemoveMode::Dispel),
            "the last stack of a dispelled aura reaches the script as AURA_REMOVE_BY_DISPEL"
        );
    }

    /// `SPELL_EFFECT_DISPEL_MECHANIC` names the same mode — it is the other of the two production
    /// callers, and upstream funnels both through the same `ProcessDispelList` /
    /// `EvaluateResultLists` pair, so a mechanic-dispel is a dispel.
    ///
    /// Strength two here, which takes both stacks inside ONE production call: the run crosses the
    /// "not the last stack" boundary internally, so the loop cannot satisfy this by dispatching on
    /// every drop.
    ///
    /// Mutation-checked: passing `Default` from `dispel_mechanic` fails this test and only this
    /// test.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDispelMechanic` (:2512).
    #[tokio::test]
    async fn a_mechanic_dispel_names_the_same_mode_as_a_plain_one() {
        use std::sync::atomic::Ordering;

        // Arrange
        let debuff = dispel_probe_debuff();
        let (mut fixture, seen) = dispel_fixture(&debuff);
        let caster = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        for _ in 0..2 {
            apply_spell_auras(
                fixture.map(),
                caster,
                victim,
                &debuff,
                0,
                spells::ALL_EFFECTS,
            );
        }
        assert_eq!(probe_stacks(&mut fixture, victim), Some(2), "arrange");

        // Act
        fixture
            .map()
            .dispel_mechanic(caster, victim, 0, ROOT_MECHANIC, 2);

        // Assert
        assert_eq!(
            probe_stacks(&mut fixture, victim),
            None,
            "arrange check: the mechanic dispel actually stripped the holder"
        );
        assert_eq!(
            seen.load(Ordering::Relaxed),
            DispelProbe::code(scripts::AuraRemoveMode::Dispel),
            "EffectDispelMechanic names the same mode as EffectDispel"
        );
    }

    /// A dummy-aura spell `id` (effect 0 `APPLY_AURA` of `SPELL_AURA_DUMMY`) lasting the DR row's
    /// six seconds.
    fn dummy_aura(id: u32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect[0] = 6;
        spell.apply_aura[0] = auras::AURA_DUMMY;
        spell.duration_index = DR_DURATION_INDEX;
        spell
    }

    /// A marker aura `id` (`SPELL_AURA_MOD_RESISTANCE`) the follow-up casts below land, so the test
    /// can see they were cast.
    fn marker_aura(id: u32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect[0] = 6;
        spell.apply_aura[0] = 22;
        spell.misc_value[0] = 1;
        spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    fn holds(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> bool {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(unit)
            .iter()
            .any(|aura| aura.spell == spell)
    }

    /// "Self Visual - Sleep Until Cancelled (DND)" (6606 / 16093, 28 `creature_addon` spawns) lays
    /// its holder down asleep and roots it; removal stands it back up, free to move. Submerge
    /// Visual (28819) uses the custom stand state and despawns entry 16236 700 ms later.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (:1463-1531)
    #[tokio::test]
    async fn the_sleep_and_submerge_visuals_set_and_clear_the_stand_state() {
        let sleep = dummy_aura(6606);
        let submerge = dummy_aura(28_819);
        let mut fixture = diminishing_fixture([sleep.clone(), submerge.clone()]);
        let sleeper = fixture.spawn_creature(|_| {});
        let tunneler = fixture.spawn_creature(|c| c.entry = 16_236);
        let stand = |fixture: &mut TestMap, unit: ObjectGuid| match fixture.map().sim.map.get(unit)
        {
            Some(crate::entities::Entity::Creature(c)) => c.stand_state,
            _ => u8::MAX,
        };

        apply_spell_auras(
            fixture.map(),
            sleeper,
            sleeper,
            &sleep,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(stand(&mut fixture, sleeper), 3, "asleep");
        assert!(fixture.map().sim.ai_rooted.contains(&sleeper), "and rooted");
        super::remove_aura(fixture.map(), sleeper, sleep.id);
        assert_eq!(stand(&mut fixture, sleeper), 0, "stood back up");
        assert!(!fixture.map().sim.ai_rooted.contains(&sleeper), "and free");

        apply_spell_auras(
            fixture.map(),
            tunneler,
            tunneler,
            &submerge,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            stand(&mut fixture, tunneler),
            9,
            "the custom (submerged) stand state"
        );
        assert!(
            fixture
                .map()
                .sim
                .respawn
                .pending_despawns
                .iter()
                .any(|&(_, unit)| unit == tunneler),
            "entry 16236 despawns behind its submerge"
        );
    }

    /// Talisman of Ascendance (28200) carries six charges its row does not, and the Net-o-Matic's
    /// dummy (13139) roots its caster too (13138).
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraProcTriggerSpell`
    /// (:3073-3080), `Aura::HandleAuraDummy` (`case 13139`, :1276-1280)
    #[tokio::test]
    async fn ascendance_gets_six_charges_and_the_net_o_matic_roots_its_caster() {
        let mut talisman = dummy_aura(28_200);
        talisman.apply_aura[0] = auras::AURA_PROC_TRIGGER_SPELL;
        let net = dummy_aura(13_139);
        let self_root = marker_aura(13_138);
        let mut fixture = diminishing_fixture([talisman.clone(), net.clone(), self_root.clone()]);
        let gnome = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|_| {});

        apply_spell_auras(
            fixture.map(),
            gnome,
            gnome,
            &talisman,
            0,
            spells::ALL_EFFECTS,
        );
        let charges = fixture
            .map()
            .sim
            .aura
            .book
            .of(gnome)
            .iter()
            .find(|aura| aura.spell == talisman.id)
            .map(|aura| aura.charges);
        assert_eq!(charges, Some(6), "Ascendance holds six charges");

        apply_spell_auras(fixture.map(), gnome, mob, &net, 0, spells::ALL_EFFECTS);
        assert!(
            holds(&mut fixture, gnome, 13_138),
            "the net's caster roots itself"
        );
    }

    /// A unit holding an aura keyed on `PROC_FLAG_HEARTBEAT` raises that proc event on its own
    /// heartbeat, every five seconds: a heartbeat `PROC_TRIGGER_SPELL` aura casts its trigger on the
    /// beat, once per beat however many heartbeat auras the unit holds, and the event always
    /// triggers (no hit outcome is asked of it). Nothing fires before the first beat.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::Heartbeat` (:550-551,
    /// `m_hasHeartbeatProcCounter` → `ProcDamageAndSpell(PROC_FLAG_HEARTBEAT)`),
    /// `Unit::AddSpellAuraHolder` (:4863-4865), classic/src/game/Entities/Object.cpp
    /// `WorldObject::Update` (the 5 s `m_heartBeatTimer`), classic/src/game/Spells/SpellMgr.cpp
    /// `SpellMgr::IsSpellProcEventCanTriggeredBy` (:853, "Always trigger for this")
    #[tokio::test]
    async fn a_heartbeat_proc_aura_procs_on_its_holders_heartbeat() {
        const BEATING: u32 = 90_801;
        const SECOND_BEATING: u32 = 90_802;
        const STACKING_MARK: u32 = 90_803;
        let beating = |id: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect[0] = 6;
            spell.implicit_target_a[0] = spells::TARGET_UNIT_CASTER;
            spell.apply_aura[0] = auras::AURA_PROC_TRIGGER_SPELL;
            spell.effect_trigger_spell[0] = STACKING_MARK;
            spell.proc_flags = spells::PROC_FLAG_HEARTBEAT;
            spell.proc_chance = 100;
            spell
        };
        let mut mark = marker_aura(STACKING_MARK);
        mark.implicit_target_a[0] = spells::TARGET_UNIT_CASTER;
        mark.stack_amount = 10;
        let mut fixture = diminishing_fixture([beating(BEATING), beating(SECOND_BEATING), mark]);
        let unit = fixture.spawn_player(|_| {});
        let start = tokio::time::Instant::now();
        for id in [BEATING, SECOND_BEATING] {
            let template = fixture
                .map()
                .sim
                .spell_store
                .get(id)
                .cloned()
                .expect("the heartbeat aura is in the store");
            apply_spell_auras(fixture.map(), unit, unit, &template, 0, spells::ALL_EFFECTS);
        }
        let stacks = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(unit)
                .iter()
                .find(|aura| aura.spell == STACKING_MARK)
                .map_or(0, |aura| aura.stacks)
        };

        super::tick_aura_heartbeats(fixture.map(), start + std::time::Duration::from_secs(1));
        assert_eq!(stacks(&mut fixture), 0, "no beat has come yet");

        super::tick_aura_heartbeats(fixture.map(), start + std::time::Duration::from_secs(6));
        assert_eq!(
            stacks(&mut fixture),
            2,
            "one heartbeat event procs each heartbeat aura once"
        );

        super::tick_aura_heartbeats(fixture.map(), start + std::time::Duration::from_secs(8));
        assert_eq!(stacks(&mut fixture), 2, "the next beat is five seconds out");

        super::tick_aura_heartbeats(fixture.map(), start + std::time::Duration::from_secs(11));
        assert_eq!(stacks(&mut fixture), 4, "and it beats again");
    }

    /// The removal arms: Frostwhisper's Lifeblood (17189) heals its caster, Ras Frostwhisper, to
    /// full whatever removed it; Itch (25185) has its caster cast 25187 on the holder.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (:1412-1426)
    #[tokio::test]
    async fn lifeblood_heals_ras_and_itch_follows_up_when_they_leave() {
        let lifeblood = dummy_aura(17_189);
        let itch = dummy_aura(25_185);
        // 25187's own shape: a snare (`SPELL_AURA_MOD_DECREASE_SPEED`) on the itching raider.
        let mut follow_up = marker_aura(25_187);
        follow_up.apply_aura[0] = 33;
        follow_up.base_points[0] = -51;
        follow_up.base_dice[0] = 1;
        follow_up.implicit_target_a[0] = spells::TARGET_UNIT_ENEMY;
        let mut fixture = diminishing_fixture([lifeblood.clone(), itch.clone(), follow_up.clone()]);
        let ras = fixture.spawn_creature(|c| {
            c.max_health = 10_000;
            c.health = 2_500;
        });
        let wasp = fixture.spawn_creature(|_| {});
        let raider = fixture.spawn_player(|_| {});

        apply_spell_auras(fixture.map(), ras, ras, &lifeblood, 0, spells::ALL_EFFECTS);
        super::remove_aura(fixture.map(), ras, lifeblood.id);
        let health = fixture
            .map()
            .sim
            .map
            .get(ras)
            .map_or(0, crate::entities::Entity::health);
        assert_eq!(health, 10_000, "Ras returns to full health");

        apply_spell_auras(fixture.map(), wasp, raider, &itch, 0, spells::ALL_EFFECTS);
        super::remove_aura(fixture.map(), raider, itch.id);
        assert!(
            holds(&mut fixture, raider, 25_187),
            "the itch's follow-up lands"
        );
    }

    /// The expiry-only arms: Tranquilizing Poison (24002) running out puts its holder to sleep
    /// (24004), taken off any other way it does not; the Electromagnetic Gigaflux Reactivator's
    /// field (11826) running out has its player caster discharge 11828 at the holder.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicManaLeech`
    /// (:3273-3287), `Aura::HandleAuraDummy` (`case 11826`, :1391-1400)
    #[tokio::test]
    async fn tranquilizing_poison_sleeps_its_holder_only_when_it_runs_out() {
        let poison = dummy_aura(24_002);
        let sleep = marker_aura(24_004);
        let gigaflux = dummy_aura(11_826);
        let mut discharge = marker_aura(11_828);
        discharge.apply_aura[0] = 33;
        discharge.base_points[0] = -51;
        discharge.base_dice[0] = 1;
        discharge.implicit_target_a[0] = spells::TARGET_UNIT_ENEMY;
        let mut fixture = diminishing_fixture([
            poison.clone(),
            sleep.clone(),
            gigaflux.clone(),
            discharge.clone(),
        ]);
        let expired = fixture.spawn_player(|_| {});
        let cleansed = fixture.spawn_player(|p| p.position.x = 3.0);
        let wasp = fixture.spawn_creature(|_| {});
        let start = super::Instant::now();
        for holder in [expired, cleansed] {
            apply_spell_auras(fixture.map(), wasp, holder, &poison, 0, spells::ALL_EFFECTS);
        }
        apply_spell_auras(
            fixture.map(),
            expired,
            wasp,
            &gigaflux,
            0,
            spells::ALL_EFFECTS,
        );

        super::remove_aura(fixture.map(), cleansed, poison.id);
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(u64::from(DR_DURATION_MS) + 500),
        );

        assert!(
            holds(&mut fixture, expired, 24_004),
            "an expired poison sleeps its holder"
        );
        assert!(
            !holds(&mut fixture, cleansed, 24_004),
            "a removed one does not"
        );
        assert!(
            holds(&mut fixture, wasp, 11_828),
            "the expired reactivator field discharges at its holder"
        );
    }

    /// `SpellDuration.dbc` index the diminishing tests hang their crowd control on.
    const DR_DURATION_INDEX: u32 = 1;
    /// The length of that row: Kidney Shot rank 2's six seconds, which halves and quarters exactly.
    const DR_DURATION_MS: u32 = 6_000;

    /// Kidney Shot (408) as the live `spell_template` row carries it: `spellfamilyname = 8`
    /// (rogue), `spellfamilyflags = 2097152`, `mechanic = 12` (STUN), one `APPLY_AURA` effect
    /// holding `SPELL_AURA_MOD_STUN` on a named enemy.
    fn kidney_shot() -> spells::SpellTemplate {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SpellEffectDefines.h (:32)
        const APPLY_AURA: i32 = 6;
        let mut template = spells::SpellTemplate::test_zeroed();
        template.id = 408;
        template.family_name = spells::SPELLFAMILY_ROGUE;
        template.family_flags = 2_097_152;
        template.mechanic = 12;
        template.effect = [APPLY_AURA, 0, 0];
        template.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        template.implicit_target_a = [21, 0, 0];
        template.duration_index = DR_DURATION_INDEX;
        template
    }

    /// A `TestMap` whose `SpellDuration.dbc` backs [`DR_DURATION_INDEX`] with
    /// [`DR_DURATION_MS`].
    fn diminishing_fixture(spells: impl IntoIterator<Item = spells::SpellTemplate>) -> TestMap {
        TestMap::new()
            .with_dbc(|dbc| {
                dbc.spell_durations.rows.push(
                    wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                        id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                            DR_DURATION_INDEX,
                        ),
                        duration: DR_DURATION_MS.cast_signed(),
                        duration_per_level: 0,
                        max_duration: DR_DURATION_MS.cast_signed(),
                    },
                );
            })
            .with_spells(spells)
    }

    /// How long the holder of `spell` on `unit` was actually given, recovered from the pair of
    /// stamps the book writes (`expires_at = applied_at + duration`).
    fn granted_duration(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> Option<u32> {
        let aura = fixture
            .map()
            .sim
            .aura
            .book
            .of(unit)
            .iter()
            .find(|aura| aura.spell == spell)?;
        let expires = aura.expires_at?;
        u32::try_from(expires.duration_since(aura.applied_at).as_millis()).ok()
    }

    /// `SetHeartbeatResist`: the memorised die chance becomes `0.01 × chance × (1 + drLevel)`
    /// percent per beat, every `max(1000, originalDuration / (2 + drLevel))` ms.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::SetHeartbeatResist`
    /// (:6000-6009)
    #[test]
    fn the_heartbeat_schedule_follows_the_chance_duration_and_diminishing_level() {
        let now = super::Instant::now();
        // A 50 s Polymorph on a mob with a 17% resist+miss side: 17% every 25 s.
        let sheep = super::HeartbeatResist::new(1_700, 50_000, 0, now);
        assert!((sheep.chance - 17.0).abs() < 1e-4);
        assert_eq!(sheep.interval, std::time::Duration::from_secs(25));
        // At the second diminishing level the roll doubles and the beat comes every third.
        let second = super::HeartbeatResist::new(1_700, 50_000, 1, now);
        assert!((second.chance - 34.0).abs() < 1e-4);
        assert_eq!(second.interval, std::time::Duration::from_millis(16_666));
        // Never more often than once a second.
        let short = super::HeartbeatResist::new(1_000, 1_500, 0, now);
        assert_eq!(short.interval, std::time::Duration::from_millis(1_000));
    }

    /// A harmful spell with no damage effect (a root here; Polymorph, Fear, Sap and the curses are
    /// the same shape) is NOT exempt from the hit die: upstream only skips it for a spell whose
    /// effect mask is POSITIVE toward the target, and a `TARGET_UNIT_ENEMY` aura is negative. The
    /// port keyed the exemption on "has no damage effect", so crowd control never missed.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2913-2925)
    #[tokio::test]
    async fn a_non_damaging_harmful_spell_still_rolls_the_hit_die() {
        /// `TARGET_UNIT_ENEMY`.
        const TARGET_UNIT_ENEMY: u32 = 6;
        let mut root = kidney_shot();
        root.id = 122;
        root.dmg_class = spells::DAMAGE_CLASS_MAGIC;
        root.school = 4;
        root.mechanic = 0;
        root.family_name = 0;
        root.family_flags = 0;
        root.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        root.apply_aura = [auras::AURA_MOD_ROOT, 0, 0];
        root.attributes = 0;
        assert!(
            !spells::is_offensive(&root),
            "the spell carries no damage effect"
        );
        let mut fixture = diminishing_fixture([root.clone()]);
        // A level-10 caster against a level-63 mob: the magic miss side is nearly the whole die.
        let mage = fixture.spawn_player(|player| player.level = 10);
        let mob = fixture.spawn_creature(|creature| creature.level = 63);

        let missed = (0..200)
            .filter(|_| {
                fixture.map().spell_hit_roll(mage, mob, &root, false).0 != spells::SpellMiss::NONE
            })
            .count();
        assert!(
            missed > 150,
            "the root rolls the magic die and mostly misses, got {missed} of 200"
        );
    }

    /// A `SPELL_ATTR_HEARTBEAT_RESIST` spell's hit roll memorises its die's resist side: a level-60
    /// caster's magic CC against a level-63 mob carries the 17% miss chance as `1700`, and the same
    /// spell without the attribute memorises nothing.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MagicSpellHitResult` (:2883-2885)
    #[tokio::test]
    async fn a_heartbeat_resist_spell_memorises_its_resist_side() {
        /// `TARGET_UNIT_ENEMY`.
        const TARGET_UNIT_ENEMY: u32 = 6;
        let mut nova = kidney_shot();
        nova.id = 122;
        nova.dmg_class = spells::DAMAGE_CLASS_MAGIC;
        nova.school = 4;
        nova.mechanic = 0;
        nova.family_name = 0;
        nova.family_flags = 0;
        nova.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        nova.apply_aura = [auras::AURA_MOD_ROOT, 0, 0];
        nova.attributes = spells::SPELL_ATTR_HEARTBEAT_RESIST;
        let mut plain = nova.clone();
        plain.id = 123;
        plain.attributes = 0;
        let mut fixture = diminishing_fixture([nova.clone(), plain.clone()]);
        let mage = fixture.spawn_player(|player| player.level = 60);
        let mob = fixture.spawn_creature(|creature| creature.level = 63);

        let (_, chance) = fixture.map().spell_hit_roll(mage, mob, &nova, false);
        assert_eq!(
            chance, 1_700,
            "4% + 2% + 11% for the third level of the gap"
        );
        let (_, none) = fixture.map().spell_hit_roll(mage, mob, &plain, false);
        assert_eq!(none, 0, "no attribute, nothing memorised");

        // Through the real cast: the landed root carries a 17%-per-beat schedule. The cast rolls
        // the same 17% miss it memorises, and a missed root lands no schedule at all, so it is
        // cast until one lands (64 straight misses at 17% is ~1e-49).
        let mut beat = None;
        for _ in 0..64 {
            crate::world::cast_state::execute_cast(
                fixture.map(),
                mage,
                nova.id,
                mob,
                0,
                None,
                None,
                true,
            );
            beat = fixture
                .map()
                .sim
                .aura
                .heartbeat_resist
                .get(&(mob, nova.id, mage))
                .copied();
            if beat.is_some() {
                break;
            }
        }
        assert!(
            beat.is_some_and(|beat| (beat.chance - 17.0).abs() < 1e-4),
            "the landed root rolls 17% per beat, got {beat:?}"
        );
    }

    /// A negative holder landed with a memorised chance gets a heartbeat: nothing happens before
    /// the first beat, and at a 100% chance the beat takes the control off.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::DoSpellHitOnUnit` (:1483-1488) →
    /// classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::UpdateHeartbeatResist` (:6011-6037)
    #[tokio::test]
    async fn a_heartbeat_beat_breaks_the_crowd_control_early() {
        /// `TARGET_UNIT_ENEMY` — a harmful holder, as the live Kidney Shot row's polarity is.
        const TARGET_UNIT_ENEMY: u32 = 6;
        let mut stun = kidney_shot();
        stun.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        let mut fixture = diminishing_fixture([stun.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let start = super::Instant::now();
        fixture
            .map()
            .sim
            .cast
            .heartbeat_chances
            .insert(victim, 10_000);
        apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
        fixture.map().sim.cast.heartbeat_chances.clear();
        let stunned = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(victim)
                .iter()
                .any(|aura| aura.spell == stun.id)
        };
        assert!(stunned(&mut fixture), "the stun landed");

        // The beat is every max(1000, 6000 / 2) = 3000 ms.
        super::tick_heartbeat_resists(
            fixture.map(),
            start + std::time::Duration::from_millis(2_500),
        );
        assert!(stunned(&mut fixture), "no beat has come round yet");

        super::tick_heartbeat_resists(
            fixture.map(),
            start + std::time::Duration::from_millis(3_200),
        );
        assert!(
            !stunned(&mut fixture),
            "a 100% beat breaks the stun at 3 s, half its 6 s"
        );
    }

    /// A heartbeat-resist break, and a right-click cancel, reach the aura's script as
    /// `AURA_REMOVE_BY_CANCEL` — not as a default removal.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::UpdateHeartbeatResist`
    /// (:6032, `RemoveSpellAuraHolder(this, AURA_REMOVE_BY_CANCEL)`) and
    /// classic/src/game/Entities/Unit.cpp `Unit::RemoveAurasDueToSpellByCancel` (:5098-5107)
    #[tokio::test]
    async fn a_heartbeat_break_and_a_cancel_reach_the_script_as_cancel() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        /// `TARGET_UNIT_ENEMY` / `TARGET_UNIT_FRIEND`.
        const TARGET_UNIT_ENEMY: u32 = 6;
        const TARGET_UNIT_FRIEND: u32 = 21;
        const BUFF: u32 = 1126;
        /// Records whether the aura left as a cancel.
        struct CancelProbe(Arc<AtomicBool>);
        impl scripts::AuraScript for CancelProbe {
            fn on_remove(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
                mode: scripts::AuraRemoveMode,
                _eff_index: usize,
            ) {
                self.0
                    .store(mode == scripts::AuraRemoveMode::Cancel, Ordering::Relaxed);
            }
        }
        let mut stun = kidney_shot();
        stun.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.id = BUFF;
        buff.effect = [6, 0, 0];
        buff.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        buff.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
        let stun_seen = Arc::new(AtomicBool::new(false));
        let buff_seen = Arc::new(AtomicBool::new(false));
        let mut fixture = diminishing_fixture([stun.clone(), buff.clone()]).with_aura_scripts([
            (
                stun.id,
                Box::new(CancelProbe(Arc::clone(&stun_seen))) as Box<dyn scripts::AuraScript>,
            ),
            (
                BUFF,
                Box::new(CancelProbe(Arc::clone(&buff_seen))) as Box<dyn scripts::AuraScript>,
            ),
        ]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        let start = super::Instant::now();
        fixture
            .map()
            .sim
            .cast
            .heartbeat_chances
            .insert(victim, 10_000);
        apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
        fixture.map().sim.cast.heartbeat_chances.clear();
        super::tick_heartbeat_resists(
            fixture.map(),
            start + std::time::Duration::from_millis(3_200),
        );
        assert!(
            stun_seen.load(Ordering::Relaxed),
            "a heartbeat break is AURA_REMOVE_BY_CANCEL"
        );

        apply_spell_auras(fixture.map(), rogue, rogue, &buff, 0, spells::ALL_EFFECTS);
        super::cancel_aura(fixture.map(), rogue, BUFF);
        assert!(
            buff_seen.load(Ordering::Relaxed),
            "a right-click cancel is AURA_REMOVE_BY_CANCEL"
        );
    }

    /// A mind-controlled or possessed player cannot right-click his own buffs off:
    /// `HandleCancelAuraOpcode` returns while the player carries `UNIT_FLAG_POSSESSED` or has a
    /// charmer. Once free, the same cancel removes the buff.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelAuraOpcode`
    /// (:435-437 — "cant remove any auras while possessed")
    #[tokio::test]
    async fn a_charmed_player_cannot_cancel_his_own_buff() {
        /// `SPELL_AURA_MOD_STAT`.
        const MOD_STAT: u32 = 29;
        const BUFF: u32 = 90_208;
        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.id = BUFF;
        buff.effect = [6, 0, 0];
        buff.apply_aura = [MOD_STAT, 0, 0];
        buff.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];
        let mut fixture = diminishing_fixture([buff.clone()]);
        let player = fixture.spawn_player(|_| {});
        let charmer = fixture.spawn_creature(|_| {});
        apply_spell_auras(fixture.map(), player, player, &buff, 0, spells::ALL_EFFECTS);
        let now = super::Instant::now();
        fixture.map().sim.controlled.insert(
            player,
            crate::pets::Controlled {
                owner: charmer,
                command: crate::pets::COMMAND_FOLLOW,
                react: crate::pets::REACT_DEFENSIVE,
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
                mode_flags: crate::pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: crate::pets::Aspect::Charmed(crate::pets::Charmed {
                    original_faction: 1,
                    possess: false,
                    advertised: true,
                    start_position: None,
                }),
            },
        );
        let holds = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(player)
                .iter()
                .any(|aura| aura.spell == BUFF)
        };
        assert!(holds(&mut fixture), "the buff landed");

        super::cancel_aura(fixture.map(), player, BUFF);
        assert!(holds(&mut fixture), "a charmed player's cancel is ignored");

        fixture.map().sim.controlled.remove(player);
        super::cancel_aura(fixture.map(), player, BUFF);
        assert!(!holds(&mut fixture), "once free, the cancel lands");
    }

    /// A negative aura is not click-cancelable — except, for a player whose client is driving a
    /// possessed unit (not its own self-mover), an aura of a spell that applies
    /// `SPELL_AURA_MOD_POSSESS` / `_MOD_POSSESS_PET`: the possessor can drop the caster-side half
    /// of his own possession (Mind Control 11446's effect-1 dummy on its caster). A negative
    /// non-possess aura stays, and so does a possess one while the player moves itself.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelAuraOpcode`
    /// (:439-462 — "ignore for remote control state" / "except own aura spells")
    #[tokio::test]
    async fn a_possessing_player_may_cancel_only_his_negative_possess_aura() {
        /// `SPELL_AURA_MOD_POSSESS`, `SPELL_AURA_MOD_STUN`.
        const MOD_POSSESS: u32 = 2;
        const MOD_STUN: u32 = 12;
        const POSSESS: u32 = 90_209;
        const STUN: u32 = 90_210;
        let mut possess = spells::SpellTemplate::test_zeroed();
        possess.id = POSSESS;
        // 11446's shape: the possession on the enemy, a dummy on the caster. `TARGET_UNIT_ENEMY`
        // makes it hostile, so the caster's holder takes a negative slot.
        possess.effect = [6, 6, 0];
        possess.apply_aura = [MOD_POSSESS, 4, 0];
        possess.implicit_target_a = [6, spells::TARGET_UNIT_CASTER, 0];
        let mut stun = spells::SpellTemplate::test_zeroed();
        stun.id = STUN;
        stun.effect = [6, 0, 0];
        stun.apply_aura = [MOD_STUN, 0, 0];
        stun.implicit_target_a = [6, 0, 0];
        let mut fixture = diminishing_fixture([possess.clone(), stun.clone()]);
        let player = fixture.spawn_player(|_| {});
        let enemy = fixture.spawn_creature(|_| {});
        let thrall = fixture.spawn_creature(|_| {});
        apply_spell_auras(fixture.map(), player, player, &possess, 0, 0b010);
        apply_spell_auras(fixture.map(), enemy, player, &stun, 0, spells::ALL_EFFECTS);
        let holds = |fixture: &mut TestMap, spell: u32| {
            fixture
                .map()
                .sim
                .aura
                .book
                .of(player)
                .iter()
                .any(|aura| aura.spell == spell && !aura.is_positive())
        };
        assert!(
            holds(&mut fixture, POSSESS),
            "the possess aura landed negative"
        );
        assert!(holds(&mut fixture, STUN), "the stun landed negative");

        super::cancel_aura(fixture.map(), player, POSSESS);
        assert!(
            holds(&mut fixture, POSSESS),
            "a self-moving player cannot cancel a negative aura"
        );

        let now = super::Instant::now();
        fixture.map().sim.controlled.insert(
            thrall,
            crate::pets::Controlled {
                owner: player,
                command: crate::pets::COMMAND_FOLLOW,
                react: crate::pets::REACT_DEFENSIVE,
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
                mode_flags: crate::pets::mode::DEFAULT,
                name_timestamp: 0,
                aspect: crate::pets::Aspect::Charmed(crate::pets::Charmed {
                    original_faction: 1,
                    possess: true,
                    advertised: true,
                    start_position: None,
                }),
            },
        );
        super::cancel_aura(fixture.map(), player, STUN);
        assert!(
            holds(&mut fixture, STUN),
            "a possessing player still cannot cancel a negative non-possess aura"
        );
        super::cancel_aura(fixture.map(), player, POSSESS);
        assert!(
            !holds(&mut fixture, POSSESS),
            "a possessing player cancels his own negative possess aura"
        );
    }

    /// The whole ladder, driven through the real application path: the first Kidney Shot lasts its
    /// full six seconds, the second three, the third one and a half, and the fourth does not land at
    /// all. Kidney Shot's group is `DRTYPE_ALL`, so this holds against a creature victim too.
    ///
    /// Before this, `diminish_group` was pinned on the holder and read by exactly one place — the
    /// no-stack uniqueness pass — so every repeat crowd control landed at full duration forever.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyDiminishingToDuration` (:8863) +
    /// `Unit::GetDiminishing` (:8813) + `Unit::IncrDiminishing` (:8841)
    #[tokio::test]
    async fn a_repeated_kidney_shot_halves_then_quarters_then_does_not_land() {
        // Arrange
        let stun = kidney_shot();
        let mut fixture = diminishing_fixture([stun.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act / Assert — four casts, each read as it lands and then let go of, which is what puts
        // the group's stack back down and starts its 15-second window.
        let mut granted = Vec::new();
        for _ in 0..4 {
            apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
            granted.push(granted_duration(&mut fixture, victim, stun.id));
            super::remove_aura(fixture.map(), victim, stun.id);
        }

        assert_eq!(
            granted,
            vec![Some(6_000), Some(3_000), Some(1_500), None],
            "full, half, quarter, immune — and the immune cast leaves no holder at all"
        );
    }

    /// The immune cast must not take the standing crowd control with it. Upstream settles the
    /// diminishing verdict in `AddUnitTarget`, ahead of `AddSpellAuraHolder`'s no-stack pass, so a
    /// refused re-cast never reaches the code that would displace the holder already on the victim.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1027-1036), which runs
    /// before `Spell::DoSpellHitOnUnit` (:1443) builds the holder
    #[tokio::test]
    async fn a_diminished_out_recast_leaves_the_standing_stun_alone() {
        // Arrange — three casts take the group to immune, with the third stun still holding.
        let stun = kidney_shot();
        let mut fixture = diminishing_fixture([stun.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});
        for _ in 0..3 {
            apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
        }
        assert_eq!(
            granted_duration(&mut fixture, victim, stun.id),
            Some(1_500),
            "arrange: the third stun is on and quartered"
        );

        // Act — a fourth cast, which the ladder refuses.
        apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);

        // Assert — the third stun is untouched, not stripped by the refused application.
        assert_eq!(
            granted_duration(&mut fixture, victim, stun.id),
            Some(1_500),
            "the refused cast neither shortens nor removes the stun already standing"
        );
    }

    /// `SpellDuration.dbc` index whose base and max differ, so combo points have headroom to scale.
    const COMBO_DURATION_INDEX: u32 = 2;

    /// A `TestMap` whose `SpellDuration.dbc` backs [`DR_DURATION_INDEX`] like
    /// [`diminishing_fixture`] and [`COMBO_DURATION_INDEX`] with a row of `base`..`max` ms.
    fn combo_duration_fixture(
        base: u32,
        max: u32,
        spells: impl IntoIterator<Item = spells::SpellTemplate>,
    ) -> TestMap {
        use wow_dbc::vanilla_tables::spell_duration::{SpellDurationKey, SpellDurationRow};
        TestMap::new()
            .with_dbc(|dbc| {
                dbc.spell_durations.rows.push(SpellDurationRow {
                    id: SpellDurationKey::new(DR_DURATION_INDEX),
                    duration: DR_DURATION_MS.cast_signed(),
                    duration_per_level: 0,
                    max_duration: DR_DURATION_MS.cast_signed(),
                });
                dbc.spell_durations.rows.push(SpellDurationRow {
                    id: SpellDurationKey::new(COMBO_DURATION_INDEX),
                    duration: base.cast_signed(),
                    duration_per_level: 0,
                    max_duration: max.cast_signed(),
                });
            })
            .with_spells(spells)
    }

    /// `CalculateSpellDuration` takes the combo-point scaling (and the duration spellmods) only
    /// when the spell does NOT carry `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS`: such a spell lasts
    /// its base duration however many points the player caster holds.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `CalculateSpellDuration` (:80)
    #[tokio::test]
    async fn an_ignore_caster_modifiers_aura_takes_no_combo_point_scaling() {
        // Arrange — a 6 s .. 16 s aura in no diminishing group, flagged to ignore the caster.
        let mut spell = kidney_shot();
        spell.id = 60_001;
        spell.mechanic = 0;
        spell.family_name = 0;
        spell.family_flags = 0;
        spell.duration_index = COMBO_DURATION_INDEX;
        spell.attributes_ex3 = spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS;
        let mut fixture = combo_duration_fixture(6_000, 16_000, [spell.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act — landed with five combo points.
        apply_spell_auras(fixture.map(), rogue, victim, &spell, 5, spells::ALL_EFFECTS);

        // Assert
        assert_eq!(
            granted_duration(&mut fixture, victim, spell.id),
            Some(6_000),
            "the caster's combo points do not stretch an IGNORE_CASTER_MODIFIERS aura"
        );
    }

    /// The diminishing verdict reads the same `CalculateSpellDuration`: an
    /// `IGNORE_CASTER_MODIFIERS` stun whose base duration is zero has no positive duration however
    /// many combo points its player caster holds, so `AddUnitTarget` never consults the ladder and
    /// the target is not struck immune.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1022-1038) over
    /// classic/src/game/Spells/SpellMgr.cpp `CalculateSpellDuration` (:80)
    #[tokio::test]
    async fn an_ignore_caster_modifiers_spell_with_no_base_duration_is_not_diminished_away() {
        // Arrange — three Kidney Shots take the creature's stun ladder to immune.
        let stun = kidney_shot();
        let mut sibling = kidney_shot();
        sibling.id = 60_002;
        sibling.duration_index = COMBO_DURATION_INDEX;
        sibling.attributes_ex3 = spells::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS;
        let mut fixture = combo_duration_fixture(0, 6_000, [stun.clone(), sibling.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|unit| {
            unit.faction = 21;
            unit.position.x = 3.0;
        });
        for _ in 0..3 {
            apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
            super::remove_aura(fixture.map(), victim, stun.id);
        }
        assert!(
            super::diminished_to_immunity(fixture.map(), rogue, victim, &stun, false),
            "arrange: the ladder is at immune for a positive-duration stun"
        );
        fixture.map().sim.combo.insert(rogue, (victim, 5));

        // Act
        let immune = super::diminished_to_immunity(fixture.map(), rogue, victim, &sibling, false);

        // Assert
        assert!(
            !immune,
            "a zero base duration stays zero: combo points never scale an IGNORE_CASTER_MODIFIERS spell"
        );
    }

    /// A victim the ladder has already made immune loses every aura effect from its
    /// `effectHitMask` while the cast gathers its targets, so an all-aura crowd control is the
    /// `SMSG_SPELL_GO`'s `SPELL_MISS_IMMUNE2` miss — not a hit whose aura then quietly fails.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1022-1038) +
    /// `Spell::WriteSpellGoTargets` (:4070-4079)
    #[tokio::test]
    async fn a_cast_diminished_to_immunity_is_listed_immune2_in_the_spell_go() {
        // Arrange — three Kidney Shots take the creature's stun ladder to immune.
        let mut stun = kidney_shot();
        stun.implicit_target_a = [6, 0, 0];
        stun.attributes_ex3 = spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        let mut fixture = diminishing_fixture([stun.clone()]);
        let rogue = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|unit| {
            unit.faction = 21;
            unit.position.x = 3.0;
        });
        for _ in 0..3 {
            apply_spell_auras(fixture.map(), rogue, victim, &stun, 0, spells::ALL_EFFECTS);
            super::remove_aura(fixture.map(), victim, stun.id);
        }
        let _ = fixture.drain_packets(rogue);

        // Act
        crate::world::cast_state::execute_cast(
            fixture.map(),
            rogue,
            stun.id,
            victim,
            0,
            None,
            None,
            false,
        );

        // Assert
        let gos: Vec<_> = fixture
            .drain_packets(rogue)
            .into_iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_SPELL_GO =>
                {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == stun.id => {
                            Some((go.hits, go.misses))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            gos,
            vec![(
                Vec::new(),
                vec![(victim.raw(), spells::SpellMiss::IMMUNE2.get())]
            )],
            "the diminished-away victim is an IMMUNE2 miss, not a hit"
        );
        assert_eq!(
            granted_duration(&mut fixture, victim, stun.id),
            None,
            "and no stun lands"
        );
    }

    /// A spell in no diminishing group is untouched however often it lands: Corruption (172) carries
    /// no mechanic and none of the warlock family bits the table looks at, so its group is
    /// `DIMINISHING_NONE` and its duration never moves.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ApplyDiminishingToDuration`'s
    /// `group == DIMINISHING_NONE` early-out (:8865)
    #[tokio::test]
    async fn a_spell_outside_every_diminishing_group_keeps_its_full_duration() {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SpellEffectDefines.h (:32)
        const APPLY_AURA: i32 = 6;
        /// `SPELL_AURA_PERIODIC_DAMAGE`. upstream: SpellAuraDefines.h
        const PERIODIC_DAMAGE: u32 = 3;

        // Arrange — Corruption's live row: family 5, flags 2, mechanic 0.
        let mut corruption = spells::SpellTemplate::test_zeroed();
        corruption.id = 172;
        corruption.family_name = 5;
        corruption.family_flags = 2;
        corruption.effect = [APPLY_AURA, 0, 0];
        corruption.apply_aura = [PERIODIC_DAMAGE, 0, 0];
        corruption.amplitude = [3_000, 0, 0];
        corruption.implicit_target_a = [21, 0, 0];
        corruption.duration_index = DR_DURATION_INDEX;
        assert_eq!(
            spells::diminishing_group_for_spell(&corruption, false),
            spells::DiminishingGroup::None,
            "arrange: Corruption really is outside the table"
        );
        let mut fixture = diminishing_fixture([corruption.clone()]);
        let warlock = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act / Assert — four applications, all full length.
        let mut granted = Vec::new();
        for _ in 0..4 {
            apply_spell_auras(
                fixture.map(),
                warlock,
                victim,
                &corruption,
                0,
                spells::ALL_EFFECTS,
            );
            granted.push(granted_duration(&mut fixture, victim, corruption.id));
        }

        assert_eq!(
            granted,
            vec![Some(6_000); 4],
            "a spell with no diminishing group never shortens"
        );
    }

    /// A `DRTYPE_PLAYER` group does nothing at all outside PvP: Polymorph (118) on a mob is six
    /// seconds every single time, while the same spell between two players walks the ladder. This is
    /// the restriction `IsSubjectToDiminishingLevels` imposes, and getting it backwards would make
    /// every PvE crowd control chain break after three casts.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `IsSubjectToDiminishingLevels` (:2779)
    #[tokio::test]
    async fn a_player_only_group_never_diminishes_on_a_creature_victim() {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SpellEffectDefines.h (:32)
        const APPLY_AURA: i32 = 6;

        // Arrange — Polymorph's live row: mechanic 17, family 3 (mage).
        let mut sheep = spells::SpellTemplate::test_zeroed();
        sheep.id = 118;
        sheep.family_name = 3;
        sheep.family_flags = 3_238_264_832;
        sheep.mechanic = 17;
        sheep.effect = [APPLY_AURA, 0, 0];
        sheep.apply_aura = [auras::AURA_MOD_CONFUSE, 0, 0];
        sheep.implicit_target_a = [21, 0, 0];
        sheep.duration_index = DR_DURATION_INDEX;
        assert_eq!(
            spells::diminishing_group_for_spell(&sheep, false),
            spells::DiminishingGroup::Polymorph,
            "arrange"
        );
        let mut fixture = diminishing_fixture([sheep.clone()]);
        let mage = fixture.spawn_player(|_| {});
        let victim = fixture.spawn_creature(|_| {});

        // Act / Assert
        let mut granted = Vec::new();
        for _ in 0..4 {
            apply_spell_auras(fixture.map(), mage, victim, &sheep, 0, spells::ALL_EFFECTS);
            granted.push(granted_duration(&mut fixture, victim, sheep.id));
        }

        assert_eq!(
            granted,
            vec![Some(6_000); 4],
            "sheeping a mob is full length forever — the group is PvP-only"
        );
    }

    /// Applies one aura directly into the book — the periodic-tick tests' seam, bypassing the
    /// cast pipeline so the tick under test is the only moving part.
    fn book_apply(
        fixture: &mut TestMap,
        holder: ObjectGuid,
        caster: ObjectGuid,
        template: &spells::SpellTemplate,
        rolled: [(u32, u32); 3],
        start: super::Instant,
    ) {
        fixture.map().sim.aura.book.apply(
            &auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: holder,
                caster,
                spell: template,
                positive: false,
                duration_ms: 60_000,
                rolled,
                caster_level: 60,
                stacks_across_casters: true,
                cast_item: None,
                triggered_by: None,
                diminish_group: spells::DiminishingGroup::None,
            },
            start.into_std(),
        );
    }

    /// Whether `holder` currently carries `spell`'s aura in the book.
    fn holds_aura(fixture: &mut TestMap, holder: ObjectGuid, spell: u32) -> bool {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(holder)
            .iter()
            .any(|aura| aura.spell == spell)
    }

    /// The Tame Beast channel's tick tames through the HUNTER, and the tame gate refuses on the
    /// real chain. The 1515 periodic-trigger aura sits on the BEAST; before the redirect the tick
    /// executed the 13535 dummy as `beast → beast` and `tame_creature` bailed silently on the
    /// non-player "hunter" — a 20-second channel that never tamed. The bound `AuraScript`
    /// (mirroring `TameBeastChannel`, bound in `content::spells::hunter`) casts the dummy from the
    /// aura's caster at the holder; the dummy's tame then runs `tame_creature_refusal`, which is
    /// where a non-hunter caster gets `PETTAME_UNITSCANTTAME` — upstream reaches that arm through
    /// the triggered 13481's own `CheckCast`, so the refusal must fire on this chain, not only in
    /// `begin_cast`.
    ///
    /// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Hunter.cpp
    /// `TameBeastChannel::OnPeriodicTrigger` + `TameBeastDummy` over
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5338-5389)
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one arrange-act-assert closure run for a hunter and a non-hunter"
    )]
    async fn the_tame_channel_tick_tames_through_the_hunter_and_refuses_a_non_hunter() {
        /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
        const PERIODIC_TRIGGER: u32 = 23;
        /// `SPELL_EFFECT_DUMMY`.
        const DUMMY: i32 = 3;
        const TAME_CHANNEL: u32 = 1515;
        const TAME_DUMMY: u32 = 13_535;
        const CLASS_HUNTER: u8 = 3;
        const CLASS_MAGE: u8 = 8;
        const PETTAME_UNITSCANTTAME: u8 = 6;
        const BEAST_ENTRY: u32 = 1120;

        /// The engine-side mirror of `TameBeastChannel::on_periodic_trigger` (the content crate is
        /// not visible from here): the hunter casts the tame dummy at himself, and the dummy's arm
        /// resolves the channel object.
        struct TameRedirectProbe(std::sync::Arc<std::sync::atomic::AtomicU32>);
        impl scripts::AuraScript for TameRedirectProbe {
            fn periodic_trigger_action(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _caster: ObjectGuid,
            ) -> scripts::PeriodicTriggerAction {
                scripts::PeriodicTriggerAction::Suppress
            }

            fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                ctx.creature_cast_triggered(caster, caster, TAME_DUMMY);
            }
        }

        let run = |class: u8| {
            let mut channel = spells::SpellTemplate::test_zeroed();
            channel.id = TAME_CHANNEL;
            channel.apply_aura = [PERIODIC_TRIGGER, 0, 0];
            channel.effect_trigger_spell = [TAME_DUMMY, 0, 0];
            channel.amplitude = [1_000, 0, 0];
            let mut dummy = spells::SpellTemplate::test_zeroed();
            dummy.id = TAME_DUMMY;
            dummy.effect = [DUMMY, 0, 0];
            // `EffectImplicitTargetA1 = 1` (TARGET_UNIT_CASTER), as the live 13535 row carries.
            dummy.implicit_target_a = [1, 0, 0];
            let ticked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
            let mut fixture = TestMap::new()
                .with_aura_scripts([(
                    TAME_CHANNEL,
                    Box::new(TameRedirectProbe(std::sync::Arc::clone(&ticked)))
                        as Box<dyn scripts::AuraScript>,
                )])
                .with_spells([channel.clone(), dummy]);
            let caster = fixture.spawn_player(|player| {
                player.class = class;
                player.level = 40;
            });
            let beast = fixture.spawn_creature(|creature| {
                creature.entry = BEAST_ENTRY;
                creature.level = 39;
                creature.creature_type = 1; // beast
                creature.family = 1; // Wolf
                creature.type_flags = 0x1; // tameable
            });
            let start = super::Instant::now();
            book_apply(
                &mut fixture,
                beast,
                caster,
                &channel,
                [(PERIODIC_TRIGGER, TAME_DUMMY), (0, 0), (0, 0)],
                start,
            );
            // The live channel the dummy reads its channel object off — still up at tick time,
            // since `process_auras` runs before `tick_spell_channels` completes it.
            fixture.map().sim.cast.channels.insert(
                caster,
                super::super::cast_state::SpellChannel {
                    spell: TAME_CHANNEL,
                    target: beast,
                    ends_at: start + std::time::Duration::from_secs(1),
                    interrupt_flags: 0,
                    pushback: false,
                    pushbacks: 0,
                    triggered: false,
                    struck: Vec::new(),
                    quest_targets: Vec::new(),
                    finish: None,
                },
            );
            let _ = fixture.drain_packets(caster);

            // Act: one tick past the amplitude — the channel's tame moment.
            super::process_auras(
                fixture.map(),
                start + std::time::Duration::from_millis(1_100),
            );

            assert_eq!(
                ticked.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "the channel aura's periodic trigger must reach the bound script"
            );
            let tamed = fixture.map().sim.tamed_entry.get(&caster).copied();
            let failure = fixture
                .drain_packets(caster)
                .iter()
                .find_map(|packet| match packet {
                    crate::world::Outgoing::Packet { opcode, body }
                        if *opcode == wire::opcodes::SMSG_PET_TAME_FAILURE =>
                    {
                        body.first().copied()
                    }
                    _ => None,
                });
            (tamed, failure)
        };

        // A hunter's completed channel tames the beast (the entry is remembered for Call Pet).
        assert_eq!(
            run(CLASS_HUNTER),
            (Some(BEAST_ENTRY), None),
            "the redirected tick tames through the hunter, with no failure byte"
        );
        // A non-hunter's chain reaches the SAME gate the direct 13481 cast does.
        assert_eq!(
            run(CLASS_MAGE),
            (None, Some(PETTAME_UNITSCANTTAME)),
            "the refusal fires on the real chain and answers PETTAME_UNITSCANTTAME"
        );
    }

    /// A Mend Pet heal tick is a proc event on the CASTER: the hunter's scripted Improved Mend Pet
    /// aura hears it through the scripted-proc walk, gated by its `spell_proc_event` row
    /// (`procFlags = 0x40000` masked to the Mend Pet family) — and a foreign-family `HoT` tick does
    /// NOT reach it. Before this, no periodic tick dispatched any proc at all, so the talent was
    /// unreachable.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (the heal arm's
    /// `ProcDamageAndSpell` tail) over `Unit::IsTriggeredAtSpellProcEvent`
    #[tokio::test]
    #[expect(
        clippy::too_many_lines,
        reason = "one three-aura fixture, then one act/assert per proc gate (family, full-health)"
    )]
    async fn a_mend_pet_tick_procs_the_scripted_talent_and_a_foreign_hot_does_not() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        /// `SPELL_AURA_PERIODIC_HEAL`.
        const PERIODIC_HEAL: u32 = 8;
        /// `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS` — the talent's carrier aura.
        const OVERRIDE_CLASS_SCRIPTS: u32 = 112;
        const MEND_PET: u32 = 136;
        const RENEW: u32 = 139;
        const IMPROVED_MEND_PET: u32 = 19_572;
        /// The Mend Pet `SpellFamilyFlags` bit the proc-event row masks to.
        const MEND_PET_FAMILY_FLAG: u64 = 0x0080_0000;

        struct ProcProbe(Arc<AtomicU32>);
        impl scripts::AuraScript for ProcProbe {
            fn on_proc(
                &self,
                _ctx: &mut ScriptCtx<'_>,
                _other: ObjectGuid,
                _info: scripts::ProcInfo,
            ) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                true
            }
        }

        let mut mend = spells::SpellTemplate::test_zeroed();
        mend.id = MEND_PET;
        mend.family_name = spells::SPELLFAMILY_HUNTER;
        mend.family_flags = MEND_PET_FAMILY_FLAG;
        mend.apply_aura = [PERIODIC_HEAL, 0, 0];
        mend.amplitude = [1_000, 0, 0];
        // The control: a priest-family HoT, identical shape, wrong family for the row's mask.
        let mut renew = spells::SpellTemplate::test_zeroed();
        renew.id = RENEW;
        renew.family_name = spells::SPELLFAMILY_PRIEST;
        renew.family_flags = 0x40;
        renew.apply_aura = [PERIODIC_HEAL, 0, 0];
        renew.amplitude = [1_000, 0, 0];
        // The talent: `procchance = 101` (always) and no `procflags` of its own — only the
        // `spell_proc_event` row below makes it fire, exactly the live rows' shape.
        let mut talent = spells::SpellTemplate::test_zeroed();
        talent.id = IMPROVED_MEND_PET;
        talent.proc_chance = 101;
        talent.apply_aura = [OVERRIDE_CLASS_SCRIPTS, 0, 0];

        let fired = Arc::new(AtomicU32::new(0));
        let mut fixture = TestMap::new().with_aura_scripts([(
            IMPROVED_MEND_PET,
            Box::new(ProcProbe(Arc::clone(&fired))) as Box<dyn scripts::AuraScript>,
        )]);
        let mut store =
            spells::SpellStore::from_templates([mend.clone(), renew.clone(), talent.clone()]);
        // The live row: `(19572, 0, 9, 8388608, 8388608, 8388608, 262144, 0, 0, 0, 0)`.
        // upstream: the `spell_proc_event` table.
        store.insert_proc_event(
            IMPROVED_MEND_PET,
            spells::SpellProcEvent {
                school_mask: 0,
                spell_family_name: spells::SPELLFAMILY_HUNTER,
                spell_family_mask: [MEND_PET_FAMILY_FLAG; 3],
                proc_flags: spells::PROC_FLAG_DEAL_HARMFUL_PERIODIC,
                proc_ex: 0,
                ppm_rate: 0.0,
                custom_chance: 0.0,
                cooldown: 0,
            },
        );
        fixture.map().sim.spell_store = std::sync::Arc::new(store);
        let hunter = fixture.spawn_player(|player| {
            player.class = 3;
            player.level = 40;
        });
        let pet = fixture.spawn_creature(|creature| {
            creature.max_health = 5_000;
            creature.health = 1_000;
        });
        let start = super::Instant::now();
        book_apply(
            &mut fixture,
            hunter,
            hunter,
            &talent,
            [(OVERRIDE_CLASS_SCRIPTS, 15), (0, 0), (0, 0)],
            start,
        );
        book_apply(
            &mut fixture,
            pet,
            hunter,
            &mend,
            [(PERIODIC_HEAL, 50), (0, 0), (0, 0)],
            start,
        );
        book_apply(
            &mut fixture,
            pet,
            hunter,
            &renew,
            [(PERIODIC_HEAL, 50), (0, 0), (0, 0)],
            start,
        );

        // Act: one tick of both HoTs.
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(1_100),
        );

        // Exactly the Mend Pet tick reached the script — the Renew tick fails the row's
        // family gate.
        assert_eq!(
            fired.load(Ordering::SeqCst),
            1,
            "one Mend Pet tick = one scripted proc; the foreign-family HoT must not proc it"
        );

        // A full-health pet's tick procs nothing: upstream breaks out of the heal arm before its
        // proc tail when `GetHealth() == GetMaxHealth()` — a topped-off Mend Pet does not cleanse.
        if let Some(crate::entities::Entity::Creature(creature)) =
            fixture.map().sim.map.get_mut(pet)
        {
            creature.health = creature.max_health;
        }
        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(2_100),
        );
        assert_eq!(
            fired.load(Ordering::SeqCst),
            1,
            "a gainless (full-health) tick must not proc the talent"
        );
    }

    /// Bestial Wrath (19574) carries its pet immunity package: the four boost spells land on the
    /// holder as the aura is applied and leave with it. Before this the carrier applied alone and
    /// the pet was never CC-immune.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::HandleSpellSpecificBoosts`
    /// (:5599-5651, the `case 19574` arm)
    #[tokio::test]
    async fn bestial_wrath_carries_its_pet_immunity_package() {
        /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_DUMMY` — inert carriers for the test.
        const APPLY_AURA: i32 = 6;
        const AURA_DUMMY: u32 = 4;
        const BESTIAL_WRATH: u32 = 19_574;
        const BOOSTS: [u32; 4] = [24_395, 24_396, 24_397, 26_592];

        let template = |id: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [APPLY_AURA, 0, 0];
            spell.apply_aura = [AURA_DUMMY, 0, 0];
            // TARGET_UNIT_CASTER, as the live boost rows carry.
            spell.implicit_target_a = [1, 0, 0];
            // The reference reaches the `case 19574` arm only from the `SPELLFAMILY_HUNTER` arm of
            // its family switch, so the carrier must advertise that family.
            spell.family_name = spells::SPELLFAMILY_HUNTER;
            spell
        };
        let mut fixture = TestMap::new().with_spells(
            std::iter::once(BESTIAL_WRATH)
                .chain(BOOSTS)
                .map(template)
                .collect::<Vec<_>>(),
        );
        let pet = fixture.spawn_creature(|_| {});

        // Act: the carrier lands (the GM-path `add_aura` drives the same `apply_spell_auras`
        // funnel the cast landing does).
        super::add_aura(fixture.map(), pet, BESTIAL_WRATH);
        for boost in BOOSTS {
            assert!(
                holds_aura(&mut fixture, pet, boost),
                "boost {boost} must ride the carrier in"
            );
        }

        // Act: the carrier leaves.
        super::remove_aura(fixture.map(), pet, BESTIAL_WRATH);
        for boost in BOOSTS {
            assert!(
                !holds_aura(&mut fixture, pet, boost),
                "boost {boost} must leave with the carrier"
            );
        }
    }

    /// A mage polymorph carries the hidden 12939 heal, which ticks a tenth of the sheep's maximum
    /// health every second and leaves the instant the sheep breaks; a `SPELLFAMILY_GENERIC`
    /// mechanic-17 costume carries nothing, because the reference's mechanic test sits behind a
    /// family switch whose other arms all `return`. Before this a polymorphed unit never healed.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp
    /// `SpellAuraHolder::HandleSpellSpecificBoosts` (:5590-5622) + `Aura::HandlePeriodicHeal`
    /// (:3155, `case 12939`)
    #[tokio::test]
    async fn a_mage_polymorph_regenerates_its_victim_but_a_generic_costume_does_not() {
        /// `SPELL_EFFECT_APPLY_AURA`, `SPELL_AURA_MOD_CONFUSE` (the polymorph's own effect) and
        /// `SPELL_AURA_PERIODIC_HEAL`.
        const APPLY_AURA: i32 = 6;
        const MOD_CONFUSE: u32 = 17;
        const PERIODIC_HEAL: u32 = 8;
        /// Polymorph rank 1 (`SPELLFAMILY_MAGE`) and the Leper Gnome Costume
        /// (`SPELLFAMILY_GENERIC`) — both `Mechanic = 17`.
        const POLYMORPH: u32 = 118;
        const COSTUME: u32 = 24_712;

        let polymorph_like = |id: u32, family: u32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [APPLY_AURA, 0, 0];
            spell.apply_aura = [MOD_CONFUSE, 0, 0];
            // TARGET_UNIT_ENEMY.
            spell.implicit_target_a = [6, 0, 0];
            spell.family_name = family;
            spell.mechanic = super::MECHANIC_POLYMORPH;
            spell
        };
        // The live 12939: a permanent 1 s periodic heal on the caster, base points 0.
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.id = super::POLYMORPH_HEAL;
        heal.effect = [APPLY_AURA, 0, 0];
        heal.apply_aura = [PERIODIC_HEAL, 0, 0];
        heal.amplitude = [1_000, 0, 0];
        heal.implicit_target_a = [1, 0, 0];

        let mut fixture = TestMap::new().with_spells([
            polymorph_like(POLYMORPH, spells::SPELLFAMILY_MAGE),
            polymorph_like(COSTUME, spells::SPELLFAMILY_GENERIC),
            heal,
        ]);
        let sheep = fixture.spawn_creature(|creature| {
            creature.max_health = 5_000;
            creature.health = 1_000;
        });

        // The generic costume shares the mechanic but not the family: no heal.
        super::add_aura(fixture.map(), sheep, COSTUME);
        assert!(
            !holds_aura(&mut fixture, sheep, super::POLYMORPH_HEAL),
            "a SPELLFAMILY_GENERIC mechanic-17 aura must not hand out the polymorph heal"
        );
        super::remove_aura(fixture.map(), sheep, COSTUME);

        // The mage's polymorph does.
        super::add_aura(fixture.map(), sheep, POLYMORPH);
        assert!(
            holds_aura(&mut fixture, sheep, super::POLYMORPH_HEAL),
            "a polymorphed unit must carry 12939"
        );
        let amount = fixture
            .map()
            .sim
            .aura
            .book
            .of(sheep)
            .iter()
            .find(|aura| aura.spell == super::POLYMORPH_HEAL)
            .and_then(|aura| {
                aura.periodic
                    .iter()
                    .find(|&&(kind, ..)| kind == PERIODIC_HEAL)
                    .map(|&(_, amount, ..)| amount)
            });
        assert_eq!(
            amount,
            Some(500),
            "the tick must be `GetMaxHealth() / 10`, not the rolled base points"
        );

        // …and loses it when the sheep breaks.
        super::remove_aura(fixture.map(), sheep, POLYMORPH);
        assert!(
            !holds_aura(&mut fixture, sheep, super::POLYMORPH_HEAL),
            "the heal must leave with the polymorph"
        );
    }

    /// A Wyvern Sting sleep hands over its poison `DoT` whenever it ends — including on a victim
    /// still stunned by an unrelated aura. Upstream drops the hand-over in that case because its
    /// tail sits behind `HandleAuraModStun`'s `HasAuraType(SPELL_AURA_MOD_STUN)` early return, a
    /// guard meant for `SetStunned(false)` bookkeeping (defect U105) — this pins our corrected
    /// behavior, with the unstunned case as the control.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModStun` (:2514 the
    /// `HasAuraType` early return, :2519-2545 the Wyvern Sting tail)
    #[tokio::test]
    async fn a_wyvern_sleep_hands_over_its_dot_even_on_an_otherwise_stunned_victim() {
        /// `SPELL_AURA_MOD_STUN` / `SPELL_AURA_PERIODIC_DAMAGE` / `SPELL_EFFECT_APPLY_AURA`.
        const MOD_STUN: u32 = 12;
        const PERIODIC_DAMAGE: u32 = 3;
        const APPLY_AURA: i32 = 6;
        /// Wyvern Sting rank 1's sleep and its paired `DoT`.
        const WYVERN_SLEEP: u32 = 19_386;
        const WYVERN_DOT: u32 = 24_131;
        /// An unrelated stun (Charge Stun's id, any stun carrier works).
        const OTHER_STUN: u32 = 7922;

        let run = |also_stunned: bool| {
            let mut sleep = spells::SpellTemplate::test_zeroed();
            sleep.id = WYVERN_SLEEP;
            sleep.apply_aura = [MOD_STUN, 0, 0];
            let mut dot = spells::SpellTemplate::test_zeroed();
            dot.id = WYVERN_DOT;
            dot.effect = [APPLY_AURA, 0, 0];
            dot.apply_aura = [PERIODIC_DAMAGE, 0, 0];
            dot.amplitude = [3_000, 0, 0];
            // `TARGET_UNIT_ENEMY`, as the live 24131 carries — an aura effect with no implicit
            // target at all would default onto the CASTER.
            dot.implicit_target_a = [6, 0, 0];
            let mut stun = spells::SpellTemplate::test_zeroed();
            stun.id = OTHER_STUN;
            stun.apply_aura = [MOD_STUN, 0, 0];
            let mut fixture = TestMap::new().with_spells([sleep.clone(), dot, stun.clone()]);
            let hunter = fixture.spawn_player(|_| {});
            let victim = fixture.spawn_creature(|creature| {
                creature.max_health = 5_000;
                creature.health = 5_000;
            });
            let start = super::Instant::now();
            book_apply(
                &mut fixture,
                victim,
                hunter,
                &sleep,
                [(MOD_STUN, 0), (0, 0), (0, 0)],
                start,
            );
            if also_stunned {
                book_apply(
                    &mut fixture,
                    victim,
                    hunter,
                    &stun,
                    [(MOD_STUN, 0), (0, 0), (0, 0)],
                    start,
                );
            }

            // Act: the sleep leaves (any removal path drives `on_aura_removed`).
            super::remove_aura(fixture.map(), victim, WYVERN_SLEEP);
            holds_aura(&mut fixture, victim, WYVERN_DOT)
        };

        assert!(
            run(false),
            "control: an unstunned victim takes the hand-over DoT"
        );
        assert!(
            run(true),
            "a victim still stunned by another aura takes it too (upstream drops it — U105)"
        );
    }

    /// The `SMSG_PERIODICAURALOG` bodies `who` received, as raw bytes.
    fn periodic_logs(fixture: &mut TestMap, who: ObjectGuid) -> Vec<Vec<u8>> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_PERIODICAURALOG =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect()
    }

    /// `(aura id, amount)` of a periodic energize log body: two packed guids, then spell, count,
    /// aura id, power type, amount.
    fn energize_log_fields(body: &[u8]) -> (u32, u32) {
        fn skip_packed_guid(body: &[u8]) -> &[u8] {
            let mask = *body.first().expect("packed-guid mask");
            body.get(1 + mask.count_ones() as usize..)
                .expect("packed-guid bytes")
        }
        let rest = skip_packed_guid(skip_packed_guid(body));
        let word = |at: usize| {
            u32::from_le_bytes(
                rest.get(at..at + 4)
                    .expect("a log word")
                    .try_into()
                    .expect("4 bytes"),
            )
        };
        (word(8), word(16))
    }

    /// Applies a Drink-shaped `OBS_MOD_MANA` aura worth `pct`% of max mana per tick on `holder`.
    fn hold_drink(fixture: &mut TestMap, holder: ObjectGuid, pct: u32, start: super::Instant) {
        let drink = fixture
            .map()
            .sim
            .spell_store
            .get(24_355)
            .cloned()
            .expect("the fixture loads Drink");
        fixture.map().sim.aura.book.apply(
            &auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: holder,
                caster: holder,
                spell: &drink,
                positive: true,
                duration_ms: 30_000,
                rolled: [(21, pct), (0, 0), (0, 0)],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: spells::DiminishingGroup::None,
            },
            start.into_std(),
        );
    }

    fn drink_spell() -> spells::SpellTemplate {
        let mut drink = spells::SpellTemplate::test_zeroed();
        drink.id = 24_355;
        drink.apply_aura = [21, 0, 0];
        drink.amplitude = [3_000, 0, 0];
        drink
    }

    /// An `OBS_MOD_MANA` (21) tick — Drink — logs its own aura id in `SMSG_PERIODICAURALOG`, not
    /// `PERIODIC_ENERGIZE` (24): upstream writes `mod->m_auraname` and shares only the payload
    /// layout between the two arms. A tick worth 0 (1% of a 50-mana pool) still logs.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (`OBS_MOD_MANA` arm) →
    /// classic/src/game/Entities/Unit.cpp `Unit::SendPeriodicAuraLog`
    #[tokio::test]
    async fn an_obs_mod_mana_tick_logs_aura_id_21() {
        let mut fixture = TestMap::new().with_spells([drink_spell()]);
        let mage = fixture.spawn_player(|player| {
            player.class = 8;
            player.max_power = 1_000;
            player.power = 0;
        });
        // Far out of the mage's sight, so each receives only its own log.
        let small = fixture.spawn_player(|player| {
            player.class = 8;
            player.max_power = 50;
            player.power = 0;
            player.position.x = 5_000.0;
        });
        let start = super::Instant::now();
        hold_drink(&mut fixture, mage, 10, start);
        hold_drink(&mut fixture, small, 1, start);
        let _ = fixture.drain_packets(mage);
        let _ = fixture.drain_packets(small);

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(3_100),
        );

        let logs = periodic_logs(&mut fixture, mage);
        let body = logs.first().expect("the Drink tick is logged");
        assert_eq!(
            energize_log_fields(body),
            (21, 100),
            "the log names the aura that ticked"
        );
        let logs = periodic_logs(&mut fixture, small);
        let body = logs.first().expect("a 0-mana Drink tick is still logged");
        assert_eq!(energize_log_fields(body), (21, 0));
    }

    /// A creature drinking regains mana too: the energize arms are not player-only.
    ///
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::PeriodicTick` (`OBS_MOD_MANA` arm —
    /// `target->ModifyPower(POWER_MANA, pdamage)` on any unit)
    #[tokio::test]
    async fn a_drinking_creature_regains_mana() {
        let mut fixture = TestMap::new().with_spells([drink_spell()]);
        let observer = fixture.spawn_player(|_| {});
        let mob = fixture.spawn_creature(|creature| {
            creature.unit_class = 8;
            creature.max_mana = 2_000;
            creature.mana = 0;
        });
        let start = super::Instant::now();
        hold_drink(&mut fixture, mob, 10, start);
        let _ = fixture.drain_packets(observer);

        super::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(3_100),
        );

        let mana = match fixture.map().sim.map.get(mob) {
            Some(crate::entities::Entity::Creature(creature)) => creature.mana,
            _ => u32::MAX,
        };
        assert_eq!(mana, 200, "10% of 2000 max mana");
        assert_eq!(periodic_logs(&mut fixture, observer).len(), 1);
    }
}
