//! Spell / aura / dispel / proc math and predicates, relocated verbatim from [`super`](super).
//!
//! Pure module-scope helpers: spell-power/coefficient math, aura-modifier folds, school/immunity
//! and stealth predicates, dispel selection, cast-failure mapping, and the class-proc lookups.
//! Byte-identical moves — bodies, doc comments, and `upstream:` provenance tags are carried
//! unchanged.

use crate::spells::SpellMiss;

use crate::auras;
use crate::spells::{self, SpellStore};

use super::math::{to_f32_count, to_f32_mod};

/// The hard cap on how far a *player* observer detects stealth, regardless of level/aura terms.
/// upstream: Unit.h `MAX_PLAYER_STEALTH_DETECT_RANGE`.
pub(crate) const MAX_PLAYER_STEALTH_DETECT_RANGE: f32 = 45.0;

/// 30 base detection points, plus 5 per observer level past 1, plus the observer's summed
/// `SPELL_AURA_MOD_STEALTH_DETECT` (17) strength, minus the target's stealth strength; 0.3 yards per
/// remaining point, never under the OBSERVER's combat reach. A *player* observer is additionally
/// capped at [`MAX_PLAYER_STEALTH_DETECT_RANGE`].
///
/// Every term here belongs to the observer — upstream calls this on the STEALTHER's
/// `VisibilityData` (`m_owner`) and passes the observer as `target`, so the closing
/// `std::max(target->GetCombatReach(), visibilityRange)` floors on the observer's reach, not the
/// stealther's. Passing the wrong side lets an oversized stealthed model widen the floor under its
/// own detection range.
///
/// Both strength terms are the `STEALTH_UNIT` (misc value `0`) bucket only — a `STEALTH_TRAP`
/// (misc `1`) detection aura, i.e. Detect Traps (2836), must not widen unit-stealth detection.
///
/// upstream: `VisibilityData::GetStealthVisibilityDistance` (`detectionValue +=
/// GetStealthDetectionStrength`, the `target->GetTypeId() == TYPEID_PLAYER` range clamp, and the
/// closing `std::max(target->GetCombatReach(), visibilityRange)`).
pub(crate) fn stealth_visibility_distance(
    observer_level: u8,
    detect_strength: i32,
    strength: i32,
    observer_is_player: bool,
    observer_combat_reach: f32,
) -> f32 {
    let detection = 30 + (i32::from(observer_level) - 1) * 5 + detect_strength - strength;
    #[expect(clippy::cast_precision_loss, reason = "small point totals")]
    let mut range = detection as f32 * 0.3;
    // A player observer never detects stealth past the player cap, however high its level/auras run.
    if observer_is_player && range > MAX_PLAYER_STEALTH_DETECT_RANGE {
        range = MAX_PLAYER_STEALTH_DETECT_RANGE;
    }
    range.max(observer_combat_reach)
}

/// Whether a `DISPEL_*` type (`1` magic, `2` curse, `3` disease, `4` poison) is selected by a bot's
/// `dispel_mask` — `1 << type` per bit, `0` meaning "any dispellable type". Mirrors the AI's
/// `DispelSchool` mask plus the upstream `canDispel` single-type compare. Non-dispellable types
/// (e.g. `0` = none, `5` = stealth) never match.
pub(crate) const fn dispel_type_selected(mask: u8, dispel: u32) -> bool {
    if !matches!(dispel, 1..=4) {
        return false;
    }
    // `mask == 0` means no restriction; otherwise the type's bit must be set.
    mask == 0 || mask & (1u8 << dispel) != 0
}

/// The crit-multiplied damage/heal for a `dmg_class`: the base multiplier (×1.5 magic/none, ×2
/// melee/ranged ability) times `1 + crit_damage_bonus%` (damage only), floored at the normal hit.
///
/// The engine always passes the caster's spellmod terms through [`spell_crit_amount_modded`];
/// this neutral form is the arithmetic the multiplier tests pin.
///
/// upstream: `Unit::CalculateCritAmount` → `GetCritMultiplier` (Unit.cpp:3566-3628).
#[cfg(test)]
pub(crate) fn spell_crit_amount(
    dmg_class: u8,
    crit_damage_bonus: i32,
    amount: u32,
    heal: bool,
) -> u32 {
    spell_crit_amount_modded(dmg_class, crit_damage_bonus, amount, heal, (0, 100))
}

/// [`spell_crit_amount`] with the caster's `SPELLMOD_CRIT_DAMAGE_BONUS` terms `(flat, pct)`
/// applied to the BONUS part of the multiplier (`multiplier - 1`), the way upstream extracts,
/// modifies and rebuilds it — Ice Shards' +100% turns a ×1.5 frost crit into ×2.0.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCritMultiplier` (:3566-3592)
pub(crate) fn spell_crit_amount_modded(
    dmg_class: u8,
    crit_damage_bonus: i32,
    amount: u32,
    heal: bool,
    (bonus_flat, bonus_pct): (i64, i64),
) -> u32 {
    let mut multiplier: f32 = match dmg_class {
        spells::DAMAGE_CLASS_NONE | spells::DAMAGE_CLASS_MAGIC => 1.5,
        _ => 2.0,
    };
    if !heal {
        multiplier *= 1.0 + to_f32_mod(crit_damage_bonus) * 0.01;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "spellmod terms are small integers; upstream folds them into a float multiplier"
    )]
    let bonus = (multiplier - 1.0 + bonus_flat as f32) * bonus_pct.max(0) as f32 / 100.0;
    let multiplier = (1.0 + bonus).max(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a bounded damage/heal value scaled by a small crit multiplier"
    )]
    let scaled = (to_f32_count(amount as usize) * multiplier) as u32;
    // Crit amount can't be less than a normal hit.
    scaled.max(amount)
}

/// The Seal of Righteousness damage spell each seal rank procs on a landed swing.
/// upstream: `Unit::HandleDummyAuraProc` (the `SoR` rank switch).
pub(crate) fn seal_of_righteousness_proc_spell(seal: u32) -> Option<u32> {
    Some(match seal {
        20154 => 25742, // Rank 1
        21084 => 25741, // Rank 1.5
        20287 => 25740, // Rank 2
        20288 => 25739, // Rank 3
        20289 => 25738, // Rank 4
        20290 => 25737, // Rank 5
        20291 => 25736, // Rank 6
        20292 => 25735, // Rank 7
        20293 => 25713, // Rank 8
        _ => return None,
    })
}

/// The hand-mapped shaman trigger-spell overrides of the proc walk, as `(trigger, forces_victim)`.
/// Every Lightning Shield rank's spell.dbc row names trigger 26545 — a bare dummy with no handler
/// — so the reference overwrites it with the rank's real damage spell ("overwrite non existing
/// triggered spell call in spell.dbc"); the Ten Storms set procs are remapped the same way, and
/// 23551's zap explicitly forces the proc's counterparty as its target (`target = pVictim`). An
/// unlisted aura keeps the `trigger` it arrived with.
///
/// upstream: classic/src/game/Spells/UnitAuraProcHandler.cpp
/// `Unit::HandleProcTriggerSpellAuraProc` (the `SPELLFAMILY_SHAMAN` arm, :1447-1481)
pub(crate) fn shaman_proc_trigger_override(aura_spell: u32, trigger: u32) -> (u32, bool) {
    match aura_spell {
        // Lightning Shield ranks 1-7 → their damage spells.
        324 => (26_364, false),
        325 => (26_365, false),
        905 => (26_366, false),
        945 => (26_367, false),
        8_134 => (26_369, false),
        10_431 => (26_370, false),
        10_432 => (26_363, false),
        // Lightning Shield (The Ten Storms set): zap the attacker.
        23_551 => (23_552, true),
        // Damage from Lightning Shield (The Ten Storms set) → the extra lightning hit.
        23_552 => (27_635, false),
        _ => (trigger, false),
    }
}

/// The weapon-speed-scaled portion of a Flametongue Weapon proc's fire damage: `damage` (the
/// dummy's per-0.1-speed value) × `0.01` × the weapon speed in seconds (`delay_ms / 1000`), rounded.
/// The spell-power term is added separately by 10444's own coefficient in the landing pipeline.
///
/// upstream: `Spell::EffectDummy` (the Flametongue arm: `damage * 0.01 * weaponSpeed`).
#[expect(
    clippy::cast_possible_truncation,
    reason = "a small bounded fire-damage value"
)]
pub(crate) fn flametongue_weapon_damage(damage: i32, delay_ms: u32) -> i32 {
    let weapon_speed = to_f32_count(delay_ms as usize) / 1000.0;
    let scaled = (to_f32_mod(damage) * 0.01 * weapon_speed).round();
    i32::try_from(scaled.max(0.0) as i64).unwrap_or(i32::MAX)
}

/// A Flametongue *Totem* proc's fire damage: `damage` (the dummy's per-0.1-speed value) × `0.01`
/// × the weapon speed in seconds × `(enchant_modifier + 100) / 100`, truncated toward zero like
/// the reference's `int32` conversion. No spell-power term at all ("Does not scale with gear");
/// `enchant_modifier` is the weapon's Improved-Weapon-Totems enchantment modifier in percent.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (the
/// `SpellFamilyFlags & 0x400000000` arm: `damage * 0.01f * weaponSpeed *
/// (m_CastItem->GetEnchantmentModifier() + 100.f) / 100.f`)
#[expect(
    clippy::cast_possible_truncation,
    reason = "a small bounded fire-damage value"
)]
pub(crate) fn flametongue_totem_damage(damage: i32, delay_ms: u32, enchant_modifier: u32) -> i32 {
    let weapon_speed = to_f32_count(delay_ms as usize) / 1000.0;
    let modifier = (to_f32_count(enchant_modifier as usize) + 100.0) / 100.0;
    let scaled = to_f32_mod(damage) * 0.01 * weapon_speed * modifier;
    i32::try_from(scaled.max(0.0) as i64).unwrap_or(i32::MAX)
}

/// Whether a totem is immune to `spell`'s effect at `index`: totems refuse taunts
/// (`SPELL_EFFECT_ATTACK_ME`) and every direct heal/energize effect; a negative spell may apply
/// no aura at all, and a positive one no periodic hp/mana regeneration aura. The shaman
/// family carve-out (Mana Spring / Healing Stream / Mana Tide, family flags `0x4006000`) is the
/// caller's business — a fitting spell skips this check *and* every fallback immunity source.
///
/// upstream: classic/src/game/Entities/Totem.cpp `Totem::IsImmuneToSpellEffect` (:260-296) over
/// classic/src/game/Spells/SpellMgr.h `IsAuraApplyEffect` (:77) / `IsPeriodicRegenerateEffect`
/// (:158)
pub(crate) fn totem_immune_effect(spell: &spells::SpellTemplate, index: usize) -> bool {
    /// upstream: classic/src/game/Spells/SpellEffectDefines.h.
    const SPELL_EFFECT_HEAL: i32 = 10;
    const SPELL_EFFECT_ENERGIZE: i32 = 30;
    const SPELL_EFFECT_HEAL_MAX_HEALTH: i32 = 67;
    const SPELL_EFFECT_HEAL_MECHANICAL: i32 = 75;
    const SPELL_EFFECT_ATTACK_ME: i32 = 114;
    // The aura-apply effects (`IsAuraApplyEffect`). upstream: SpellMgr.h (:77).
    const SPELL_EFFECT_APPLY_AURA: i32 = 6;
    const SPELL_EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
    const SPELL_EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
    const SPELL_EFFECT_APPLY_AREA_AURA_PET: i32 = 119;
    // The periodic-regeneration auras (`IsPeriodicRegenerateEffect`). upstream: SpellMgr.h (:158).
    const AURA_PERIODIC_HEAL: u32 = 8;
    const AURA_PERIODIC_ENERGIZE: u32 = 24;
    const AURA_PERIODIC_HEALTH_FUNNEL: u32 = 62;
    let effect = spell.effect.get(index).copied().unwrap_or(0);
    // "immune to any type of regeneration effects hp/mana etc."
    if matches!(
        effect,
        SPELL_EFFECT_ATTACK_ME
            | SPELL_EFFECT_HEAL
            | SPELL_EFFECT_HEAL_MAX_HEALTH
            | SPELL_EFFECT_HEAL_MECHANICAL
            | SPELL_EFFECT_ENERGIZE
    ) {
        return true;
    }
    if spells::is_positive_spell(spell) {
        // "immune to any type of regeneration auras hp/mana etc."
        matches!(
            spell.apply_aura.get(index).copied().unwrap_or(0),
            AURA_PERIODIC_HEAL | AURA_PERIODIC_ENERGIZE | AURA_PERIODIC_HEALTH_FUNNEL
        )
    } else {
        // "immune to all negative auras"
        matches!(
            effect,
            SPELL_EFFECT_APPLY_AURA
                | SPELL_EFFECT_PERSISTENT_AREA_AURA
                | SPELL_EFFECT_APPLY_AREA_AURA_PARTY
                | SPELL_EFFECT_APPLY_AREA_AURA_PET
        )
    }
}

/// The damage Mage Ignite banks into its `DoT`: `pct`% of the triggering fire crit's `damage`,
/// truncated toward zero (the reference's `int32(pct/100 * damage)`).
///
/// upstream: `Unit::HandleDummyAuraProc` (`basepoints[0] = int32(0.0N * damage)` for Ignite).
pub(crate) fn ignite_banked_damage(damage: u32, pct: u32) -> i32 {
    i32::try_from(u64::from(damage) * u64::from(pct) / 100).unwrap_or(i32::MAX)
}

/// Whether a Curse of Idiocy victim has hit the drain cap: the holder's stacked `coi_spell`
/// `SPELL_AURA_MOD_STAT` (29) auras have already lowered both Intellect (`STAT_INTELLECT` = 3) and
/// Spirit (`STAT_SPIRIT` = 4) by ≥90. Once both are capped the periodic re-trigger stops.
///
/// upstream: `Aura::TriggerSpell` (`case 1010`: `intelectLoss <= -90 && spiritLoss <= -90`).
pub(crate) fn curse_of_idiocy_capped(auras: &[crate::auras::ActiveAura], coi_spell: u32) -> bool {
    /// `SPELL_AURA_MOD_STAT`. upstream: SpellAuraDefines.h.
    const MOD_STAT: u32 = 29;
    /// The `Stats` enum indices the `CoI` misc value carries. upstream: SharedDefines.h.
    const STAT_INTELLECT: i32 = 3;
    const STAT_SPIRIT: i32 = 4;
    let (mut int_loss, mut spirit_loss) = (0_i64, 0_i64);
    for (_, misc, amount) in auras
        .iter()
        .filter(|aura| aura.spell == coi_spell)
        .flat_map(|aura| &aura.modifiers)
        .filter(|&&(kind, ..)| kind == MOD_STAT)
    {
        match *misc {
            STAT_INTELLECT => int_loss += i64::from(*amount),
            STAT_SPIRIT => spirit_loss += i64::from(*amount),
            _ => {}
        }
    }
    int_loss <= -90 && spirit_loss <= -90
}

/// The Entrapment proc chance (as a percent) a Frost Trap caster's talent grants, or `None` when the
/// caster has no rank of the talent. Scans the caster's auras for any Entrapment rank — max rank
/// first, since a hunter is likeliest to have it maxed — and returns that rank's `procChance`.
///
/// upstream: `Spell::EffectDummy` (`case 13810`): `uint32 entrapmentIDs[] = {19388, 19387, 19184};`
/// then the first held holder's `GetSpellProto()->procChance`.
pub(crate) fn entrapment_proc_chance(
    auras: &[auras::ActiveAura],
    spells: &SpellStore,
) -> Option<f32> {
    /// Entrapment ranks 3/2/1 — searched in reverse (max rank first). upstream: `entrapmentIDs[]`.
    const ENTRAPMENT_RANKS: [u32; 3] = [19388, 19387, 19184];
    ENTRAPMENT_RANKS
        .into_iter()
        .find(|&rank| auras.iter().any(|aura| aura.spell == rank))
        .and_then(|rank| spells.get(rank))
        .map(|talent| to_f32_count(talent.proc_chance.min(100) as usize))
}

/// The Wyvern Sting poison `DoT` each hunter sleep-aura rank casts when it leaves the victim.
///
/// upstream: `Aura::HandleAuraModStun` (the player-rank Wyvern Sting switch).
pub(crate) fn wyvern_sting_dot(sleep_aura: u32) -> Option<u32> {
    Some(match sleep_aura {
        19386 => 24131, // Rank 1
        24132 => 24134, // Rank 2
        24133 => 24135, // Rank 3
        _ => return None,
    })
}

/// The Touch of Weakness melee-damage debuff each `ToW` proc-aura rank applies to the attacker.
///
/// upstream: `Spell::EffectDummy` (the `case 28598` rank switch).
pub(crate) fn touch_of_weakness_debuff(aura_spell: u32) -> Option<u32> {
    Some(match aura_spell {
        2652 => 2943,   // Rank 1
        19261 => 19249, // Rank 2
        19262 => 19251, // Rank 3
        19264 => 19252, // Rank 4
        19265 => 19253, // Rank 5
        19266 => 19254, // Rank 6
        25461 => 25460, // Rank 7
        _ => return None,
    })
}

/// The facing Lethon's Shadow Bolt Whirl turns to for its `tick`-th bolt fan (`tick` in `0..8`):
/// the first four sweep in from three-eighths of a turn to the left, the last four from the same
/// angle to the right.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell` (`case 24834`)
#[expect(clippy::cast_precision_loss, reason = "a tick index below eight")]
pub(crate) fn whirl_orientation(forward: f32, tick: u32) -> f32 {
    use std::f32::consts::PI;
    if tick <= 3 {
        forward + 0.75 * PI - tick as f32 * PI / 8.0
    } else {
        forward - 0.75 * PI + (8 - tick) as f32 * PI / 8.0
    }
}

/// Last Stand's 12976 amount: 30% of the warrior's maximum health, truncated.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 12975`:
/// `int32(m_caster->GetMaxHealth() * 0.3)`)
#[expect(
    clippy::cast_possible_truncation,
    reason = "a health pool times 0.3 always fits an i32, truncated as upstream's int32(...)"
)]
pub(crate) fn last_stand_amount(max_health: u32) -> i32 {
    (f64::from(max_health) * 0.3) as i32
}

/// Blood Fury's 23234 attack power: the dummy's effect value as a percentage of the caster's total
/// melee attack power, truncated.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 20572`:
/// `damage = uint32(damage * (m_caster->GetTotalAttackPowerValue(BASE_ATTACK)) / 100)`)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a small bounded attack-power figure, truncated as upstream's uint32(...)"
)]
pub(crate) fn blood_fury_attack_power(damage: u32, attack_power: f32) -> i32 {
    let amount = (damage as f32 * attack_power / 100.0).max(0.0) as u32;
    i32::try_from(amount).unwrap_or(i32::MAX)
}

/// Berserking's haste: 10% at full health, 30% at or below 40% health, and between those
/// `10 + (100 - pct) / 3` — `pct` being the truncated health percentage.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy`
/// (`SPELLFAMILY_GENERIC`, `case 1661`)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a percentage in 0..=100, truncated as upstream's uint32(...)"
)]
pub(crate) fn berserking_haste(health: u32, max_health: u32) -> i32 {
    if max_health == 0 {
        return 10;
    }
    let pct = ((health as f32 / max_health as f32) * 100.0) as u32;
    let mut haste = 10;
    if pct <= 40 {
        haste = 30;
    }
    if pct < 100 && pct > 40 {
        haste = 10 + i32::try_from((100 - pct) / 3).unwrap_or(0);
    }
    haste
}

/// The spell-power bonus folded into a damage/heal amount: `benefit × coefficient × level penalty`,
/// where `benefit` is the summed +spell-power auras. The product is FLOAT, as upstream's
/// `int32(benefit * coeff * LvlPenalty)` is: widening the f32 coefficient to f64 first made 0.96
/// (0.9599999…) × 300 truncate to 287 where the f32 product rounds to 288.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellBonusWithCoeffs` (:7020)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "upstream multiplies the int32 benefit into a float product and truncates once"
)]
pub(crate) fn spell_power_delta(benefit: i32, coeff: f32, penalty: f32) -> i64 {
    (benefit as f32 * coeff * penalty) as i64
}

/// The amounts of every active modifier of `kind` whose misc value (a school bitmask) covers
/// `bit`. Mirrors the school-masked aura scans of `GetTotalAuraMultiplierByMiscMask`.
pub(crate) fn masked_amounts(
    auras: &[auras::ActiveAura],
    kind: u32,
    bit: u32,
) -> impl Iterator<Item = i32> {
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .filter(move |&&(k, m, _)| k == kind && (m.unsigned_abs() & bit != 0 || m == -1))
        .map(|&(_, _, amount)| amount)
}

/// The amounts of every active modifier of `kind`, ignoring its misc value. Mirrors the
/// unmasked aura scans (`MOD_HEALING_DONE_PERCENT`, `MOD_HEALING_PCT`).
pub(crate) fn all_amounts(auras: &[auras::ActiveAura], kind: u32) -> impl Iterator<Item = i32> {
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .filter(move |&&(k, ..)| k == kind)
        .map(|&(_, _, amount)| amount)
}

/// The amounts of every active modifier whose kind and misc value both match exactly. Power regen
/// auras use the misc value as a concrete `Powers` id, not a bitmask or an all-stats sentinel.
/// upstream: `Unit::GetTotalAuraMultiplierByMiscValue`.
pub(crate) fn misc_value_amounts(
    auras: &[auras::ActiveAura],
    kind: u32,
    misc: i32,
) -> impl Iterator<Item = i32> {
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .filter(move |&&(k, m, _)| k == kind && m == misc)
        .map(|&(_, _, amount)| amount)
}

/// The product of `(100 + amount) / 100` over a set of percent-modifier amounts (each aura
/// stacks multiplicatively). The identity for an empty set is `1.0`.
/// upstream: `Unit::GetTotalAuraMultiplierByMiscMask` / the `MOD_HEALING_DONE_PERCENT` loop.
pub(crate) fn percent_mult_product(amounts: impl IntoIterator<Item = i32>) -> f64 {
    amounts.into_iter().fold(1.0_f64, |mult, amount| {
        mult * (100.0 + f64::from(amount)) / 100.0
    })
}

/// The amounts of every active stat-style modifier of `kind` whose misc value equals `misc` (the
/// stat index) or is the "all stats" sentinel (`< 0`). Mirrors [`AuraBook::modifier_total`]'s
/// filter, but yields each aura's amount so percent slots can stack multiplicatively.
pub(crate) fn stat_amounts(
    auras: &[auras::ActiveAura],
    kind: u32,
    misc: i32,
) -> impl Iterator<Item = i32> {
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .filter(move |&&(k, m, _)| k == kind && (m == misc || m < 0))
        .map(|&(_, _, amount)| amount)
}

/// The running `TOTAL_PCT` slot product over a set of percent-modifier amounts, matching the
/// `BASE_PCT`/`TOTAL_PCT` arm of `Unit::HandleStatModifier`: each aura multiplies the slot by
/// `(100 + amount) / 100`, with `amount <= -100` first clamped to `-200` (the upstream −100%
/// hack-fix). A single aura is numerically identical to `(100 + amount) / 100`; the empty set is
/// the identity `1.0`. The result is consumed by [`pct_mult_mod`], which floors a non-positive
/// product to 0 just as `GetModifierValue` does for `TOTAL_PCT <= 0`.
/// upstream: `Unit::HandleStatModifier` (`BASE_PCT`/`TOTAL_PCT` slot) + `Unit::GetModifierValue`.
pub(crate) fn total_pct_product(amounts: impl IntoIterator<Item = i32>) -> f64 {
    amounts.into_iter().fold(1.0_f64, |mult, amount| {
        let amount = if amount <= -100 { -200 } else { amount };
        mult * (100.0 + f64::from(amount)) / 100.0
    })
}

/// [`total_pct_product`] for a *script-computed* percent, which is a float rather than an aura's
/// integer amount. This is the literal `ApplyPercentModFloatVar` body — `var * (100 + val) / 100`
/// with the `-100 → -99.99` guard the C++ inline carries — and NOT the aura path's `-200` hack-fix,
/// which lives in `Aura::HandleModDamagePercentDone`, not in the stat modifier. Seal of the
/// Crusader's `(-100 × amount) / (amount + 100)` reduction is the only vanilla caller.
/// upstream: classic/src/game/Server/Util.h `ApplyPercentModFloatVar` (via
/// `Unit::HandleStatModifier`'s `TOTAL_PCT` arm).
pub(crate) fn script_pct_product(amounts: impl IntoIterator<Item = f32>) -> f64 {
    amounts.into_iter().fold(1.0_f64, |mult, amount| {
        let amount = if amount <= -100.0 { -99.99 } else { amount };
        mult * (100.0 + f64::from(amount)) / 100.0
    })
}

/// The `BASE_PCT` slot of one school's resistance chain: the product over the holder's
/// `SPELL_AURA_MOD_BASE_RESISTANCE_PCT` (142) amounts whose misc school mask covers `school_bit`
/// (`1` = physical/armor, `1 << school` for a magic school). Stacking is multiplicative and a
/// `-100` amount folds to the `-200` hack-fix, exactly as [`total_pct_product`] does for
/// `TOTAL_PCT` — both slots share `HandleStatModifier`'s percent arm.
///
/// Carriers: Bear Form (1178) `+180`, Dire Bear Form (9635) and Moonkin Form (24905) `+360`, the
/// druid Toughness and hunter Thick Hide talent ranks `+2..+10`, Improved Lay on Hands
/// `+15`/`+30`, the tamed-pet passives, and the five raid "Weakness" debuffs (25177, 25178, 25180,
/// 25181, 25183) at `-100` against a single magic school.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModBaseResistancePercent`
/// (`HandleStatModifier(UnitMods(UNIT_MOD_RESISTANCE_START + i), BASE_PCT, amount, apply)`).
pub(crate) fn base_resistance_pct(auras: &[auras::ActiveAura], school_bit: u32) -> f64 {
    /// `SPELL_AURA_MOD_BASE_RESISTANCE_PCT`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_BASE_RESISTANCE_PCT: u32 = 142;
    total_pct_product(masked_amounts(auras, MOD_BASE_RESISTANCE_PCT, school_bit))
}

/// One school's resistance (or armor) value assembled from the four modifier slots:
/// `((base × base_pct) + total_value) × total_pct`.
///
/// `base` is the `BASE_VALUE` slot — a creature's template resistance, a player's worn gear — and
/// is the ONLY part `base_pct` scales: the armor a player derives from agility and every flat
/// `SPELL_AURA_MOD_RESISTANCE` (22) live in `TOTAL_VALUE`, so Bear Form multiplies item armor
/// alone. A `TOTAL_PCT` slot that has fallen to zero or below zeroes the whole value. A negative
/// `base` marks the unit *vulnerable* to the school and is allowed to stay negative; every other
/// negative result floors at 0, since auras have not been able to push a resistance under zero
/// since early vanilla.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalResistanceValue`.
pub(crate) fn resistance_chain(base: i32, base_pct: f64, total_value: i32, total_pct: f64) -> i32 {
    if total_pct <= 0.0 {
        return 0;
    }
    let vulnerability = base < 0;
    let value = f64::from(base)
        .mul_add(base_pct, f64::from(total_value))
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX))
        * total_pct;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped into i32 range above; the cast truncates toward zero like the upstream \
                  `int32 value = GetTotalResistanceValue(...)`"
    )]
    let value = value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    if value < 0 && !vulnerability {
        0
    } else {
        value
    }
}

/// The `BASE_VALUE` contribution one school's resistance chain takes from
/// `SPELL_AURA_MOD_BASE_RESISTANCE` (83): the summed amounts whose misc school mask covers
/// `school_bit`. Being `BASE_VALUE` and not `TOTAL_VALUE` is the whole point — it sits INSIDE the
/// `BASE_PCT` multiply, so Bear Form scales it while it leaves a flat `SPELL_AURA_MOD_RESISTANCE`
/// (22) buff alone.
///
/// Carriers: the rogue/paladin Toughness ranks (819, 4527-4533; `misc` 1 = armor) and the
/// warlock/hunter Demonic Ally / Nature's Ally pet passives (21740, 21921, 21925, 21927; `misc` 126
/// = every magic school).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModBaseResistance`
/// (`HandleStatModifier(UnitMods(UNIT_MOD_RESISTANCE_START + i), BASE_VALUE, amount, apply)`).
pub(crate) fn base_resistance_flat(auras: &[auras::ActiveAura], school_bit: u32) -> i32 {
    /// `SPELL_AURA_MOD_BASE_RESISTANCE`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_BASE_RESISTANCE: u32 = 83;
    masked_amounts(auras, MOD_BASE_RESISTANCE, school_bit).sum()
}

/// The armor a PLAYER derives from a stat through `SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT`
/// (182): `intellect × amount / 100`, summed over every carrier whose misc mask covers
/// `SPELL_SCHOOL_MASK_NORMAL`. It joins the `agility × 2` dynamic in `UNIT_MOD_ARMOR`'s
/// `TOTAL_VALUE` slot, so it is NOT scaled by a `BASE_PCT` form.
///
/// The stat is hard-coded to intellect and the school to armor, exactly as upstream: the aura's
/// own apply handler (SpellAuras.cpp:3570) refuses any misc mask other than
/// `SPELL_SCHOOL_MASK_NORMAL` with an error log ("need adding support for non-armor resistances")
/// and returns early for a non-player, while `Player::UpdateArmor` reads `GetStat(STAT_INTELLECT)`
/// unconditionally. The sole 1.12 carrier is Arcane Resilience (28574, `misc` 1, `+50%`).
///
/// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateArmor` (the
/// `SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT` dynamic loop, :136-154).
#[expect(
    clippy::cast_possible_truncation,
    reason = "armor from a stat percent stays far inside i32; upstream truncates the same way"
)]
pub(crate) fn armor_from_stat_percent(auras: &[auras::ActiveAura], intellect: u32) -> i32 {
    /// `SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT`.
    /// upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_RESISTANCE_OF_STAT_PERCENT: u32 = 182;
    /// `SPELL_SCHOOL_MASK_NORMAL` — the only mask the handler supports.
    const ARMOR_SCHOOL_BIT: u32 = 1;
    let intellect = to_f32_mod(i32::try_from(intellect).unwrap_or(i32::MAX));
    let dynamic: f32 = masked_amounts(auras, MOD_RESISTANCE_OF_STAT_PERCENT, ARMOR_SCHOOL_BIT)
        .map(|amount| intellect * (to_f32_mod(amount) * 0.01))
        .sum();
    dynamic as i32
}

/// One unit's armor, assembled from the four modifier slots that `Creature::UpdateArmor` and
/// `Player::UpdateArmor` share: `((base × base_pct) + agility × 2 + resistance_pool) × total_pct`.
///
/// `base` is the `BASE_VALUE` slot — a creature's `creature_template.armor`, a player's worn item
/// armor — and is the only part `base_pct` (`SPELL_AURA_MOD_BASE_RESISTANCE_PCT` 142, e.g. Bear
/// Form) scales. `agility × 2` is the `UpdateArmor` dynamic, and `resistance_pool` is the flat
/// physical `SPELL_AURA_MOD_RESISTANCE` (22) pool plus a player's armor enchants — the slot every
/// armor debuff lands in (Sunder Armor, Faerie Fire, Expose Armor, Curse of Recklessness), on a
/// creature exactly as on a player. `total_pct` is the `SPELL_AURA_MOD_RESISTANCE_PCT` (101)
/// product and scales the assembled value.
///
/// upstream: classic/src/game/Entities/StatSystem.cpp `Creature::UpdateArmor` /
/// `Player::UpdateArmor` → classic/src/game/Entities/Unit.cpp
/// `Unit::GetTotalResistanceValue(SPELL_SCHOOL_NORMAL)`.
pub(crate) fn armor_value(
    base: i32,
    base_pct: f64,
    agility: u32,
    resistance_pool: i32,
    total_pct: f64,
) -> u32 {
    let total_value = i32::try_from(agility.saturating_mul(2))
        .unwrap_or(i32::MAX)
        .saturating_add(resistance_pool);
    u32::try_from(resistance_chain(base, base_pct, total_value, total_pct)).unwrap_or(0)
}

/// One unit's resistance to a magic school, as the attacker sees it after penetration.
///
/// The `BASE_VALUE` slot is a creature's `GetCreateResistance` template column *or* a player's worn
/// resistance gear (`_ApplyItemBonuses` puts item resistance there) — both sit on the same side of
/// `base_pct` in `GetTotalResistanceValue`, and a unit only ever has one of the two. `aura_pool` is
/// the flat `SPELL_AURA_MOD_RESISTANCE` (22) + exclusive (143) `TOTAL_VALUE` contribution and
/// `total_pct` the `SPELL_AURA_MOD_RESISTANCE_PCT` (101) product. `penetration` is the attacker's
/// (negatively stored) `SPELL_AURA_MOD_TARGET_RESISTANCE` total: it bites into the resistance but
/// can never push a non-vulnerable target below zero.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetTotalResistanceValue` (as read back
/// through `Unit::GetResistance`) + the `amount - penetration` clamp in
/// `Unit::CalculateEffectiveMagicResistancePercent`.
pub(crate) fn school_resistance_value(
    template: i32,
    gear: u32,
    base_pct: f64,
    aura_pool: i32,
    total_pct: f64,
    penetration: i32,
) -> i32 {
    let base = template.saturating_add(i32::try_from(gear).unwrap_or(i32::MAX));
    let resistance = resistance_chain(base, base_pct, aura_pool, total_pct);
    resistance
        .saturating_add(penetration)
        .max(resistance.min(0))
}

/// The caster's flat +spell-damage against this victim's creature type: the summed
/// `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` (180) amounts whose misc creature-type mask covers a
/// bit of `creature_type_mask`. It is the Argent Dawn / Scourge-gear line (Rune of the Dawn 24198,
/// Champion of the Dawn 29113, the Increase Spell Dam Undead/Demons ranks) and is added FLAT to the
/// damage — upstream puts it in `DoneTotal`, which `SpellBonusWithCoeffs` passes through untouched,
/// so it takes neither the spell's power coefficient nor its level penalty.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone`
/// (`DoneTotal += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS,
/// creatureTypeMask)`).
pub(crate) fn flat_spell_damage_versus(
    auras: &[auras::ActiveAura],
    creature_type_mask: u32,
) -> i32 {
    /// `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS`. upstream: SpellAuraDefines.h.
    const MOD_FLAT_SPELL_DAMAGE_VERSUS: u32 = 180;
    masked_amounts(auras, MOD_FLAT_SPELL_DAMAGE_VERSUS, creature_type_mask).sum()
}

/// The attacker's PERCENT damage bonus against this victim's creature type: the product of
/// `(100 + amount) / 100` over the `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS` (168) amounts whose misc
/// creature-type mask covers a bit of `creature_type_mask`. The 1.12 carriers are the Troll racial
/// Beast Slaying (20557, `+5%` vs beasts), the rogue talent Murder (14158/14159, `+1%`/`+2%` vs
/// beast + dragonkin + giant + humanoid + mechanical), the slaying weapon enchants Humanoid Slaying
/// (19151-19153) and Monster Slaying (24293-24295), Elemental Slayer (24991, `+40%` vs elementals)
/// and the Echoes of Lordaeron / Increased Damage vs-undead line.
///
/// Unlike the flat by-creature-type auras (180, 59) upstream folds this one with
/// `GetTotalAuraMultiplierByMiscMask`, so matching sources stack MULTIPLICATIVELY, and it applies
/// on BOTH the spell path (`SpellDamageBonusDone`) and the melee path (`MeleeDamageBonusDone`) as a
/// `DoneTotalMod` factor — after the flat `DoneTotal` additions, never scaled by the spell's power
/// coefficient. A victim with no creature-type bits (`GetCreatureTypeMask() == 0`) short-circuits to
/// the identity before any aura is scanned.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` /
/// `Unit::MeleeDamageBonusDone`
/// (`DoneTotalMod *= GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_DAMAGE_DONE_VERSUS,
/// creatureTypeMask)`).
pub(crate) fn damage_done_versus_mult(auras: &[auras::ActiveAura], creature_type_mask: u32) -> f64 {
    /// `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS`. upstream: SpellAuraDefines.h:303.
    const MOD_DAMAGE_DONE_VERSUS: u32 = 168;
    // upstream: `GetTotalAuraMultiplierByMiscMask`'s `if (!misc_mask) return 1.0f;`.
    if creature_type_mask == 0 {
        return 1.0;
    }
    percent_mult_product(masked_amounts(
        auras,
        MOD_DAMAGE_DONE_VERSUS,
        creature_type_mask,
    ))
}

/// The attacker's crit-damage bonus percent against this victim's creature type: the summed
/// `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` (169) amounts whose misc creature-type mask covers a bit of
/// `creature_type_mask`. The 1.12 carriers are the hunter Survival talents Humanoid Slaying
/// (19151/19152/19153, `+1`…`+3` vs humanoids) and Monster Slaying (24293/24294/24295, vs beasts,
/// dragonkin and giants).
///
/// Despite its name the aura does not change the crit CHANCE: it is summed into
/// `GetCritMultiplier`'s bonus percent, so it scales the crit multiplier (a ×2 melee crit becomes
/// ×2.06 at `+3`) for melee swings and spells alike. That is the talents' own tooltip ("increases
/// critical damage caused against Humanoid targets by an additional 1%"), and vMaNGOS applies it
/// as crit damage too — correct behaviour, not an upstream bug.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCritMultiplier`
/// (`bonus += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_CRIT_PERCENT_VERSUS, creatureTypeMask)`).
pub(crate) fn crit_percent_versus(auras: &[auras::ActiveAura], creature_type_mask: u32) -> i32 {
    /// `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS`. upstream: SpellAuraDefines.h.
    const MOD_CRIT_PERCENT_VERSUS: u32 = 169;
    masked_amounts(auras, MOD_CRIT_PERCENT_VERSUS, creature_type_mask).sum()
}

/// The language a `SPELL_AURA_MOD_LANGUAGE` (75) aura forces its holder to speak: the misc value of
/// the FIRST such aura on the unit (upstream reads `ModLangAuras.front()` — "only single case
/// used"), or `None` when the holder carries none and speaks the language they chose. The carriers
/// are Curse of Tongues (1714, 11719, 12889, 13338, 15470, 25195 → Demonic), Fury of Forgewright
/// (15494 → Dwarvish) and Speak Draconic (23758 → Draconic).
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode`.
pub(crate) fn forced_language(auras: &[auras::ActiveAura]) -> Option<u32> {
    /// `SPELL_AURA_MOD_LANGUAGE`. upstream: SpellAuraDefines.h:210.
    const MOD_LANGUAGE: u32 = 75;
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .find(|&&(kind, _, _)| kind == MOD_LANGUAGE)
        .map(|&(_, misc, _)| misc.unsigned_abs())
}

/// The `MOD_HEALING_PCT` taken multiplier: the most-negative and most-positive amounts each
/// apply once, `(100 + min)/100 × (100 + max)/100`. Either being zero is the identity for that
/// factor. upstream: `Unit::SpellHealingBonusTaken` (`GetMaxNegativeAuraModifier` +
/// `GetMaxPositiveAuraModifier`).
pub(crate) fn healing_taken_mult_from(amounts: impl IntoIterator<Item = i32>) -> f64 {
    let (mut min, mut max) = (0_i32, 0_i32);
    for amount in amounts {
        min = min.min(amount);
        max = max.max(amount);
    }
    let mut mult = 1.0_f64;
    if min != 0 {
        mult *= (100.0 + f64::from(min)) / 100.0;
    }
    if max != 0 {
        mult *= (100.0 + f64::from(max)) / 100.0;
    }
    mult
}

/// Whether casting `cast` purges the crowd-control aura `cc` (whose effect applies aura type
/// `cc_aura_type`) by granting immunity to it — so a stunned / feared / confused caster may cast it
/// (PvP trinket, Will of the Forsaken, Berserker Rage). The cast spell must carry
/// `IMMUNITY_PURGES_EFFECT`, the CC must not be `NO_IMMUNITIES`, and one of the cast's immunity
/// auras must match the CC's state/school/dispel/mechanic. Mechanic immunity matches the CC's
/// spell-level `Mechanic` or the `EffectMechanic` of the CC's OWN aura effect — 1.12 carries the
/// mechanic only per effect on 162 rows, including Hand of Thaurissan and Sand Blast, so testing
/// the spell-level field alone would refuse to let a stunned mage Blink out of them. The effect
/// index is the slot whose applied aura is `cc_aura_type`, which is the aura being tested; matching
/// any effect instead would let a purge keyed to one effect's mechanic break an unrelated one
/// (Mind Flay carries confuse on one effect and a snare on another).
/// upstream: `SpellCancelsAuraEffect` (SpellMgr.h) — `miscValue != auraSpellInfo->Mechanic` then
/// `miscValue != auraSpellInfo->EffectMechanic[auraEffIndex]`.
pub(crate) fn spell_cancels_aura_effect(
    cast: &spells::SpellTemplate,
    cc: &spells::SpellTemplate,
    cc_aura_type: u32,
) -> bool {
    /// `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` (`AttributesEx` bit 15).
    const IMMUNITY_PURGES_EFFECT: u32 = 0x0000_8000;
    /// `SPELL_ATTR_NO_IMMUNITIES` (`Attributes` bit 29).
    const NO_IMMUNITIES: u32 = 0x2000_0000;
    /// `SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES` (`AttributesEx2` bit 26).
    const NO_SCHOOL_IMMUNITIES: u32 = 0x0400_0000;
    const APPLY_AURA: i32 = 6;
    // The cast's immunity aura types and what each matches on the CC aura. upstream: SpellAuraDefines.h.
    const STATE_IMMUNITY: u32 = 38;
    const SCHOOL_IMMUNITY: u32 = 39;
    const DISPEL_IMMUNITY: u32 = 41;
    const MECHANIC_IMMUNITY: u32 = 77;
    if cast.attributes_ex & IMMUNITY_PURGES_EFFECT == 0 || cc.attributes & NO_IMMUNITIES != 0 {
        return false;
    }
    // The CC aura's own effect slot — upstream's `auraEffIndex`.
    let cc_effect_mechanic = cc
        .apply_aura
        .iter()
        .position(|&kind| kind == cc_aura_type)
        .and_then(|slot| cc.effect_mechanic.get(slot).copied())
        .unwrap_or(0);
    cast.effect
        .iter()
        .zip(&cast.apply_aura)
        .zip(&cast.misc_value)
        .any(|((&effect, &aura_name), &misc)| {
            if effect != APPLY_AURA {
                return false;
            }
            #[expect(
                clippy::cast_sign_loss,
                reason = "immunity misc values are non-negative ids / school masks"
            )]
            let misc = misc as u32;
            match aura_name {
                STATE_IMMUNITY => misc == cc_aura_type,
                SCHOOL_IMMUNITY => {
                    cc.attributes_ex2 & NO_SCHOOL_IMMUNITIES == 0 && (1u32 << cc.school) & misc != 0
                }
                DISPEL_IMMUNITY => misc == cc.dispel,
                MECHANIC_IMMUNITY => misc == cc.mechanic || misc == cc_effect_mechanic,
                _ => false,
            }
        })
}

/// Whether an aura holder created by `spell` carries any mechanic in `mask` — its spell-wide
/// `Mechanic`, or the `EffectMechanic` of any slot that actually applied an aura. The per-slot
/// guard is upstream's `m_auras[i]` test, read here off `EffectApplyAuraName[i]`: only an effect
/// that produced an aura on the holder contributes its mechanic.
///
/// The per-effect half is what makes this useful at all — 1.12 carries root and snare almost
/// entirely in `EffectMechanic` (Frost Nova's `effectmechanic2 = 7`, Hamstring's
/// `effectmechanic2 = 11`), so a spell-wide-only match would see neither.
///
/// Mechanics are 1-based (`MECHANIC_NONE` is `0`), so mechanic `N` is bit `N - 1`. Upstream shifts
/// the spell-wide leg WITHOUT a zero guard (`mask & (1 << (Mechanic - 1))`, which for
/// `Mechanic == 0` shifts by `0xFFFFFFFF`); it is unobservable in 1.12 because that lands on bit 31
/// and no mechanic mask in the data reaches past bit 30 (`MECHANIC_ENRAGED` is 31) — see "Suspected
/// upstream bug" in the report. Guarded here rather than replicated as UB.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::HasMechanicMask` (:5799)
pub(crate) fn holder_has_mechanic_mask(spell: &spells::SpellTemplate, mask: u32) -> bool {
    let bit = |mechanic: u32| {
        mechanic
            .checked_sub(1)
            .and_then(|shift| 1_u32.checked_shl(shift))
            .unwrap_or(0)
    };
    if bit(spell.mechanic) & mask != 0 {
        return true;
    }
    spell
        .apply_aura
        .iter()
        .zip(&spell.effect_mechanic)
        .any(|(&aura_name, &mechanic)| aura_name != 0 && bit(mechanic) & mask != 0)
}

/// Whether the holder's own auras make it immune to spell mechanic `mechanic` — the holder-side
/// half of `SPELL_AURA_MECHANIC_IMMUNITY` (77), whose misc value names one mechanic id. Blessing
/// of Freedom registers two (root and snare), Will of the Forsaken three (charm, fear, sleep), and
/// the re-cast blockers register exactly one: Weakened Soul carries `MECHANIC_SHIELD` so a second
/// Power Word: Shield is refused, Forbearance `MECHANIC_INVULNERABILITY` against a second Divine
/// Shield, Recently Bandaged `MECHANIC_BANDAGE`. Mechanic `0` ("no mechanic") is never immune.
///
/// `SPELL_AURA_MECHANIC_IMMUNITY_MASK` (147) is the same immunity in bitmask form and is folded in
/// here because upstream reads it beside the scalar list at both consulting sites: bit `N-1` of its
/// misc value names mechanic `N` (mechanics are 1-based, `MECHANIC_NONE` being `0`). Its own
/// handler carries no immunity bookkeeping at all — only the `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`
/// purge — and says so: *"check implemented in `Unit::IsImmuneToSpell` and
/// `Unit::IsImmuneToSpellEffect`"*. Its one 1.12 carrier is Blue Dragon Immunity (18747), misc
/// `817` = charm | fear | grip | silence | sleep.
///
/// Upstream stores the scalar form in `m_spellImmune[IMMUNITY_MECHANIC]`, appended and removed by
/// the aura handler; we read the same auras at the point of use, which needs no second copy to keep
/// in sync.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModMechanicImmunity`
/// (`ApplySpellImmune(this, IMMUNITY_MECHANIC, misc, apply)`) and
/// `Aura::HandleModMechanicImmunityMask`, as consulted by
/// `Unit::IsImmuneToSpell` / `Unit::IsImmuneToSpellEffect`.
pub(crate) fn aura_mechanic_immune(holder: &[auras::ActiveAura], mechanic: u32) -> bool {
    /// `SPELL_AURA_MECHANIC_IMMUNITY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MECHANIC_IMMUNITY: u32 = 77;
    /// `SPELL_AURA_MECHANIC_IMMUNITY_MASK`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MECHANIC_IMMUNITY_MASK: u32 = 147;
    // `1 << (mechanic - 1)`, guarded: 1.12 stops at `MECHANIC_ENRAGED` (31) so every real mechanic
    // fits, and a hypothetical id past 32 shifts out of the mask rather than panicking.
    let bit = mechanic
        .checked_sub(1)
        .and_then(|shift| 1_u32.checked_shl(shift));
    mechanic != 0
        && holder.iter().any(|aura| {
            aura.modifiers.iter().any(|&(kind, misc, _)| match kind {
                MECHANIC_IMMUNITY => u32::try_from(misc).is_ok_and(|misc| misc == mechanic),
                MECHANIC_IMMUNITY_MASK => {
                    #[expect(
                        clippy::cast_sign_loss,
                        reason = "the misc value is a 32-bit mechanic bitmask, read as written"
                    )]
                    let mask = misc as u32;
                    bit.is_some_and(|bit| mask & bit != 0)
                }
                _ => false,
            })
        })
}

/// Whether the holder carries a `SPELL_AURA_EFFECT_IMMUNITY` (37) aura naming the `SpellEffects`
/// id `effect` — the holder-side `m_spellImmune[IMMUNITY_EFFECT]` list, and the first thing
/// `Unit::IsImmuneToSpellEffect` walks. The Warsong Flag (23333), Silverwing Flag (23335),
/// Silithyst (29519) and Ryson's All Seeing Eye (21546) all name `85`
/// (`SPELL_EFFECT_SUMMON_PLAYER`), so a flag carrier cannot be summoned off the field; Immune
/// Effect: Taunt (20027) names `63` (`SPELL_EFFECT_THREAT`), Immune Effect: Taunt & `AttackMe`
/// (26602) and Periodic Knock Away (21737) `114` (`SPELL_EFFECT_ATTACK_ME`) — the taunt immunity
/// whose aura-38 half the port already honours — Healer Champion (21561) `68`
/// (`SPELL_EFFECT_INTERRUPT_CAST`) and Veil of Darkness (28350) both `10` (`SPELL_EFFECT_HEAL`)
/// and `67` (`SPELL_EFFECT_HEAL_MAX_HEALTH`).
///
/// Unlike the mechanic and state arms upstream applies no "id 0 is never immune" guard here; none
/// is needed, because the caller's live-effect mask only ever offers slots whose `Effect` is
/// non-zero and no 1.12 aura-37 carries misc `0`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModEffectImmunity`
/// (`ApplySpellImmune(this, IMMUNITY_EFFECT, m_modifier.m_miscvalue, apply)`) as consulted by
/// classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpellEffect`
/// (`m_spellImmune[IMMUNITY_EFFECT]`, `itr.type == spellInfo->Effect[index]`).
pub(crate) fn aura_effect_immune(holder: &[auras::ActiveAura], effect: i32) -> bool {
    /// `SPELL_AURA_EFFECT_IMMUNITY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const EFFECT_IMMUNITY: u32 = 37;
    holder.iter().any(|aura| {
        aura.modifiers
            .iter()
            .any(|&(kind, misc, _)| kind == EFFECT_IMMUNITY && misc == effect)
    })
}

/// Whether `holder`'s aura-granted mechanic immunities reject `spell` outright, on its spell-wide
/// `Mechanic`. A spell with no mechanic is never rejected here; its per-effect mechanics are
/// [`effect_immune_mask`]'s business.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell`
/// (the `if (uint32 mechanic = spellInfo->Mechanic)` arm).
pub(crate) fn spell_mechanic_immune(
    spell: &spells::SpellTemplate,
    holder: &[auras::ActiveAura],
) -> bool {
    aura_mechanic_immune(holder, spell.mechanic)
}

/// The heal target's flat **taken** healing benefit: the sum of its `SPELL_AURA_MOD_HEALING` (115)
/// amounts whose misc school mask covers `school_bit`. Like every advertised benefit it is scaled
/// by the heal spell's bonus coefficient and level penalty before it lands, so a low-coefficient
/// heal picks up proportionally less of it.
///
/// Aura 115 is the *taken* side; `MOD_HEALING_DONE` (135) is the caster's. The 1.12 carriers are
/// the mage's own Amplify Magic (1008 `+30` … 10170 `+150`) and Dampen Magic (604 `-20` … 10174
/// `-180`), both misc `126` (every magic school), plus the rogue's Wound Poison line (13218…,
/// misc `127`) and Cheat Death.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellBaseHealingBonusTaken`
/// (`GetAurasByType(SPELL_AURA_MOD_HEALING)` filtered on `m_miscvalue & schoolMask`), consumed by
/// `Unit::SpellHealingBonusTaken`'s `TakenAdvertisedBenefit`.
pub(crate) fn healing_taken_benefit(holder: &[auras::ActiveAura], school_bit: u32) -> i32 {
    /// `SPELL_AURA_MOD_HEALING`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_HEALING: u32 = 115;
    masked_amounts(holder, MOD_HEALING, school_bit).sum()
}

/// The attack-type half of `MeleeDamageBonusTaken`'s flat term: a ranged swing reads the victim's
/// `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN` (113) total, a melee one its
/// `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN` (125). Both are unmasked sums; the school-masked
/// `SPELL_AURA_MOD_DAMAGE_TAKEN` (14) term is the caller's and applies to either.
///
/// The reachable ranged carrier is Elune's Grace (2651 and its four ranks, `-21 … -95` ranged
/// damage taken); Windwall carries the rest.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusTaken`
/// (`attType == RANGED_ATTACK ? SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN : SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN`).
pub(crate) fn weapon_damage_taken_flat(holder: &[auras::ActiveAura], ranged: bool) -> i32 {
    /// `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN`. upstream: SpellAuraDefines.h.
    const MOD_RANGED_DAMAGE_TAKEN: u32 = 113;
    /// `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN`. upstream: SpellAuraDefines.h.
    const MOD_MELEE_DAMAGE_TAKEN: u32 = 125;
    let kind = if ranged {
        MOD_RANGED_DAMAGE_TAKEN
    } else {
        MOD_MELEE_DAMAGE_TAKEN
    };
    all_amounts(holder, kind).sum()
}

/// The attack-type half of `MeleeDamageBonusTaken`'s percent term: `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT`
/// (114) for a ranged swing, `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT` (126) for a melee one, each
/// stacking as `(100 + amount) / 100`. No 1.12 spell carries aura 114, so the ranged arm is
/// present for symmetry with upstream and is inert on this dataset.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusTaken`
/// (`attType == RANGED_ATTACK ? SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT : SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT`).
pub(crate) fn weapon_damage_taken_pct(holder: &[auras::ActiveAura], ranged: bool) -> f64 {
    /// `SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN_PCT`. upstream: SpellAuraDefines.h.
    const MOD_RANGED_DAMAGE_TAKEN_PCT: u32 = 114;
    /// `SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN_PCT`. upstream: SpellAuraDefines.h.
    const MOD_MELEE_DAMAGE_TAKEN_PCT: u32 = 126;
    let kind = if ranged {
        MOD_RANGED_DAMAGE_TAKEN_PCT
    } else {
        MOD_MELEE_DAMAGE_TAKEN_PCT
    };
    percent_mult_product(all_amounts(holder, kind))
}

/// The whole `UNIT_MOD_DAMAGE_OFFHAND` `TOTAL_PCT` slot: the `0.5` an off-hand swing starts from,
/// multiplied by the holder's `SPELL_AURA_MOD_OFFHAND_DAMAGE_PCT` (122) amounts. The rogue and
/// shaman Dual Wield Specialization lines (`+10 … +50` and `+5 … +25`) are the reachable carriers,
/// so a rogue with rank 5 swings the off hand at `0.5 × 1.5 = 0.75` of the weapon roll rather than
/// half.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::Unit`
/// (`m_auraModifiersGroup[UNIT_MOD_DAMAGE_OFFHAND][TOTAL_PCT] = 0.5f`) and
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModOffhandDamagePercent`
/// (`HandleStatModifier(UNIT_MOD_DAMAGE_OFFHAND, TOTAL_PCT, amount, apply)`), as read by
/// `Player::CalculateMinMaxDamage`'s trailing `* total_pct`.
pub(crate) fn offhand_damage_mult(holder: &[auras::ActiveAura]) -> f64 {
    /// `SPELL_AURA_MOD_OFFHAND_DAMAGE_PCT`. upstream: SpellAuraDefines.h.
    const MOD_OFFHAND_DAMAGE_PCT: u32 = 122;
    /// The slot's starting value: an off-hand swing lands at half damage with no aura at all.
    const OFFHAND_BASE: f64 = 0.5;
    OFFHAND_BASE * total_pct_product(all_amounts(holder, MOD_OFFHAND_DAMAGE_PCT))
}

/// A player's shield block value from the `SHIELD_BLOCK_VALUE` base-mod group:
/// `(flat + SPELL_AURA_MOD_SHIELD_BLOCKVALUE) × SPELL_AURA_MOD_SHIELD_BLOCKVALUE_PCT`, floored at
/// 0. `flat` is the caller's shield-plus-strength term (the `FLAT_MOD` slot the equipped shield
/// fills, less the upstream `- 1`), aura 158 adds to that same flat slot, and aura 150 multiplies
/// the whole — the `PCT_MOD` slot, stacking multiplicatively with the same `-100 → -200` hack-fix
/// as every other percent slot.
///
/// Aura 158's carriers are the ~21 "Block Value N" shield equip spells and Presence of Might;
/// aura 150's are the paladin and warrior Shield Specialization talent lines (`+5 … +30`).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetShieldBlockValue`
/// (`(m_auraBaseMod[SHIELD_BLOCK_VALUE][FLAT_MOD] + GetStat(STAT_STRENGTH) / 20 - 1) *
/// m_auraBaseMod[SHIELD_BLOCK_VALUE][PCT_MOD]`), fed by
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleShieldBlockValue`.
pub(crate) fn shield_block_value(flat: i32, holder: &[auras::ActiveAura]) -> u32 {
    /// `SPELL_AURA_MOD_SHIELD_BLOCKVALUE`. upstream: SpellAuraDefines.h.
    const MOD_SHIELD_BLOCKVALUE: u32 = 158;
    /// `SPELL_AURA_MOD_SHIELD_BLOCKVALUE_PCT`. upstream: SpellAuraDefines.h.
    const MOD_SHIELD_BLOCKVALUE_PCT: u32 = 150;
    let flat = flat + all_amounts(holder, MOD_SHIELD_BLOCKVALUE).sum::<i32>();
    let pct = total_pct_product(all_amounts(holder, MOD_SHIELD_BLOCKVALUE_PCT));
    let value = f64::from(flat) * pct;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "block value is a small bounded amount, floored at 0 before the cast"
    )]
    if value > 0.0 { value as u32 } else { 0 }
}

/// The flat `TOTAL_VALUE` addition to a unit's maximum health from its
/// `SPELL_AURA_MOD_INCREASE_HEALTH` (34) auras. The misc value is unused on all 1.12 carriers, so
/// every amount counts.
///
/// The reachable carriers are the druid form passives — Bear Form (1178) `+20` and Dire Bear Form
/// (9635) `+600` — alongside the "Health"/"Physical Prowess" item and enchant lines and the
/// scripted `Growl of Fortitude` / `Warchief's Blessing`.
///
/// Upstream's per-spell arms differ only in what they do to *current* health on apply and remove
/// (the 1178/9635 arm restores the health percentage, the 4148/12976/16609 arm shifts current
/// health by the same amount); the max-health contribution is the same `UNIT_MOD_HEALTH`
/// `TOTAL_VALUE` add in every arm, which is what this fold reproduces. The 1178/9635 percentage
/// arm rides the modifier refresh instead (`aura_state::keep_health_ratio`); the current-health
/// half of the 4148/12976/16609 arm is `aura_state::shift_health_on_apply` / `shift_health_on_remove`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
/// (`HandleStatModifier(UNIT_MOD_HEALTH, TOTAL_VALUE, amount, apply)`) as read by
/// classic/src/game/Entities/StatSystem.cpp `Unit::UpdateMaxHealth`.
pub(crate) fn max_health_flat(holder: &[auras::ActiveAura]) -> i32 {
    /// `SPELL_AURA_MOD_INCREASE_HEALTH`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_INCREASE_HEALTH: u32 = 34;
    all_amounts(holder, MOD_INCREASE_HEALTH).sum()
}

/// The flat `TOTAL_VALUE` addition to a unit's maximum power of type `power` from its
/// `SPELL_AURA_MOD_INCREASE_ENERGY` (35) auras — the aura's misc value *is* the `Powers` index
/// (`0` mana, `3` energy), not a bitmask. The "Mental Acuity"/"Minor Mana" enchant line is the
/// mana-side carrier; the rogue talent Vigor (14983) carries misc `3` for `+10` energy.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseEnergy`
/// (`HandleStatModifier(UNIT_MOD_POWER_START + powerType, TOTAL_VALUE, amount, apply)`) as read by
/// classic/src/game/Entities/StatSystem.cpp `Unit::UpdateMaxPower`.
pub(crate) fn max_power_flat(holder: &[auras::ActiveAura], power: i32) -> i32 {
    /// `SPELL_AURA_MOD_INCREASE_ENERGY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_INCREASE_ENERGY: u32 = 35;
    stat_amounts(holder, MOD_INCREASE_ENERGY, power).sum()
}

/// The `TOTAL_PCT` multiplier on a unit's maximum power of type `power` from its
/// `SPELL_AURA_MOD_INCREASE_ENERGY_PERCENT` (132) auras, stacking multiplicatively like every
/// other percent slot. As with aura 35 the misc value is the `Powers` index; every 1.12 carrier is
/// mana (`0`): the mage talent Arcane Mind, the shaman talents Ancestral Knowledge and Mental
/// Strength, and the priest/warlock equivalents.
///
/// Upstream's handler *also* does `ModifyPower(powerType, ±amount)`, adding the raw percentage as
/// a flat point change to current power on apply and taking it back on expiry (Arcane Mind's 10%
/// hands out 10 mana). That nudge is an upstream bug and is not ported anywhere: the maximum
/// changes and the current pool is only clamped to it — see `UPSTREAM_BUGS.md` (A percent max-power
/// aura adds its percentage to current power as flat points).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseEnergyPercent`
/// (`HandleStatModifier(UNIT_MOD_POWER_START + powerType, TOTAL_PCT, amount, apply)`) as read by
/// classic/src/game/Entities/StatSystem.cpp `Unit::UpdateMaxPower`.
pub(crate) fn max_power_pct(holder: &[auras::ActiveAura], power: i32) -> f64 {
    /// `SPELL_AURA_MOD_INCREASE_ENERGY_PERCENT`. upstream: SpellAuraDefines.h.
    const MOD_INCREASE_ENERGY_PERCENT: u32 = 132;
    total_pct_product(stat_amounts(holder, MOD_INCREASE_ENERGY_PERCENT, power))
}

/// The victim-side flat ranged attack-power bonus every ranged attacker against `victim` enjoys:
/// the sum of its `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS` (127) amounts, misc value
/// ignored (it is `0` on every 1.12 carrier).
///
/// The carriers are Hunter's Mark (1130 `+20`, 14323 `+45`, 14324 `+75`, 14325 `+110`) and Expose
/// Weakness (23577 `+450`) — the whole point of marking a target. The aura id is **127**; `163` is
/// `SPELL_AURA_MOD_CRIT_DAMAGE_BONUS`, a `HandleUnused` row with zero 1.12 carriers, so reading it
/// instead silently dropped every Hunter's Mark.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone`
/// (the `attType == RANGED_ATTACK` arm's
/// `APbonus += victim->GetTotalAuraModifier(SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS)`);
/// the id itself is classic/src/game/Spells/SpellAuraDefines.h.
pub(crate) fn ranged_ap_attacker_bonus(victim: &[auras::ActiveAura]) -> i32 {
    /// `SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS`. upstream: SpellAuraDefines.h:262.
    const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 127;
    all_amounts(victim, RANGED_ATTACK_POWER_ATTACKER_BONUS).sum()
}

/// The attacker's `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS` (131) bonus against a victim whose
/// creature type is in `creature_type_mask` — the ranged twin of
/// `SPELL_AURA_MOD_MELEE_ATTACK_POWER_VERSUS` (102), which the melee swing already folds. Every
/// 1.12 carrier is item-borne: the "of Beast Slaying / Demon Slaying / Undead Slayer / Dragon
/// Slaying / Elemental Slaying" suffix line, the Giantstalker and Dragonstalker set bonuses, and
/// the Argent Dawn rewards Seal of the Dawn and Champion of the Dawn. The amount is flat attack
/// power and rides the usual `AP/14 × weapon speed` conversion.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone`
/// (the `attType == RANGED_ATTACK` arm's
/// `APbonus += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS, creatureTypeMask)`).
pub(crate) fn ranged_ap_versus(attacker: &[auras::ActiveAura], creature_type_mask: u32) -> i32 {
    /// `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS`. upstream: SpellAuraDefines.h. (140 is
    /// `SPELL_AURA_MOD_RANGED_HASTE`, a different aura.)
    const MOD_RANGED_ATTACK_POWER_VERSUS: u32 = 131;
    masked_amounts(attacker, MOD_RANGED_ATTACK_POWER_VERSUS, creature_type_mask).sum()
}

/// A unit's block chance before the defense-skill difference is folded in: `base` (the flat 5% a
/// creature, or a player wielding a shield with the Block passive, starts from) plus every
/// `SPELL_AURA_MOD_BLOCK_PERCENT` (51) amount the unit holds. The aura sum ignores the misc value,
/// which is `0` on all 77 of the 1.12 carriers.
///
/// Upstream reaches the same number down two paths that agree: a player recomputes
/// `m_modBlockChance = 5 + GetTotalAuraModifier(SPELL_AURA_MOD_BLOCK_PERCENT)` in
/// `UpdateBlockPercentage`, while a creature accumulates the amounts straight into
/// `m_modBlockChance`; `GetBlockChance` then returns the creature's 5% base plus that field. Both
/// leave the skill term and the 0..100 clamp to `CalculateEffectiveBlockChance`.
///
/// Warrior Shield Block (2565) is `+75`, paladin Holy Shield `+30`, the Shield Specialization and
/// Redoubt talents `+1..+18`, and the shield-enchant "Increased Block" line `+1..+20`; Decimate
/// (13459) is the one negative at `-70`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetBlockChance` +
/// classic/src/game/Entities/StatSystem.cpp `Player::UpdateBlockPercentage`, fed by
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModBlockPercent`.
pub(crate) fn block_chance_of(base: f32, holder: &[auras::ActiveAura]) -> f32 {
    /// `SPELL_AURA_MOD_BLOCK_PERCENT`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const MOD_BLOCK_PERCENT: u32 = 51;
    base + to_f32_mod(all_amounts(holder, MOD_BLOCK_PERCENT).sum::<i32>())
}

/// Whether `holder`'s aura-granted **dispel-type** immunities reject `spell` outright — the
/// holder-side half of `SPELL_AURA_DISPEL_IMMUNITY` (41), whose misc value names one `DispelType`.
/// A holder registered for a dispel type refuses every spell whose `Dispel` field is that type.
///
/// The 1.12 carriers, all reachable: Stoneform (20594 poison, 20612 disease) is how a dwarf shrugs
/// off poisons and diseases for the duration; Flare (1543, misc 5 `DISPEL_STEALTH`) is why nobody
/// re-stealths inside one; Faerie Fire (770/778/9749/9907 and the four feral ranks, misc 6
/// `DISPEL_INVISIBILITY`) is why the target cannot vanish into invisibility; Nullify Poison (550),
/// Nullify Disease (2871), Resist Poison (6513) and Abolish Magic (776) register the rest.
///
/// As upstream (and vMaNGOS) write it there is no `Dispel == 0` guard: an aura registering
/// `DISPEL_NONE` would make its holder immune to every dispel-less spell, which is what such a
/// registration literally asks for. No 1.12 row carries misc `0` on aura 41, so the case never
/// arises; it is the comparison's plain meaning, not an upstream bug.
///
/// Upstream keeps these in `m_spellImmune[IMMUNITY_DISPEL]`, appended and removed by the aura
/// handler; we read the same auras at the point of use, which needs no second copy to keep in sync.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModDispelImmunity`
/// (`ApplySpellDispelImmunity` → `ApplySpellImmune(aura, IMMUNITY_DISPEL, type, apply)`) as
/// consulted by classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell` (its first arm,
/// `itr.type == spellInfo->Dispel`).
pub(crate) fn spell_dispel_immune(
    spell: &spells::SpellTemplate,
    holder: &[auras::ActiveAura],
) -> bool {
    /// `SPELL_AURA_DISPEL_IMMUNITY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const DISPEL_IMMUNITY: u32 = 41;
    holder.iter().any(|aura| {
        aura.modifiers.iter().any(|&(kind, misc, _)| {
            kind == DISPEL_IMMUNITY && u32::try_from(misc).is_ok_and(|misc| misc == spell.dispel)
        })
    })
}

/// The effect slots of `spell` (from the `live` mask) that survive `holder`'s aura-granted
/// immunities: a slot whose `Effect` id the holder is immune to (`SPELL_AURA_EFFECT_IMMUNITY` 37),
/// whose `EffectMechanic` it is immune to (`SPELL_AURA_MECHANIC_IMMUNITY` 77 and its bitmask form
/// 147), or whose `EffectApplyAuraName` it is immune to (`SPELL_AURA_STATE_IMMUNITY` 38), is
/// dropped and the rest still land — so a Frostbolt on a snare-immune target still deals its
/// damage, and a Fear on a Recklessness'd warrior still ticks whatever else it carries.
///
/// The three arms are checked in upstream's order (effect id, then mechanic, then applied aura);
/// the result is the same either way, since each merely clears the slot's bit.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpellEffect`
/// (the `m_spellImmune[IMMUNITY_EFFECT]` arm, the `EffectMechanic[index]` arm and the
/// `EffectApplyAuraName[index]` / `m_spellImmune[IMMUNITY_STATE]` arm).
pub(crate) fn effect_immune_mask(
    spell: &spells::SpellTemplate,
    live: u8,
    holder: &[auras::ActiveAura],
) -> u8 {
    let mut allowed = live;
    for index in 0..spell.effect.len() {
        let bit = 1_u8 << index;
        if allowed & bit == 0 {
            continue;
        }
        let effect = spell.effect.get(index).copied().unwrap_or(0);
        let mechanic = spell.effect_mechanic.get(index).copied().unwrap_or(0);
        let applied_aura = spell.apply_aura.get(index).copied().unwrap_or(0);
        if aura_effect_immune(holder, effect)
            || aura_mechanic_immune(holder, mechanic)
            || aura_state_immune(holder, applied_aura)
        {
            allowed &= !bit;
        }
    }
    allowed
}

/// Whether the holder carries a `SPELL_AURA_STATE_IMMUNITY` (38) aura naming `aura_type` — the
/// holder-side `m_spellImmune[IMMUNITY_STATE]` list. Recklessness (13847) names `7`
/// (`SPELL_AURA_MOD_FEAR`), Thickskull (829), Healer Champion (21561), Axe Flurry (24018) and Blood
/// Siphon (24322/24323) name `12` (`SPELL_AURA_MOD_STUN`), Attract Rager (20544), Crystal Prison
/// (23015), Periodic Knock Away (21737) and Immune Effect: Taunt & `AttackMe` (26602) name `11`
/// (`SPELL_AURA_MOD_TAUNT`) — the taunt-immunity every raid boss carrying it relies on. Aura type
/// `0` (an effect that applies no aura) is never immune.
///
/// Upstream keeps the list on the unit, appended and removed by the aura handler; reading the auras
/// at the point of use needs no second copy to keep in sync.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModStateImmunity`
/// (`ApplySpellImmune(this, IMMUNITY_STATE, m_modifier.m_miscvalue, apply)`).
pub(crate) fn aura_state_immune(holder: &[auras::ActiveAura], aura_type: u32) -> bool {
    /// `SPELL_AURA_STATE_IMMUNITY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
    const STATE_IMMUNITY: u32 = 38;
    aura_type != 0
        && holder.iter().any(|aura| {
            aura.modifiers.iter().any(|&(kind, misc, _)| {
                kind == STATE_IMMUNITY && u32::try_from(misc).is_ok_and(|misc| misc == aura_type)
            })
        })
}

/// Maps a validation failure onto the client's cast-failure reason byte.
pub(crate) fn cast_reason(fail: spells::CastFail) -> crate::spells::CastFailure {
    use crate::spells::CastFailure as Reason;
    use spells::CastFail;
    match fail {
        CastFail::NoPower => Reason::NO_POWER,
        CastFail::NotReady => Reason::NOT_READY,
        CastFail::OutOfRange => Reason::OUT_OF_RANGE,
        CastFail::BadTargets => Reason::BAD_TARGETS,
    }
}

/// Maps a native spell script's [`CastDenied`](crate::scripts::CastDenied) to the wire reason.
pub(crate) fn cast_denied_reason(denied: crate::scripts::CastDenied) -> crate::spells::CastFailure {
    use crate::spells::CastFailure as Reason;
    match denied {
        crate::scripts::CastDenied::BadTargets => Reason::BAD_TARGETS,
        crate::scripts::CastDenied::CasterAuraState => Reason::CASTER_AURASTATE,
        crate::scripts::CastDenied::AuraBounced => Reason::AURA_BOUNCED,
        crate::scripts::CastDenied::NothingToDispel => Reason::NOTHING_TO_DISPEL,
        crate::scripts::CastDenied::BadImplicitTargets => Reason::BAD_IMPLICIT_TARGETS,
        crate::scripts::CastDenied::Highlevel => Reason::HIGHLEVEL,
        crate::scripts::CastDenied::TargetAurastate => Reason::TARGET_AURASTATE,
        crate::scripts::CastDenied::TooManyOfItem => Reason::TOO_MANY_OF_ITEM,
    }
}

/// Whether `spell` is present among `auras` (slice of `(spell_id, stacks)`) at `>= min_stacks`
/// stacks. `min_stacks` is clamped to at least 1 so a `0`-stack expectation still requires the
/// aura to exist, matching the reference's `GetStackAmount() >= amount` with the implicit minimum.
///
/// upstream: the `GetSpellAuraHolder(spellId)->GetStackAmount() >= amount` test the `TARGET_AURA` /
/// `TARGET_MISSING_AURA` arms share.
pub(crate) fn aura_present_at_stacks(auras: &[(u32, u32)], spell: u32, min_stacks: u32) -> bool {
    let min_stacks = min_stacks.max(1);
    auras
        .iter()
        .any(|&(id, stacks)| id == spell && stacks >= min_stacks)
}

/// Whether a creature spell-hit event row matches a landed spell. A row matches when its spell id
/// (`row_spell`) is `0` or equals the cast (`spell_id`) **and** the cast's school mask
/// (`1 << school`) intersects the row's school mask (`row_school_mask`, `0xFFFF_FFFF` = any). Shared
/// by `EVENT_T_SPELLHIT` and `EVENT_T_SPELLHIT_TARGET`. upstream: `CreatureEventAI::SpellHit` /
/// `SpellHitTarget` (`(!spellId || id == spellId) && (GetSchoolMask(school) & schoolMask)`).
pub(crate) fn spell_hit_event_matches(
    row_spell: u32,
    row_school_mask: u32,
    spell_id: u32,
    school: u8,
) -> bool {
    (row_spell == 0 || row_spell == spell_id) && ((1_u32 << school) & row_school_mask) != 0
}

/// Whether a spell's damage school is frost — the precondition for a stun/root setting
/// `AURA_STATE_FROZEN`. The school is a single value; its mask is `1 << school`, so frost is
/// simply `SPELL_SCHOOL_FROST`. upstream: `GetSpellSchoolMask(...) & SPELL_SCHOOL_MASK_FROST`.
pub(crate) fn is_frost_school(school: u8) -> bool {
    /// `SPELL_SCHOOL_FROST`. upstream: SharedDefines.h.
    const SPELL_SCHOOL_FROST: u8 = 4;
    school == SPELL_SCHOOL_FROST
}

/// The multiplier a single `SPELL_AURA_MOD_SCALE` effect of `amount` percent applies to
/// `OBJECT_FIELD_SCALE_X`: `(100 + amount) / 100`. The amount is floored at `-99` so a `-100`
/// shrink leaves a sliver of model instead of collapsing it to zero (and stays exactly invertible).
/// upstream: `Object::ApplyPercentModFloatValue` (`val = val != -100 ? val : -99.9`).
pub(crate) fn scale_aura_factor(amount: i32) -> f32 {
    #[expect(clippy::cast_precision_loss, reason = "small percentage arithmetic")]
    let percent = amount.max(-99) as f32;
    (100.0 + percent) / 100.0
}

/// The summed stealth *strength* of the `SPELL_AURA_MOD_STEALTH` (16) / `SPELL_AURA_MOD_STEALTH_LEVEL`
/// (154) modifiers among `auras` (`None` = no such modifier). This is the detection-difficulty value,
/// **not** the stealth state — a unit with only a 154 modifier contributes strength but is not
/// stealthed (see [`is_stealth_state_of`]). The amount is the value each aura rolled at apply time via
/// the standard effect-value routine. upstream: `VisibilityData::AddStealthStrength(m_modifier.m_amount)`.
pub(crate) fn stealth_strength_of(auras: &[auras::ActiveAura]) -> Option<i32> {
    let mut strength = None;
    for aura in auras {
        for &(kind, _misc, amount) in &aura.modifiers {
            if kind == auras::AURA_MOD_STEALTH || kind == AURA_MOD_STEALTH_LEVEL {
                *strength.get_or_insert(0) += amount;
            }
        }
    }
    strength
}

/// `SPELL_AURA_MOD_STEALTH_LEVEL`. upstream: SpellAuraDefines.h.
pub(crate) const AURA_MOD_STEALTH_LEVEL: u32 = 154;

/// Whether `auras` put the holder into a stealth *state* — i.e. contain a `SPELL_AURA_MOD_STEALTH`
/// (16) modifier. A bare `SPELL_AURA_MOD_STEALTH_LEVEL` (154) modifier (the Night Elf passive
/// Shadowmeld) only raises detection strength via [`stealth_strength_of`] and does not stealth the
/// holder. upstream: `Aura::HandleModStealth` sets the state; `HandleModStealthLevel` does not.
pub(crate) fn is_stealth_state_of(auras: &[auras::ActiveAura]) -> bool {
    auras.iter().any(|aura| {
        aura.modifiers
            .iter()
            .any(|&(kind, _, _)| kind == auras::AURA_MOD_STEALTH)
    })
}

/// Whether any `SPELL_AURA_SCHOOL_IMMUNITY` (39) modifier among `auras` covers a school in
/// `school_mask`. The modifier's misc value is a `SpellSchoolMask`; immunity to any overlapping
/// school swallows the whole hit. upstream: `Unit::IsImmuneToDamage`'s `itr.type & shoolMask` walk.
pub(crate) fn school_mask_immune(auras: &[auras::ActiveAura], school_mask: u32) -> bool {
    /// `SPELL_AURA_SCHOOL_IMMUNITY`. upstream: SpellAuraDefines.h.
    const SCHOOL_IMMUNITY: u32 = 39;
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .any(|&(kind, misc, _)| kind == SCHOOL_IMMUNITY && misc.unsigned_abs() & school_mask != 0)
}

/// Whether the unit takes NO damage of the schools in `school_mask`: it holds either a
/// `SPELL_AURA_SCHOOL_IMMUNITY` (39) or a `SPELL_AURA_DAMAGE_IMMUNITY` (40) aura covering one of
/// them — upstream checks `m_spellImmune[IMMUNITY_SCHOOL]` and `[IMMUNITY_DAMAGE]` in that order.
///
/// The two differ in reach: school immunity also rejects the SPELL (`Unit::IsImmuneToSpell`), while
/// damage immunity only zeroes damage, so this is the damage chokepoint's gate and
/// [`school_mask_immune`] stays the spell-level one. The 1.12 damage-immunity carriers are Self
/// Invulnerability (16621), Sanctuary (2351/2353/2354), Shadowskin (409/410/411), Blur III (863)
/// and Water Bubble (7383) against physical, plus Stoneskin (28995), Stun Self + Immune (28782) and
/// Ward of Myzrael (4932) against wider masks.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToDamage`, fed by
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModDmgImmunity`.
pub(crate) fn damage_school_immune(auras: &[auras::ActiveAura], school_mask: u32) -> bool {
    /// `SPELL_AURA_DAMAGE_IMMUNITY`. upstream: SpellAuraDefines.h.
    const DAMAGE_IMMUNITY: u32 = 40;
    school_mask_immune(auras, school_mask)
        || auras
            .iter()
            .flat_map(|aura| &aura.modifiers)
            .any(|&(kind, misc, _)| {
                kind == DAMAGE_IMMUNITY && misc.unsigned_abs() & school_mask != 0
            })
}

/// Composes byte 1 of `PLAYER_FIELD_BYTES2` from the two visibility-sense bits the engine drives:
/// the stealth UI bit (`PLAYER_FIELD_BYTE2_STEALTH` = 0x20) and the "detect amore" bit
/// (`PLAYER_FIELD_BYTE2_DETECT_AMORE` = 0x01). Byte 1 sits in bits 8..15 of the field word, so each
/// flag is shifted up a byte. upstream: Player.h `PlayerFieldByte2Flags` — both
/// `Aura::HandleModStealth` and `Aura::HandleDetectAmore` flip a single bit in this byte.
pub(crate) fn player_bytes2_word(stealthed: bool, detect_amore: bool) -> u32 {
    const STEALTH_BIT: u32 = 0x20 << 8;
    const DETECT_AMORE_BIT: u32 = 0x01 << 8;
    let mut word = 0;
    if stealthed {
        word |= STEALTH_BIT;
    }
    if detect_amore {
        word |= DETECT_AMORE_BIT;
    }
    word
}

/// Selects which aura stacks a dispel of strength `count` removes from `pool` (one entry per
/// eligible holder, `(holder_key, stack_count, miss_chance)`). Each pick takes one stack from a
/// uniformly random holder and drops the holder from the pool once depleted, with a per-holder
/// chance, in percent, that the pick FAILS: a failed pick still uses up one of the `count` picks and one of the
/// holder's stacks, but strips nothing and lands the holder's key in the failure list instead.
/// Returns `(removed, failed)` — the per-holder tally to remove, keyed by `(spell, caster)` as
/// upstream's success list is (`GetId() == … && GetCasterGuid() == …`), and one failed key per
/// failed pick.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::ProcessDispelList` (:2528-2569 —
/// `if (roll_chance_i(miss_chance)) failList.push_back(spellInfo->Id); else …successList`)
pub(crate) fn pick_dispels_resisted<K: Copy + PartialEq>(
    mut pool: Vec<(K, u32, i64)>,
    count: usize,
    rng: &mut impl rand::Rng,
) -> (Vec<(K, u32)>, Vec<K>) {
    let mut removed: Vec<(K, u32)> = Vec::new();
    let mut failed: Vec<K> = Vec::new();
    for _ in 0..count {
        if pool.is_empty() {
            break;
        }
        let idx = rng.random_range(0..pool.len());
        let Some(entry) = pool.get_mut(idx) else {
            break;
        };
        let (spell, miss_chance) = (entry.0, entry.2);
        entry.1 -= 1;
        if entry.1 == 0 {
            pool.swap_remove(idx);
        }
        // `roll_chance_i(miss_chance)`: `miss_chance > urand(0, 99)`.
        if miss_chance > rng.random_range(0..100_i64) {
            failed.push(spell);
            continue;
        }
        match removed
            .iter_mut()
            .find(|(candidate, _)| *candidate == spell)
        {
            Some((_, tally)) => *tally += 1,
            None => removed.push((spell, 1)),
        }
    }
    (removed, failed)
}

/// One holder as `IsSimilarExistingAuraStronger` reads it: its spell template plus the per-stack
/// modifier amount at each of the three effect slots (`m_amount / GetStackAmount()`), `0` where the
/// holder carries no aura on that slot.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger`
#[derive(Debug, Clone, Copy)]
pub(crate) struct SimilarAuraHolder<'a> {
    /// The holder's spell.
    pub(crate) spell: &'a spells::SpellTemplate,
    /// Per-stack amounts indexed by effect slot.
    pub(crate) amounts: [i32; spells::MAX_EFFECT_INDEX],
}

/// Whether `existing` carries a similar aura effect stronger than `incoming`'s — the guard that
/// keeps a stronger existing aura when a weaker conflicting one tries to land.
///
/// Effect SLOTS are paired by `IsSimilarAuraEffect` (same `Effect`, same `EffectApplyAuraName`,
/// same per-effect positivity), each side's slot consumed at most once via the two effect masks;
/// the paired per-stack amounts then compare by magnitude when neither is positive and signed
/// otherwise, so a positive existing effect outranks a negative incoming one.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger` /
/// `IsSimilarAuraEffect`
pub(crate) fn similar_existing_stronger(
    incoming: &SimilarAuraHolder<'_>,
    existing: &SimilarAuraHolder<'_>,
) -> bool {
    similar_existing_stronger_masked(incoming, existing, u32::from(spells::ALL_EFFECTS))
}

/// [`similar_existing_stronger`] over only the incoming effect slots in `affected_mask` — the
/// cast-time overload `Spell::CheckCast` calls with the spell's check-cast effect mask and the
/// amounts it computed for exactly those slots.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger(caster, entry,
/// existing, affectedMask, amounts)` (:1602-1638)
pub(crate) fn similar_existing_stronger_masked(
    incoming: &SimilarAuraHolder<'_>,
    existing: &SimilarAuraHolder<'_>,
    affected_mask: u32,
) -> bool {
    // Slots already compared, so neither side pairs twice.
    let (mut effectmask1, mut effectmask2) = (0_u32, 0_u32);
    for slot in 0..spells::MAX_EFFECT_INDEX {
        if affected_mask & (1 << slot) == 0 {
            continue;
        }
        for existing_slot in 0..spells::MAX_EFFECT_INDEX {
            if !spells::is_similar_aura_effect(incoming.spell, slot, existing.spell, existing_slot)
                || effectmask1 & (1 << slot) != 0
                || effectmask2 & (1 << existing_slot) != 0
            {
                continue;
            }
            effectmask1 |= 1 << slot;
            effectmask2 |= 1 << existing_slot;
            let mut value = incoming.amounts.get(slot).copied().unwrap_or(0);
            let mut value2 = existing.amounts.get(existing_slot).copied().unwrap_or(0);
            // Two reductions compare by magnitude; every other pair compares signed, so a positive
            // existing effect beats a negative incoming one. A zero amount (a holder missing the
            // aura on that slot) counts as a reduction of nothing: upstream's strict `< 0` let it
            // refuse a real reduction (`0 > -30`) and be let in over one — fixed here, see
            // UPSTREAM_BUGS.md (A zero-strength aura outranks a real reduction).
            if value <= 0 && value2 <= 0 {
                value = value.saturating_abs();
                value2 = value2.saturating_abs();
            }
            if value2 > value {
                return true;
            }
        }
    }
    false
}

/// The power a `SPELL_EFFECT_POWER_DRAIN` siphons (`min(rolled, current)`) and the energy the
/// caster gains from it (`drained × multiplier`). `shares_pool` is whether the caster drains its
/// own power type from a distinct unit — only then does the multiplier (0 ⇒ default 1×) apply;
/// otherwise the caster gains nothing. upstream: `Spell::EffectPowerDrain` (`new_damage` +
/// `gainMultiplier` block).
pub(crate) fn power_drain_amounts(
    rolled: u32,
    current: u32,
    multiplier: f32,
    shares_pool: bool,
) -> (u32, u32) {
    let drained = rolled.min(current);
    if !shares_pool {
        return (drained, 0);
    }
    let gain_multiplier = if multiplier > 0.0 { multiplier } else { 1.0 };
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small bounded power gain"
    )]
    let gain = (drained as f32 * gain_multiplier) as u32;
    (drained, gain)
}

/// The power a `SPELL_EFFECT_POWER_BURN` removes (`min(rolled, current)`) and the school damage it
/// becomes (`burned × multiplier`). Unlike drain, the multiplier is taken literally — a row with a
/// zero `EffectMultipleValue` deals no damage. upstream: `Spell::EffectPowerBurn`.
pub(crate) fn power_burn_amounts(rolled: u32, current: u32, multiplier: f32) -> (u32, u32) {
    let burned = rolled.min(current);
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small bounded burn-to-damage conversion"
    )]
    let burn_damage = (burned as f32 * multiplier) as u32;
    (burned, burn_damage)
}

/// Whether a forced per-effect trigger `chance` (percent) skips the effect given a `roll` in
/// `1..=100`: a 0% chance always skips, otherwise the effect runs only when the roll is within the
/// chance (`roll <= chance`). upstream: `Spell::HandleEffect`'s
/// `if (m_effectTriggerChance[i] == 0 || irand(1,100) > chance) return;`.
pub(crate) fn effect_chance_skips(chance: u8, roll: u32) -> bool {
    chance == 0 || roll > u32::from(chance)
}

/// Whether a `SPELL_EFFECT_SANCTUARY` cast also frees its caster from root — true only for the rogue
/// Vanish family (`SPELLFAMILY_ROGUE`, family flag `0x800`). The pure core of the Vanish branch of
/// [`MapState::effect_sanctuary`]. upstream: `Spell::EffectSanctuary`'s
/// `IsFitToFamily(SPELLFAMILY_ROGUE, 0x800)` guard.
pub(crate) fn sanctuary_clears_caster_root(family_name: u32, family_flags: u64) -> bool {
    /// Vanish's `SpellFamilyFlags` bit (`uint64(0x0000000000000800)`).
    const VANISH_FAMILY_FLAG: u64 = 0x0000_0000_0000_0800;
    family_name == spells::SPELLFAMILY_ROGUE && family_flags & VANISH_FAMILY_FLAG != 0
}

/// The pre-roll verdict every candidate target gets before any avoidance die is thrown:
///
/// * `Some(SpellMiss::IMMUNE)` — an immunity rejects the spell outright, so the target belongs
///   in the `SPELL_GO` **miss** list (the client prints "Immune") and no effect, damage log or heal
///   log may be produced for it.
/// * `Some(SpellMiss::NONE)` — the spell cannot be avoided at all (a spell whose effects are all
///   positive toward this target, or — `self_resist_suppressed` — a channeled spell striking its
///   own caster through a caster-anchored mode), so it lands without a roll. A plain hostile
///   self-hit is judged like any other negative hit: its caster's immunities answer it.
/// * `None` — the caller must roll the melee/ranged/magic avoidance dice.
///
/// Three immunities are consulted, in upstream's order: the holder's dispel immunity
/// (`SPELL_AURA_DISPEL_IMMUNITY` 41) and its spell-wide mechanic immunity
/// (`SPELL_AURA_MECHANIC_IMMUNITY` 77) — both of which also reject a *beneficial* or self-cast
/// spell, and only the negative branch of which honours `SPELL_ATTR_NO_IMMUNITIES` — and then, for
/// a negative spell aimed at somebody else, the school immunity
/// (`SPELL_AURA_SCHOOL_IMMUNITY` 39) that Divine Shield (642/1020), Divine Protection (498/5573),
/// Blessing of Protection (1022/5599) and Banish (710) grant. All three are `Unit::IsImmuneToSpell`,
/// which `SpellHitResult` answers with `SPELL_MISS_IMMUNE`. (`SPELL_MISS_IMMUNE2` is a different
/// thing: `WriteSpellGoTargets`' rewrite of a target whose per-effect immunities left no effect to
/// land, which no school, dispel or spell-wide mechanic immunity causes.)
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2915-2919, :2943-2952 —
/// its `IsImmuneToSpell` arms)
///
/// `positive` is upstream's `IsPositiveEffectMask(spellInfo, effectMask, caster, pVictim)` (and
/// not `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`): only a positive spell skips the
/// die. A harmful spell with no damage effect at all — Polymorph, Fear, Sap, a curse — is NOT
/// positive, so it is rolled like any other. `effect_mask` is the effects reaching this target
/// (upstream's `targetInfo.effectMask`): a spell all of whose reaching effects deal damage answers
/// `SPELL_MISS_IMMUNE` to a target immune to its school's damage, in both arms.
///
/// Both school-immunity arms answer to `CanPierceImmuneAura` (see [`spell_school_immune`]); the
/// negative arm runs only when the spell is not `SPELL_ATTR_NO_IMMUNITIES`.
pub(crate) fn spell_immunity_verdict<'store>(
    spell: &spells::SpellTemplate,
    holder: &[auras::ActiveAura],
    self_resist_suppressed: bool,
    positive: bool,
    effect_mask: u8,
    lookup: &dyn Fn(u32) -> Option<&'store spells::SpellTemplate>,
) -> Option<SpellMiss> {
    /// `SPELL_ATTR_NO_IMMUNITIES` (`Attributes` bit 29) — the spell ignores immunity entirely.
    /// upstream: classic/src/game/Spells/SpellDefines.h.
    const NO_IMMUNITIES: u32 = 0x2000_0000;
    let school_mask = 1_u32 << spell.school;
    // `IsSpellEffectsDamage(*spellInfo, effectMask) && pVictim->IsImmuneToDamage(schoolMask)`.
    let damage_immune = || {
        spells::is_spell_effects_damage(spell, effect_mask)
            && damage_school_immune(holder, school_mask)
    };
    if positive {
        if spell_dispel_immune(spell, holder) || spell_mechanic_immune(spell, holder) {
            return Some(SpellMiss::IMMUNE);
        }
        // `IsImmuneToSpell`'s school arm still answers a positive spell: only an immunity aura that
        // is itself positive lets a positive spell through (a heal reaches a Divine Shielded
        // paladin, never a Banished player). upstream: `Unit::SpellHitResult` (:2915-2919).
        if spell_school_immune(spell, holder, true, lookup) {
            return Some(SpellMiss::IMMUNE);
        }
        // "Check for immune to damage as hit result if spellInfo hit composed entirely out of
        // damage effects". upstream: `Unit::SpellHitResult` (:2921-2923).
        if damage_immune() {
            return Some(SpellMiss::IMMUNE);
        }
        return Some(SpellMiss::NONE);
    }
    // The channeled self-resist suppression: a channeled spell striking its own caster through a
    // caster-anchored mode lands unrolled, ahead of the negative immunity arms.
    // upstream: `Unit::SpellHitResult` (:2927-2935)
    if self_resist_suppressed {
        return Some(SpellMiss::NONE);
    }
    // `if (!spellInfo->HasAttribute(SPELL_ATTR_NO_IMMUNITIES))` around both negative checks.
    // upstream: `Unit::SpellHitResult` (:2949-2958).
    if spell.attributes & NO_IMMUNITIES != 0 {
        return None;
    }
    if spell_dispel_immune(spell, holder)
        || spell_school_immune(spell, holder, false, lookup)
        || spell_mechanic_immune(spell, holder)
    {
        return Some(SpellMiss::IMMUNE);
    }
    if damage_immune() {
        return Some(SpellMiss::IMMUNE);
    }
    None
}

/// `Unit::IsImmuneToSpell` over the holder's aura-granted immunities alone: its dispel arm
/// (`SPELL_AURA_DISPEL_IMMUNITY` 41), its school arm (`SPELL_AURA_SCHOOL_IMMUNITY` 39, under the
/// positive-exemption and pierce rules of [`spell_school_immune`]) and its spell-wide mechanic arm
/// (`SPELL_AURA_MECHANIC_IMMUNITY` 77 / 147) — NOT `IsImmuneToDamage`, which
/// [`spell_immunity_verdict`] folds into the same `SPELL_MISS_IMMUNE`. For the callers that ask the
/// question on its own: `Spell::CheckCast`'s positive-spell refusal and a dynamic object's
/// per-target filter.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell` (:7343-7383)
pub(crate) fn aura_immune_to_spell<'store>(
    spell: &spells::SpellTemplate,
    holder: &[auras::ActiveAura],
    positive: bool,
    lookup: &dyn Fn(u32) -> Option<&'store spells::SpellTemplate>,
) -> bool {
    spell_dispel_immune(spell, holder)
        || spell_school_immune(spell, holder, positive, lookup)
        || spell_mechanic_immune(spell, holder)
}

/// `IsImmuneToSpell`'s school arm: some `SPELL_AURA_SCHOOL_IMMUNITY` (39) aura covering the spell's
/// school that the spell cannot pierce and that does not exempt it. Only a spell `positive` toward
/// the holder can be exempted, by an immunity aura that is itself positive — and an aura-applying
/// spell flagged `SPELL_ATTR_AURA_IS_DEBUFF` counts as negative here. `lookup` resolves an aura's
/// spell template, for its polarity (a hidden holder) and the pierce test.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell` (:7356-7367)
fn spell_school_immune<'store>(
    spell: &spells::SpellTemplate,
    holder: &[auras::ActiveAura],
    positive: bool,
    lookup: &dyn Fn(u32) -> Option<&'store spells::SpellTemplate>,
) -> bool {
    /// `SPELL_AURA_SCHOOL_IMMUNITY`. upstream: SpellAuraDefines.h.
    const SCHOOL_IMMUNITY: u32 = 39;
    /// `SPELL_ATTR_AURA_IS_DEBUFF` (bit 26). upstream: SpellDefines.h.
    const AURA_IS_DEBUFF: u32 = 0x0400_0000;
    let school_mask = 1_u32 << spell.school;
    // `if (IsAuraApplyEffects(spellInfo, effectMask)) if (HasAttribute(AURA_IS_DEBUFF))
    // isPositive = false;`
    let spell_positive = positive
        && !(spells::is_aura_apply_effects(spell) && spell.attributes & AURA_IS_DEBUFF != 0);
    let all_effects = spell
        .effect
        .iter()
        .enumerate()
        .filter(|&(_, &effect)| effect != 0)
        .fold(0_u8, |mask, (index, _)| mask | (1 << index));
    holder.iter().any(|aura| {
        if !aura.modifiers.iter().any(|&(kind, misc, _)| {
            kind == SCHOOL_IMMUNITY && misc.unsigned_abs() & school_mask != 0
        }) {
            return false;
        }
        let aura_spell = lookup(aura.spell);
        if spell_positive {
            let aura_positive = aura_spell.map_or_else(
                || aura.is_positive(),
                |template| auras::holder_is_positive(aura, template),
            );
            if aura_positive {
                return false;
            }
        }
        let effect_index = aura_spell
            .and_then(|template| {
                template
                    .apply_aura
                    .iter()
                    .position(|&kind| kind == SCHOOL_IMMUNITY)
            })
            .unwrap_or(0);
        !can_pierce_immune_aura(spell, aura_spell, all_effects, effect_index)
    })
}

/// Whether `spell` punches through the immunity `aura_spell` grants (its effect `aura_effect`):
/// never through a `SPELL_ATTR_NO_IMMUNITIES` aura; always for a `SPELL_ATTR_NO_IMMUNITIES` spell;
/// a spell flagged `SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS` or
/// `SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES` through anything but a shield / invulnerability / banish
/// immunity; and a `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` spell through an aura whose mechanic its
/// own `SPELL_AURA_MECHANIC_IMMUNITY_MASK` effect (in `effect_mask`) names.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `CanPierceImmuneAura` (:1289-1326)
pub(crate) fn can_pierce_immune_aura(
    spell: &spells::SpellTemplate,
    aura_spell: Option<&spells::SpellTemplate>,
    effect_mask: u8,
    aura_effect: usize,
) -> bool {
    /// `SPELL_ATTR_NO_IMMUNITIES` (bit 29). upstream: SpellDefines.h.
    const NO_IMMUNITIES: u32 = 0x2000_0000;
    /// `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` (bit 15) / `_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS`
    /// (bit 16). upstream: SpellDefines.h.
    const IMMUNITY_PURGES_EFFECT: u32 = 0x0000_8000;
    const IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS: u32 = 0x0001_0000;
    /// `SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES` (bit 26). upstream: SpellDefines.h.
    const NO_SCHOOL_IMMUNITIES: u32 = 0x0400_0000;
    /// `MECHANIC_BANISH` / `MECHANIC_INVULNERABILITY` / `MECHANIC_IMMUNE_SHIELD`.
    /// upstream: SharedDefines.h.
    const MECHANIC_BANISH: u32 = 18;
    const MECHANIC_INVULNERABILITY: u32 = 25;
    const MECHANIC_IMMUNE_SHIELD: u32 = 29;
    /// `SPELL_AURA_MECHANIC_IMMUNITY_MASK`. upstream: SpellAuraDefines.h.
    const MECHANIC_IMMUNITY_MASK: u32 = 147;
    if aura_spell.is_some_and(|aura| aura.attributes & NO_IMMUNITIES != 0) {
        return false;
    }
    if spell.attributes & NO_IMMUNITIES != 0 {
        return true;
    }
    let Some(aura_spell) = aura_spell else {
        return false;
    };
    if (spell.attributes_ex & IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS != 0
        || spell.attributes_ex2 & NO_SCHOOL_IMMUNITIES != 0)
        && !matches!(
            aura_spell.mechanic,
            MECHANIC_IMMUNE_SHIELD | MECHANIC_INVULNERABILITY | MECHANIC_BANISH
        )
    {
        return true;
    }
    if spell.attributes_ex & IMMUNITY_PURGES_EFFECT != 0 {
        let aura_effect_mechanic = aura_spell
            .effect_mechanic
            .get(aura_effect)
            .copied()
            .unwrap_or(0);
        let slots = spell
            .effect
            .iter()
            .zip(&spell.apply_aura)
            .zip(&spell.misc_value)
            .enumerate();
        // The mask is 1-based, as every `SPELL_AURA_MECHANIC_IMMUNITY_MASK` reader takes it
        // (`convertEnumToFlag`): upstream's `1 << Mechanic` here is off by one, and mechanic 0
        // ("none") names no bit. UPSTREAM_BUGS.md (CanPierceImmuneAura reads the mechanic mask
        // 0-based).
        let mechanic_bit = |mechanic: u32| {
            mechanic
                .checked_sub(1)
                .and_then(|shift| 1_u32.checked_shl(shift))
                .unwrap_or(0)
        };
        for (index, ((&effect, &kind), &misc)) in slots {
            let misc = misc.cast_unsigned();
            if effect != 0
                && kind == MECHANIC_IMMUNITY_MASK
                && effect_mask & (1 << index) != 0
                && (misc & mechanic_bit(aura_spell.mechanic) != 0
                    || misc & mechanic_bit(aura_effect_mechanic) != 0)
            {
                return true;
            }
        }
    }
    false
}

/// The power a `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS` (`AttributesEx` bit 27, `0x08000000`) cast
/// re-credits its caster once the per-target outcomes are known: 80% of the paid `power_cost`, once,
/// when at least one target's outcome was MISS, DODGE, PARRY or DEFLECT. A RESIST, BLOCK, IMMUNE or
/// REFLECT outcome refunds nothing, and a spell without the attribute never refunds.
///
/// Upstream repeats the credit per target: `Spell::finish` walks `m_UniqueTargetInfo` and calls
/// `ModifyPower` once per matching entry, so a cast that two victims dodge would hand back 160% of
/// a cost that was paid once. That is an upstream bug, fixed here — see `UPSTREAM_BUGS.md` (A cast
/// avoided by several targets refunds its cost once per target). Every 1.12 carrier (206 rows,
/// Heroic Strike 78/284/285, Backstab 53, Shield Bash 72, Sinister Strike 1752) is single-target,
/// so the two agree on all live data.
///
/// `(cost * 4) / 5` is the integer form of upstream's `int32(float(m_powerCost) * 0.8f)`: 0.8f
/// rounds *up* from 0.8, so the truncating cast lands on `floor(cost * 4 / 5)` for every cost.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish`
pub(crate) fn discount_power_on_miss_refund(
    spell: &spells::SpellTemplate,
    power_cost: u32,
    outcomes: impl IntoIterator<Item = SpellMiss>,
) -> u32 {
    /// `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS` (`AttributesEx` bit 27).
    /// upstream: classic/src/game/Spells/SpellDefines.h.
    const DISCOUNT_POWER_ON_MISS: u32 = 0x0800_0000;
    if spell.attributes_ex & DISCOUNT_POWER_ON_MISS == 0 {
        return 0;
    }
    let refund = power_cost.saturating_mul(4) / 5;
    let avoided = outcomes.into_iter().any(|outcome| {
        matches!(
            outcome,
            SpellMiss::MISS | SpellMiss::DODGE | SpellMiss::PARRY | SpellMiss::DEFLECT
        )
    });
    if avoided { refund } else { 0 }
}

/// Whether finishing this cast drops its caster out of auto-attack —
/// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (`Attributes` bit 20, `0x00100000`). 262 of the 1.12
/// rows carry it, Polymorph (118), Gouge (1776) and every mount among them; casting one must stop
/// the swing at the target it just sheeped.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish`
pub(crate) fn cancels_auto_attack_on_finish(spell: &spells::SpellTemplate) -> bool {
    /// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (`Attributes` bit 20).
    /// upstream: classic/src/game/Spells/SpellDefines.h.
    const CANCELS_AUTO_ATTACK_COMBAT: u32 = 0x0010_0000;
    spell.attributes & CANCELS_AUTO_ATTACK_COMBAT != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offensive (school-damage) Fire nuke — the shape `spell_immunity_verdict` classifies.
    fn fire_nuke() -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 133; // Fireball
        spell.school = 2; // SPELL_SCHOOL_FIRE
        spell.effect = [2, 0, 0]; // SPELL_EFFECT_SCHOOL_DAMAGE — makes it offensive
        spell
    }

    /// A Fire nuke aimed at a target holding a Fire school-immunity aura must be classified
    /// `SPELL_MISS_IMMUNE` — the `SPELL_GO` **miss** list — never a hit: `SpellHitResult` answers
    /// `IsImmuneToSpell`'s school arm with `SPELL_MISS_IMMUNE`. (`SPELL_MISS_IMMUNE2` is
    /// `WriteSpellGoTargets`' rewrite of a target whose `effectHitMask` came out empty, which only
    /// the per-effect immunities of `AddUnitTarget` can cause, never a school immunity.) Divine
    /// Shield (642/1020), Divine Protection (498/5573), Blessing of Protection (1022/5599) and
    /// Banish (710) are among the 67 rows that grant `SPELL_AURA_SCHOOL_IMMUNITY` (39) in 1.12.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2943-2949)
    #[test]
    fn a_school_immune_target_is_classified_immune_not_a_hit() {
        /// `SPELL_AURA_SCHOOL_IMMUNITY`. upstream: classic/src/game/Spells/SpellAuraDefines.h.
        const SCHOOL_IMMUNITY: u32 = 39;
        /// `SPELL_SCHOOL_MASK_FIRE` / `_FROST`. upstream: classic/src/game/SharedDefines.h.
        const FIRE_MASK: i32 = 0x4;
        const FROST_MASK: i32 = 0x10;
        let spell = fire_nuke();

        // Immune to Fire: the verdict is IMMUNE, so the caller routes it into the miss list.
        let immune = [modifier_aura(642, SCHOOL_IMMUNITY, FIRE_MASK, 100)];
        assert_eq!(
            spell_immunity_verdict(&spell, &immune, false, false, spells::ALL_EFFECTS, &|_| {
                None
            }),
            Some(SpellMiss::IMMUNE),
            "a Fire-immune target must ride the SPELL_GO miss list as IMMUNE"
        );

        // Immune to a DIFFERENT school: no verdict, the caller rolls the avoidance dice.
        let frost_ward = [modifier_aura(6143, SCHOOL_IMMUNITY, FROST_MASK, 100)];
        assert_eq!(
            spell_immunity_verdict(
                &spell,
                &frost_ward,
                false,
                false,
                spells::ALL_EFFECTS,
                &|_| None
            ),
            None,
            "immunity to another school must not short-circuit the hit roll"
        );

        // No immunity at all: the caller rolls.
        assert_eq!(
            spell_immunity_verdict(&spell, &[], false, false, spells::ALL_EFFECTS, &|_| None),
            None
        );

        // A channeled spell's self-resist suppression is never school-immuned out — upstream
        // returns before the school arm (`Unit::SpellHitResult` :2927-2935).
        assert_eq!(
            spell_immunity_verdict(&spell, &immune, true, false, spells::ALL_EFFECTS, &|_| None),
            Some(SpellMiss::NONE),
            "a suppressed channeled self-hit lands without a roll"
        );
    }

    /// A POSITIVE spell still answers to the target's school immunity: `SpellHitResult`'s positive
    /// arm runs `IsImmuneToSpell`, whose school arm exempts the spell only when BOTH the immunity
    /// aura and the spell are positive. So a heal on a Banished player (8994, a negative
    /// all-school immunity) is IMMUNE, while one on a Divine Shielded paladin (a positive
    /// immunity) lands; a `SPELL_ATTR_NO_IMMUNITIES` heal pierces the banish, and a heal flagged
    /// `SPELL_ATTR_AURA_IS_DEBUFF` that applies an aura counts as negative.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2915-2919) over
    /// `Unit::IsImmuneToSpell` (:7357-7366) and classic/src/game/Spells/SpellMgr.h
    /// `CanPierceImmuneAura`
    #[test]
    fn a_positive_spell_is_immuned_only_by_a_negative_school_immunity() {
        /// `SPELL_AURA_SCHOOL_IMMUNITY`, `SPELL_SCHOOL_MASK_ALL`.
        const SCHOOL_IMMUNITY: u32 = 39;
        const ALL_SCHOOLS: i32 = 127;
        /// `SPELL_ATTR_NO_IMMUNITIES`, `SPELL_ATTR_AURA_IS_DEBUFF`.
        const NO_IMMUNITIES: u32 = 0x2000_0000;
        const AURA_IS_DEBUFF: u32 = 0x0400_0000;
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.id = 2050;
        heal.school = 1; // holy
        heal.effect = [10, 0, 0]; // SPELL_EFFECT_HEAL
        let mut banish = modifier_aura(8994, SCHOOL_IMMUNITY, ALL_SCHOOLS, 0);
        banish.slot = 32; // MAX_POSITIVE_AURAS: the first negative slot
        let shield = modifier_aura(642, SCHOOL_IMMUNITY, ALL_SCHOOLS, 0);
        let none = |_: u32| -> Option<&spells::SpellTemplate> { None };

        assert_eq!(
            spell_immunity_verdict(
                &heal,
                &[banish.clone()],
                false,
                true,
                spells::ALL_EFFECTS,
                &none
            ),
            Some(SpellMiss::IMMUNE),
            "a heal does not reach a banished target"
        );
        assert_eq!(
            spell_immunity_verdict(&heal, &[shield], false, true, spells::ALL_EFFECTS, &none),
            Some(SpellMiss::NONE),
            "a positive immunity lets the positive heal through"
        );
        let mut piercing = heal.clone();
        piercing.attributes = NO_IMMUNITIES;
        assert_eq!(
            spell_immunity_verdict(
                &piercing,
                &[banish.clone()],
                false,
                true,
                spells::ALL_EFFECTS,
                &none
            ),
            Some(SpellMiss::NONE),
            "SPELL_ATTR_NO_IMMUNITIES pierces"
        );
        let mut debuff = heal;
        debuff.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        debuff.attributes = AURA_IS_DEBUFF;
        let shield = modifier_aura(642, SCHOOL_IMMUNITY, ALL_SCHOOLS, 0);
        assert_eq!(
            spell_immunity_verdict(&debuff, &[shield], false, true, spells::ALL_EFFECTS, &none),
            Some(SpellMiss::IMMUNE),
            "an AURA_IS_DEBUFF aura spell is not positive to the immunity"
        );
    }

    /// The NEGATIVE arm's school immunity answers to `CanPierceImmuneAura` like the positive one: a
    /// `SPELL_ATTR_NO_IMMUNITIES` spell skips every immunity check, a spell flagged
    /// `SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES` (or `_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS`)
    /// pierces any school immunity but a shield / invulnerability / banish one, and nothing pierces
    /// an immunity aura that is itself `SPELL_ATTR_NO_IMMUNITIES`. A spell composed entirely of
    /// damage that pierces the school arm still meets the school immunity in `IsImmuneToDamage`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2943-2952) over
    /// `Unit::IsImmuneToSpell` (:7356-7367) and classic/src/game/Spells/SpellMgr.h
    /// `CanPierceImmuneAura`
    #[test]
    fn a_negative_spell_pierces_a_school_immunity_it_can_pierce() {
        /// `SPELL_AURA_SCHOOL_IMMUNITY`, `SPELL_SCHOOL_MASK_FIRE`.
        const SCHOOL_IMMUNITY: u32 = 39;
        const FIRE_MASK: i32 = 0x4;
        /// `SPELL_ATTR_NO_IMMUNITIES`, `SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES`.
        const NO_IMMUNITIES: u32 = 0x2000_0000;
        const NO_SCHOOL_IMMUNITIES: u32 = 0x0400_0000;
        /// `MECHANIC_INVULNERABILITY`.
        const MECHANIC_INVULNERABILITY: u32 = 25;
        let ward = modifier_aura(90_001, SCHOOL_IMMUNITY, FIRE_MASK, 0);
        let shield = modifier_aura(90_002, SCHOOL_IMMUNITY, FIRE_MASK, 0);
        let unpiercable = modifier_aura(90_003, SCHOOL_IMMUNITY, FIRE_MASK, 0);
        let mut ward_spell = spells::SpellTemplate::test_zeroed();
        ward_spell.id = 90_001;
        ward_spell.effect = [6, 0, 0];
        ward_spell.apply_aura = [SCHOOL_IMMUNITY, 0, 0];
        let mut shield_spell = ward_spell.clone();
        shield_spell.id = 90_002;
        shield_spell.mechanic = MECHANIC_INVULNERABILITY;
        let mut unpiercable_spell = ward_spell.clone();
        unpiercable_spell.id = 90_003;
        unpiercable_spell.attributes = NO_IMMUNITIES;
        let lookup = |id: u32| -> Option<&spells::SpellTemplate> {
            [&ward_spell, &shield_spell, &unpiercable_spell]
                .into_iter()
                .find(|spell| spell.id == id)
        };
        let verdict = |spell: &spells::SpellTemplate, aura: &auras::ActiveAura| {
            spell_immunity_verdict(
                spell,
                std::slice::from_ref(aura),
                false,
                false,
                spells::ALL_EFFECTS,
                &lookup,
            )
        };

        let mut no_immunities = fire_nuke();
        no_immunities.attributes = NO_IMMUNITIES;
        assert_eq!(
            verdict(&no_immunities, &ward),
            None,
            "NO_IMMUNITIES skips them all"
        );
        // A nuke that also slows: an all-damage spell would still answer to the school immunity
        // through `IsImmuneToDamage`, which no attribute pierces.
        let mut no_school = fire_nuke();
        no_school.effect = [2, 6, 0];
        no_school.apply_aura = [0, 33, 0]; // SPELL_AURA_MOD_DECREASE_SPEED
        no_school.attributes_ex2 = NO_SCHOOL_IMMUNITIES;
        assert_eq!(
            verdict(&no_school, &ward),
            None,
            "NO_SCHOOL_IMMUNITIES pierces a ward"
        );
        assert_eq!(
            verdict(&no_school, &shield),
            Some(SpellMiss::IMMUNE),
            "but not an invulnerability"
        );
        assert_eq!(
            verdict(&no_school, &unpiercable),
            Some(SpellMiss::IMMUNE),
            "and nothing pierces a NO_IMMUNITIES immunity"
        );
        let mut all_damage = fire_nuke();
        all_damage.attributes_ex2 = NO_SCHOOL_IMMUNITIES;
        assert_eq!(
            verdict(&all_damage, &ward),
            Some(SpellMiss::IMMUNE),
            "an all-damage nuke that pierces the school arm is still immune to the damage"
        );
        assert_eq!(verdict(&fire_nuke(), &ward), Some(SpellMiss::IMMUNE));
    }

    /// Both arms of `SpellHitResult` answer `SPELL_MISS_IMMUNE` for a spell whose effects reaching
    /// the target are ALL damage when the target is immune to that school's damage
    /// (`SPELL_AURA_DAMAGE_IMMUNITY` 40, or a school immunity) — a positive damage spell included,
    /// which the positive arm otherwise lands without a roll. A heal, or a nuke that also carries
    /// a non-damage effect, is not stopped by damage immunity; and a `SPELL_ATTR_NO_IMMUNITIES`
    /// negative spell skips the check.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult` (:2921-2923, :2950-2951)
    /// over classic/src/game/Spells/SpellMgr.h `IsSpellEffectsDamage` and `Unit::IsImmuneToDamage`
    #[test]
    fn an_all_damage_spell_is_immune_to_a_damage_immune_target_in_both_arms() {
        /// `SPELL_AURA_DAMAGE_IMMUNITY`, `SPELL_SCHOOL_MASK_FIRE`.
        const DAMAGE_IMMUNITY: u32 = 40;
        const FIRE_MASK: i32 = 0x4;
        /// `SPELL_ATTR_NO_IMMUNITIES`.
        const NO_IMMUNITIES: u32 = 0x2000_0000;
        let immune = [modifier_aura(28_995, DAMAGE_IMMUNITY, FIRE_MASK, 0)];
        let none = |_: u32| -> Option<&spells::SpellTemplate> { None };
        let nuke = fire_nuke();

        assert_eq!(
            spell_immunity_verdict(&nuke, &immune, false, true, spells::ALL_EFFECTS, &none),
            Some(SpellMiss::IMMUNE),
            "a positive all-damage spell is immune"
        );
        assert_eq!(
            spell_immunity_verdict(&nuke, &immune, false, false, spells::ALL_EFFECTS, &none),
            Some(SpellMiss::IMMUNE),
            "a negative all-damage spell is immune"
        );
        let mut heal = fire_nuke();
        heal.effect = [10, 0, 0]; // SPELL_EFFECT_HEAL
        assert_eq!(
            spell_immunity_verdict(&heal, &immune, false, true, spells::ALL_EFFECTS, &none),
            Some(SpellMiss::NONE),
            "damage immunity does not stop a heal"
        );
        let mut nuke_and_slow = fire_nuke();
        nuke_and_slow.effect = [2, 6, 0];
        nuke_and_slow.apply_aura = [0, 33, 0]; // SPELL_AURA_MOD_DECREASE_SPEED
        assert_eq!(
            spell_immunity_verdict(
                &nuke_and_slow,
                &immune,
                false,
                false,
                spells::ALL_EFFECTS,
                &none
            ),
            None,
            "a spell with a non-damage effect still rolls"
        );
        assert_eq!(
            spell_immunity_verdict(&nuke_and_slow, &immune, false, false, 0b001, &none),
            Some(SpellMiss::IMMUNE),
            "only the effects reaching the target count"
        );
        let mut no_immunities = fire_nuke();
        no_immunities.attributes = NO_IMMUNITIES;
        assert_eq!(
            spell_immunity_verdict(
                &no_immunities,
                &immune,
                false,
                false,
                spells::ALL_EFFECTS,
                &none
            ),
            None,
            "NO_IMMUNITIES skips the negative arm's checks"
        );
    }

    /// `CanPierceImmuneAura`'s `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` arm reads the spell's
    /// `SPELL_AURA_MECHANIC_IMMUNITY_MASK` misc value 1-based, as every other reader of that mask
    /// does: a mask naming `MECHANIC_ROOT` (7) as bit `1 << 6` pierces a root immunity, and the
    /// neighbouring bit `1 << 7` (`MECHANIC_SILENCE`'s, 8) does not. `UPSTREAM_BUGS.md`
    /// (`CanPierceImmuneAura` reads the mechanic mask 0-based).
    /// upstream: classic/src/game/Spells/SpellMgr.h `CanPierceImmuneAura` (:1312-1321)
    #[test]
    fn immunity_purges_effect_reads_the_mechanic_mask_one_based() {
        /// `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`.
        const IMMUNITY_PURGES_EFFECT: u32 = 0x0000_8000;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const APPLY_AURA: i32 = 6;
        /// `SPELL_AURA_MECHANIC_IMMUNITY_MASK`.
        const MECHANIC_IMMUNITY_MASK: u32 = 147;
        /// `MECHANIC_ROOT`.
        const MECHANIC_ROOT: u32 = 7;
        let mut root_immunity = spells::SpellTemplate::test_zeroed();
        root_immunity.mechanic = MECHANIC_ROOT;
        let purge = |mask: i32| {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.attributes_ex = IMMUNITY_PURGES_EFFECT;
            spell.effect = [APPLY_AURA, 0, 0];
            spell.apply_aura = [MECHANIC_IMMUNITY_MASK, 0, 0];
            spell.misc_value = [mask, 0, 0];
            spell
        };

        assert!(can_pierce_immune_aura(
            &purge(1 << (MECHANIC_ROOT - 1)),
            Some(&root_immunity),
            spells::ALL_EFFECTS,
            0
        ));
        assert!(!can_pierce_immune_aura(
            &purge(1 << MECHANIC_ROOT),
            Some(&root_immunity),
            spells::ALL_EFFECTS,
            0
        ));
        // Mechanic 0 ("none") names no bit, not bit 0.
        assert!(!can_pierce_immune_aura(
            &purge(1),
            Some(&spells::SpellTemplate::test_zeroed()),
            spells::ALL_EFFECTS,
            0
        ));
    }

    /// The other two pre-roll arms: dispel immunity (aura 41) and spell-wide mechanic immunity
    /// (aura 77) reject the spell even when it is beneficial, and only the offensive branch honours
    /// `SPELL_ATTR_NO_IMMUNITIES` (`0x20000000`).
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellHitResult`
    #[test]
    fn dispel_and_mechanic_immunity_reject_before_any_roll() {
        const DISPEL_IMMUNITY: u32 = 41;
        const MECHANIC_IMMUNITY: u32 = 77;
        const NO_IMMUNITIES: u32 = 0x2000_0000;

        // Stoneform (dispel-immune to poison, DISPEL_POISON = 4) vs a poison-dispel spell.
        let mut poison = fire_nuke();
        poison.dispel = 4;
        let stoneform = [modifier_aura(65116, DISPEL_IMMUNITY, 4, 0)];
        assert_eq!(
            spell_immunity_verdict(
                &poison,
                &stoneform,
                false,
                false,
                spells::ALL_EFFECTS,
                &|_| None
            ),
            Some(SpellMiss::IMMUNE)
        );

        // Blessing of Freedom (mechanic-immune to root, MECHANIC_ROOT = 7) vs a root spell.
        let mut root = fire_nuke();
        root.mechanic = 7;
        let freedom = [modifier_aura(1044, MECHANIC_IMMUNITY, 7, 0)];
        assert_eq!(
            spell_immunity_verdict(&root, &freedom, false, false, spells::ALL_EFFECTS, &|_| {
                None
            }),
            Some(SpellMiss::IMMUNE)
        );

        // SPELL_ATTR_NO_IMMUNITIES makes an OFFENSIVE spell ignore both.
        root.attributes = NO_IMMUNITIES;
        assert_eq!(
            spell_immunity_verdict(&root, &freedom, false, false, spells::ALL_EFFECTS, &|_| {
                None
            }),
            None
        );
    }

    /// `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS` (`AttributesEx` bit 27, `0x08000000`) refunds 80% of
    /// the paid cost per avoided target — but only for MISS/DODGE/PARRY/DEFLECT. Heroic Strike
    /// (78/284/285) is the ability that makes this visible: a dodged 15-rage swing must hand 12
    /// rage back. Verified against `vanilla.spell_template`: 206 rows carry the bit.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish`
    #[test]
    fn discount_power_on_miss_refunds_four_fifths_per_avoided_target() {
        const DISCOUNT_POWER_ON_MISS: u32 = 0x0800_0000;
        let mut heroic_strike = spells::SpellTemplate::test_zeroed();
        heroic_strike.id = 78;
        heroic_strike.attributes_ex = DISCOUNT_POWER_ON_MISS;

        // A dodge hands back int32(15 * 0.8f) = 12 rage.
        assert_eq!(
            discount_power_on_miss_refund(&heroic_strike, 15, [SpellMiss::DODGE]),
            12
        );
        // Miss / parry / deflect refund the same; resist, block, immune and reflect do not.
        for outcome in [SpellMiss::MISS, SpellMiss::PARRY, SpellMiss::DEFLECT] {
            assert_eq!(
                discount_power_on_miss_refund(&heroic_strike, 15, [outcome]),
                12,
                "{outcome:?} must refund"
            );
        }
        for outcome in [
            SpellMiss::RESIST,
            SpellMiss::BLOCK,
            SpellMiss::IMMUNE,
            SpellMiss::IMMUNE2,
            SpellMiss::REFLECT,
            SpellMiss::NONE,
        ] {
            assert_eq!(
                discount_power_on_miss_refund(&heroic_strike, 15, [outcome]),
                0,
                "{outcome:?} must NOT refund"
            );
        }
        // Two avoiding targets still refund the once-paid cost once — upstream credits once per
        // matching target entry, 160% of the cost (UPSTREAM_BUGS.md: A cast avoided by several
        // targets refunds its cost once per target).
        assert_eq!(
            discount_power_on_miss_refund(&heroic_strike, 15, [SpellMiss::DODGE, SpellMiss::PARRY]),
            12
        );
        assert_eq!(
            discount_power_on_miss_refund(&heroic_strike, 15, [SpellMiss::NONE, SpellMiss::DODGE]),
            12,
            "one avoiding target among hits still refunds"
        );
        // Truncation follows `int32(float(cost) * 0.8f)`: 13 → 10, 1 → 0.
        assert_eq!(
            discount_power_on_miss_refund(&heroic_strike, 13, [SpellMiss::MISS]),
            10
        );
        assert_eq!(
            discount_power_on_miss_refund(&heroic_strike, 1, [SpellMiss::MISS]),
            0
        );
        // A spell WITHOUT the attribute never refunds, however it was avoided.
        let plain = spells::SpellTemplate::test_zeroed();
        assert_eq!(
            discount_power_on_miss_refund(&plain, 15, [SpellMiss::DODGE]),
            0
        );
    }

    /// `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` is `Attributes` bit 20 (`0x00100000`) — pinned
    /// against `SpellDefines.h:50`, not against the constant's name. 262 rows carry it, Polymorph
    /// (118), Gouge (1776) and the mounts (458/459/468/470…) among them.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::finish`
    #[test]
    fn cancels_auto_attack_reads_attributes_bit_20() {
        let mut polymorph = spells::SpellTemplate::test_zeroed();
        polymorph.id = 118;
        polymorph.attributes = 0x0010_0000;
        assert!(cancels_auto_attack_on_finish(&polymorph));

        // The neighbouring bits must not be mistaken for it.
        for wrong in [0x0008_0000_u32, 0x0020_0000, 0x0000_0020] {
            let mut other = spells::SpellTemplate::test_zeroed();
            other.attributes = wrong;
            assert!(
                !cancels_auto_attack_on_finish(&other),
                "attribute {wrong:#x} is not CANCELS_AUTO_ATTACK_COMBAT"
            );
        }
        assert!(!cancels_auto_attack_on_finish(
            &spells::SpellTemplate::test_zeroed()
        ));
    }

    #[test]
    fn forced_effect_chance_skips_on_zero_or_a_roll_above_the_chance() {
        // A 0% chance always skips, regardless of the roll.
        assert!(effect_chance_skips(0, 1));
        assert!(effect_chance_skips(0, 100));
        // A 75% chance: rolls 1..=75 run the effect, 76..=100 skip it.
        assert!(!effect_chance_skips(75, 1));
        assert!(!effect_chance_skips(75, 75));
        assert!(effect_chance_skips(75, 76));
        // A 100% chance never skips.
        assert!(!effect_chance_skips(100, 100));
    }

    #[test]
    fn scale_aura_factor_is_one_plus_percent_and_exactly_inverts() {
        // Arrange / Act / Assert
        // A +50% Enlarge grows the model by 1.5×; a -50% Shrink halves it.
        assert!((scale_aura_factor(50) - 1.5).abs() < f32::EPSILON);
        assert!((scale_aura_factor(-50) - 0.5).abs() < f32::EPSILON);
        // No-op at 0%.
        assert!((scale_aura_factor(0) - 1.0).abs() < f32::EPSILON);
        // The recompute-on-remove restores the base: applying then dividing by the same factor
        // returns to 1.0 for any amount (the field is never collapsed to zero).
        let base = 1.0_f32;
        let factor = scale_aura_factor(-100);
        assert!(factor > 0.0, "a -100% shrink floors at -99%, not zero");
        assert!((base * factor / factor - base).abs() < f32::EPSILON);
    }

    #[test]
    fn target_aura_matches_present_at_stacks_and_misses_when_absent() {
        // Arrange: the victim holds spell 11196 at 2 stacks.
        let held = [(11196_u32, 2_u32), (605, 1)];

        // Act / Assert: present at/under the stack expectation, absent spell, and over-expectation.
        assert!(
            aura_present_at_stacks(&held, 11196, 2),
            "present at exactly the expected stacks"
        );
        assert!(
            aura_present_at_stacks(&held, 11196, 0),
            "a 0 expectation needs only presence"
        );
        assert!(
            !aura_present_at_stacks(&held, 11196, 3),
            "fewer stacks than expected misses"
        );
        assert!(
            !aura_present_at_stacks(&[], 11196, 1),
            "an empty aura set never matches"
        );
        // TARGET_MISSING_AURA / FRIENDLY_MISSING_BUFF fire on the negation: a friend lacking the
        // buff is exactly `!aura_present_at_stacks`.
        assert!(
            !aura_present_at_stacks(&held, 25771, 1),
            "a different spell is missing"
        );
    }

    #[test]
    fn dispel_mask_zero_selects_any_dispellable_type() {
        // 0 = "any school the bot can dispel": every real dispel type (1..=4) matches.
        for dispel in 1..=4 {
            assert!(
                dispel_type_selected(0, dispel),
                "type {dispel} under any-mask"
            );
        }
        // Non-dispellable types never match, even under the any-mask.
        assert!(!dispel_type_selected(0, 0));
        assert!(!dispel_type_selected(0, 5));
    }

    #[test]
    fn dispel_mask_selects_only_its_bit() {
        // Magic = 1 << 1, curse = 1 << 2 (the AI's DispelSchool encoding).
        let magic = 1u8 << 1;
        assert!(dispel_type_selected(magic, 1));
        assert!(!dispel_type_selected(magic, 2));
        let curse = 1u8 << 2;
        assert!(dispel_type_selected(curse, 2));
        assert!(!dispel_type_selected(curse, 1));
    }

    #[test]
    fn spell_hit_event_matches_any_spell_with_wildcard_id() {
        // Arrange: a row with spell id 0 (any) and an all-schools mask.
        let row_spell = 0;
        let any_school = 0xFFFF_FFFF;
        // Act / Assert: a fire (school 2) cast of any id matches.
        assert!(spell_hit_event_matches(row_spell, any_school, 12345, 2));
    }

    #[test]
    fn spell_hit_event_rejects_a_mismatched_spell_id() {
        // Arrange: a row keyed to spell 100, any school.
        // Act / Assert: a different cast does not match.
        assert!(!spell_hit_event_matches(100, 0xFFFF_FFFF, 200, 0));
        // The keyed cast does match.
        assert!(spell_hit_event_matches(100, 0xFFFF_FFFF, 100, 0));
    }

    #[test]
    fn spell_hit_event_requires_a_school_mask_overlap() {
        // Arrange: a row accepting only Frost (school 4 → bit 1 << 4).
        let frost_mask = 1u32 << 4;
        // Act / Assert: a Frost cast matches, a Fire (school 2) cast does not.
        assert!(spell_hit_event_matches(0, frost_mask, 999, 4));
        assert!(!spell_hit_event_matches(0, frost_mask, 999, 2));
    }

    /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_EFFECT_APPLY_AREA_AURA_PARTY`.
    /// upstream: classic/src/game/Spells/SpellDefines.h `SpellEffects`
    const EFFECT_APPLY_AURA: i32 = 6;
    const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
    /// `TARGET_UNIT_FRIEND` — a helpful implicit target, so every slot below reads positive.
    /// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget`
    const TARGET_UNIT_FRIEND: u32 = 21;
    /// `SPELL_AURA_MOD_STAT` / `SPELL_AURA_MOD_RESISTANCE`.
    /// upstream: classic/src/game/Spells/SpellAuraDefines.h `AuraType`
    const STAT: u32 = 29;
    const RESIST: u32 = 22;

    /// A holder whose effect slots carry `effects[i]` / `auras[i]` at `amounts[i]`, every live slot
    /// aimed at a friendly unit so all of them read positive.
    fn similar_holder(effects: [i32; 3], auras: [u32; 3]) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.effect = effects;
        spell.apply_aura = auras;
        spell.implicit_target_a =
            effects.map(|effect| if effect == 0 { 0 } else { TARGET_UNIT_FRIEND });
        spell
    }

    /// PIN — `IsSimilarExistingAuraStronger` compares EFFECT SLOTS, not bare aura kinds: two slots
    /// pair only when their `Effect`, their `EffectApplyAuraName` and their per-effect positivity
    /// all match, and a slot that has already paired is consumed on both sides.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger` /
    /// `IsSimilarAuraEffect`
    #[test]
    fn similar_existing_stronger_pairs_effect_slots_not_aura_kinds() {
        // Arrange: one plain `SPELL_EFFECT_APPLY_AURA` stat aura on each side.
        let plain = similar_holder([EFFECT_APPLY_AURA, 0, 0], [STAT, 0, 0]);
        let holder = |amounts: [i32; 3]| SimilarAuraHolder {
            spell: &plain,
            amounts,
        };

        // Act / Assert: the stronger existing buff blocks the weaker newcomer, the weaker one does
        // not, and both-negative compares by magnitude.
        assert!(similar_existing_stronger(
            &holder([10, 0, 0]),
            &holder([20, 0, 0])
        ));
        assert!(!similar_existing_stronger(
            &holder([20, 0, 0]),
            &holder([10, 0, 0])
        ));
        assert!(similar_existing_stronger(
            &holder([-10, 0, 0]),
            &holder([-30, 0, 0])
        ));
        assert!(!similar_existing_stronger(
            &holder([-30, 0, 0]),
            &holder([-10, 0, 0])
        ));

        // A different aura kind never pairs.
        let resist = similar_holder([EFFECT_APPLY_AURA, 0, 0], [RESIST, 0, 0]);
        assert!(!similar_existing_stronger(
            &holder([10, 0, 0]),
            &SimilarAuraHolder {
                spell: &resist,
                amounts: [99, 0, 0],
            }
        ));

        // The SAME aura kind under a different `Effect` never pairs either — `IsSimilarAuraEffect`
        // compares `Effect[e]`, so an area-aura slot is not comparable to a plain apply-aura slot.
        let area = similar_holder([EFFECT_APPLY_AREA_AURA_PARTY, 0, 0], [STAT, 0, 0]);
        assert!(!similar_existing_stronger(
            &holder([10, 0, 0]),
            &SimilarAuraHolder {
                spell: &area,
                amounts: [20, 0, 0],
            }
        ));

        // Slot consumption: the incoming carries the same kind twice (30 then 10). Slot 0 pairs
        // with the existing slot 0 and consumes BOTH masks, so the weaker slot-1 effect is never
        // compared and 20 does not beat 30.
        let two_slots = similar_holder([EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0], [STAT, STAT, 0]);
        assert!(!similar_existing_stronger(
            &SimilarAuraHolder {
                spell: &two_slots,
                amounts: [30, 10, 0],
            },
            &holder([20, 0, 0])
        ));
    }

    /// An effect worth nothing (a holder missing the aura on that slot reads `0`) neither refuses
    /// a reduction nor replaces one. Upstream takes magnitudes only when both amounts are strictly
    /// negative, so `0 > -30` let a do-nothing existing effect refuse a real debuff, and `-30 > 0`
    /// being false let a do-nothing newcomer replace one. Fixed here, see `UPSTREAM_BUGS.md` (A
    /// zero-strength aura outranks a real reduction).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger`
    #[test]
    fn a_zero_existing_effect_does_not_outrank_a_negative_incoming_one() {
        // Arrange
        let plain = similar_holder([EFFECT_APPLY_AURA, 0, 0], [STAT, 0, 0]);
        let holder = |amounts: [i32; 3]| SimilarAuraHolder {
            spell: &plain,
            amounts,
        };

        // Act / Assert
        assert!(
            !similar_existing_stronger(&holder([-30, 0, 0]), &holder([0, 0, 0])),
            "a zero existing effect must not refuse a -30 reduction"
        );
        assert!(
            similar_existing_stronger(&holder([0, 0, 0]), &holder([-30, 0, 0])),
            "a -30 reduction must refuse a zero newcomer"
        );
    }

    /// PIN — the amount comparison is signed unless BOTH sides are negative: upstream takes the
    /// absolute value only in the both-negative arm, so a positive existing effect outranks a
    /// negative incoming one of the same kind.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger`
    /// (`if (value < 0 && value2 < 0) { value = abs(value); value2 = abs(value2); }`)
    #[test]
    fn a_positive_existing_effect_outranks_a_negative_incoming_one() {
        // Arrange
        let plain = similar_holder([EFFECT_APPLY_AURA, 0, 0], [STAT, 0, 0]);
        let holder = |amounts: [i32; 3]| SimilarAuraHolder {
            spell: &plain,
            amounts,
        };

        // Act / Assert: existing +20 against incoming -30 is `20 > -30`.
        assert!(similar_existing_stronger(
            &holder([-30, 0, 0]),
            &holder([20, 0, 0])
        ));
        // …and the mirror image is not: `-30 > 20` is false.
        assert!(!similar_existing_stronger(
            &holder([20, 0, 0]),
            &holder([-30, 0, 0])
        ));
    }

    #[test]
    fn pick_dispels_removes_no_more_stacks_than_exist() {
        // Arrange / Act / Assert: count below the total removes exactly count; count above the
        // total caps at the total; an empty pool removes nothing. upstream: ProcessDispelList loop
        // `count < damage && !dispelList.empty()`.
        let one = pick_dispels_resisted(vec![(10, 1, 0), (20, 1, 0)], 1, &mut rand::rng()).0;
        assert_eq!(one.iter().map(|(_, n)| n).sum::<u32>(), 1);

        let capped = pick_dispels_resisted(vec![(10, 2, 0), (20, 1, 0)], 9, &mut rand::rng()).0;
        assert_eq!(
            capped.iter().map(|(_, n)| n).sum::<u32>(),
            3,
            "cannot dispel more stacks than the pool holds"
        );

        assert!(
            pick_dispels_resisted(Vec::<(u32, u32, i64)>::new(), 5, &mut rand::rng())
                .0
                .is_empty()
        );
    }

    #[test]
    fn frost_school_freezes_a_non_frost_school_does_not() {
        // A frost stun/root (school 4) sets AURA_STATE_FROZEN; a physical/other-school one does not.
        // upstream: HandleAuraModStun/Root `GetSpellSchoolMask & SPELL_SCHOOL_MASK_FROST`.
        assert!(is_frost_school(4), "school 4 is frost");
        assert!(!is_frost_school(0), "school 0 is physical");
        assert!(!is_frost_school(2), "school 2 is fire");
    }

    #[test]
    fn magic_spell_crit_multiplies_damage_by_one_and_a_half() {
        // Arrange: a 100-damage Fireball-style magic spell, no crit-damage-bonus auras.
        let amount = 100;

        // Act: apply the crit amount for a magic (DAMAGE_CLASS_MAGIC) spell.
        let crit = spell_crit_amount(spells::DAMAGE_CLASS_MAGIC, 0, amount, false);

        // Assert: ×1.5 — the upper crit tail the base hit never reaches.
        assert_eq!(crit, 150);
    }

    #[test]
    fn melee_ability_crit_doubles_damage() {
        // Arrange: a 100-damage melee ability (DAMAGE_CLASS_MELEE).
        let amount = 100;

        // Act
        let crit = spell_crit_amount(spells::DAMAGE_CLASS_MELEE, 0, amount, false);

        // Assert: ×2, matching the melee default attack multiplier.
        assert_eq!(crit, 200);
    }

    #[test]
    fn crit_damage_bonus_aura_raises_the_multiplier_for_damage_only() {
        // Arrange: a 100-damage magic spell with +20% MOD_CRIT_DAMAGE_BONUS for its school.
        let amount = 100;

        // Act: damage scales the bonus into the multiplier (1.5 × 1.2 = 1.8); a heal ignores it.
        let crit_damage = spell_crit_amount(spells::DAMAGE_CLASS_MAGIC, 20, amount, false);
        let crit_heal = spell_crit_amount(spells::DAMAGE_CLASS_MAGIC, 20, amount, true);

        // Assert
        assert_eq!(
            crit_damage, 180,
            "damage folds in the crit-damage-bonus percent"
        );
        assert_eq!(crit_heal, 150, "heals ignore the crit-damage-bonus percent");
    }

    #[test]
    fn crit_amount_never_drops_below_the_normal_hit() {
        // Arrange: a pathological −100% crit-damage bonus would zero the multiplier.
        let amount = 100;

        // Act
        let crit = spell_crit_amount(spells::DAMAGE_CLASS_MAGIC, -1000, amount, false);

        // Assert: floored at the normal hit, never less. upstream: std::max(amount, …).
        assert_eq!(crit, amount);
    }

    #[test]
    fn spell_power_delta_folds_benefit_coeff_penalty() {
        // 100 spell power × 0.5 coefficient × 0.8 level penalty = 40 (truncated).
        assert_eq!(spell_power_delta(100, 0.5, 0.8), 40);
        assert_eq!(spell_power_delta(0, 1.0, 1.0), 0, "no benefit, no bonus");
        assert_eq!(
            spell_power_delta(50, 0.0, 1.0),
            0,
            "zero coefficient, no bonus"
        );
    }

    #[test]
    fn player_bytes2_word_combines_stealth_and_detect_amore_in_byte_one() {
        // Both bits live in byte 1 (bits 8..15): stealth = 0x20, detect amore = 0x01.
        assert_eq!(player_bytes2_word(false, false), 0x0000);
        assert_eq!(player_bytes2_word(true, false), 0x2000);
        assert_eq!(player_bytes2_word(false, true), 0x0100);
        // A stealthed player wearing perfume during the holiday carries both bits at once.
        assert_eq!(player_bytes2_word(true, true), 0x2100);
    }

    #[test]
    fn immunity_cast_purges_matching_crowd_control() {
        use crate::spells::SpellTemplate;
        const MECHANIC_IMMUNITY: u32 = 77;
        const AURA_MOD_FEAR: u32 = 7;
        const APPLY_AURA: i32 = 6;
        const MECHANIC_FEAR: u32 = 5;

        // A PvP-trinket-like cast: IMMUNITY_PURGES_EFFECT + a MECHANIC_IMMUNITY aura for fear's mechanic.
        let mut trinket = SpellTemplate::test_zeroed();
        trinket.attributes_ex = 0x0000_8000; // IMMUNITY_PURGES_EFFECT
        trinket.effect[0] = APPLY_AURA;
        trinket.apply_aura[0] = MECHANIC_IMMUNITY;
        trinket.misc_value[0] = 5; // = MECHANIC_FEAR, the mechanic this immunity covers
        let mut fear = SpellTemplate::test_zeroed();
        fear.mechanic = MECHANIC_FEAR;
        assert!(
            spell_cancels_aura_effect(&trinket, &fear, AURA_MOD_FEAR),
            "a mechanic-immunity cast purges the matching fear"
        );

        // Without IMMUNITY_PURGES_EFFECT it does not punch through.
        let mut plain = trinket.clone();
        plain.attributes_ex = 0;
        assert!(
            !spell_cancels_aura_effect(&plain, &fear, AURA_MOD_FEAR),
            "no purge without IMMUNITY_PURGES_EFFECT"
        );

        // A fear flagged NO_IMMUNITIES resists the purge.
        let mut unbreakable = fear.clone();
        unbreakable.attributes = 0x2000_0000; // NO_IMMUNITIES
        assert!(
            !spell_cancels_aura_effect(&trinket, &unbreakable, AURA_MOD_FEAR),
            "NO_IMMUNITIES blocks the purge"
        );

        // A mechanic that doesn't match isn't purged.
        let mut other = SpellTemplate::test_zeroed();
        other.mechanic = MECHANIC_FEAR + 1;
        assert!(
            !spell_cancels_aura_effect(&trinket, &other, AURA_MOD_FEAR),
            "a non-matching mechanic is not purged"
        );
    }

    /// An aura holding `SPELL_AURA_MECHANIC_IMMUNITY` for each of `mechanics`.
    #[cfg(test)]
    fn immunity_aura(spell: u32, mechanics: &[i32]) -> auras::ActiveAura {
        const MECHANIC_IMMUNITY: u32 = 77;
        auras::ActiveAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell,
            caster: shared::ObjectGuid::from_high_counter(shared::HighGuid::Player, 1),
            cast_item: None,
            caster_level: 60,
            slot: 0,
            expires_at: None,
            periodic: Vec::new(),
            tick_clocks: Vec::new(),
            applied_at: std::time::Instant::now(),
            next_heartbeat_at: std::time::Instant::now(),
            modifiers: mechanics
                .iter()
                .map(|&mechanic| (MECHANIC_IMMUNITY, mechanic, 0))
                .collect(),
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

    /// The holder-side half of aura 77: Blessing of Freedom (1044, mechanics 7 root and 11 snare)
    /// makes an incoming Entangling Roots miss as immune, and Weakened Soul (6788, mechanic 19
    /// shield) refuses a second Power Word: Shield — the whole reason the debuff exists.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell`
    #[test]
    fn an_aura_granted_mechanic_immunity_rejects_the_whole_spell() {
        use crate::spells::SpellTemplate;
        const MECHANIC_ROOT: i32 = 7;
        const MECHANIC_SNARE: i32 = 11;
        const MECHANIC_SHIELD: u32 = 19;

        // Blessing of Freedom's two mechanics, and nothing else.
        let freedom = [immunity_aura(1044, &[MECHANIC_ROOT, MECHANIC_SNARE])];
        assert!(aura_mechanic_immune(&freedom, 7), "root");
        assert!(aura_mechanic_immune(&freedom, 11), "snare");
        assert!(!aura_mechanic_immune(&freedom, 12), "stun is not covered");
        // Mechanic 0 means "no mechanic" and must never match, even against a 0 misc value.
        assert!(!aura_mechanic_immune(&freedom, 0), "mechanic 0 is not one");
        assert!(!aura_mechanic_immune(&[immunity_aura(1044, &[0])], 0));

        // Entangling Roots (339) is spell-wide MECHANIC_ROOT: wholly immuned.
        let mut roots = SpellTemplate::test_zeroed();
        roots.mechanic = 7;
        assert!(
            spell_mechanic_immune(&roots, &freedom),
            "Blessing of Freedom must stop a root from landing"
        );
        assert!(
            !spell_mechanic_immune(&roots, &[]),
            "with no immunity aura the root lands"
        );

        // Power Word: Shield (17) is MECHANIC_SHIELD, which Weakened Soul makes the target immune to.
        let weakened_soul = [immunity_aura(6788, &[19])];
        let mut shield = SpellTemplate::test_zeroed();
        shield.mechanic = MECHANIC_SHIELD;
        assert!(
            spell_mechanic_immune(&shield, &weakened_soul),
            "Weakened Soul must refuse a re-shield"
        );
    }

    /// Per-effect mechanic immunity strips only the immune slots: 1.12 carries the mechanic per
    /// effect far more often than spell-wide, so a damage spell with a snare rider still deals its
    /// damage to a Blessing of Freedom holder — it just applies no snare.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpellEffect`
    #[test]
    fn per_effect_mechanic_immunity_strips_only_the_immune_slot() {
        use crate::spells::SpellTemplate;
        const SCHOOL_DAMAGE: i32 = 2;
        const APPLY_AURA: i32 = 6;

        let freedom = [immunity_aura(1044, &[7, 11])];
        // Slot 0 damage (no mechanic), slot 1 a snare aura carrying MECHANIC_SNARE.
        let mut cone_of_cold = SpellTemplate::test_zeroed();
        cone_of_cold.effect[0] = SCHOOL_DAMAGE;
        cone_of_cold.effect[1] = APPLY_AURA;
        cone_of_cold.effect_mechanic[1] = 11;
        assert_eq!(
            effect_immune_mask(&cone_of_cold, 0b011, &freedom),
            0b001,
            "the snare slot is stripped, the damage slot survives"
        );
        assert_eq!(
            effect_immune_mask(&cone_of_cold, 0b011, &[]),
            0b011,
            "with no immunity aura both slots land"
        );
    }

    /// Aura 115 `SPELL_AURA_MOD_HEALING` is the target-side flat healing benefit. Amplify Magic
    /// rank 5 (10170) carries `+150` on misc `126` — every magic school but physical — and Dampen
    /// Magic rank 6 (10174) `-180` on the same mask, so a Holy heal on the holder shifts by the
    /// amount and a physical-school effect does not.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellBaseHealingBonusTaken`
    #[test]
    fn amplify_and_dampen_magic_change_the_healing_the_target_takes() {
        const MOD_HEALING: u32 = 115;
        /// The misc mask Amplify/Dampen Magic carry: every school except physical.
        const MAGIC_SCHOOLS: i32 = 126;
        /// `SPELL_SCHOOL_MASK_HOLY` (school 1) and `SPELL_SCHOOL_MASK_NORMAL` (school 0).
        const HOLY_BIT: u32 = 1 << 1;
        const PHYSICAL_BIT: u32 = 1;

        let amplify = [modifier_aura(10170, MOD_HEALING, MAGIC_SCHOOLS, 150)];
        assert_eq!(healing_taken_benefit(&amplify, HOLY_BIT), 150);
        assert_eq!(
            healing_taken_benefit(&amplify, PHYSICAL_BIT),
            0,
            "misc 126 excludes the physical school"
        );

        // Dampen Magic is the same aura with a negative amount.
        let dampen = [modifier_aura(10174, MOD_HEALING, MAGIC_SCHOOLS, -180)];
        assert_eq!(healing_taken_benefit(&dampen, HOLY_BIT), -180);
        assert_eq!(healing_taken_benefit(&[], HOLY_BIT), 0);
    }

    /// A ranged swing reads aura 113/114, a melee swing 125/126 — the arms must not cross. Elune's
    /// Grace rank 5 (19293, `-95`) blunts an incoming *shot*, and does nothing to a melee hit.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusTaken`
    #[test]
    fn the_ranged_and_melee_damage_taken_arms_do_not_cross() {
        const MOD_RANGED_DAMAGE_TAKEN: u32 = 113;
        const MOD_MELEE_DAMAGE_TAKEN: u32 = 125;
        const MOD_MELEE_DAMAGE_TAKEN_PCT: u32 = 126;

        // Elune's Grace rank 5 is ranged-only.
        let grace = [modifier_aura(19293, MOD_RANGED_DAMAGE_TAKEN, 0, -95)];
        assert_eq!(weapon_damage_taken_flat(&grace, true), -95, "a shot");
        assert_eq!(
            weapon_damage_taken_flat(&grace, false),
            0,
            "not a melee hit"
        );

        // …and a melee-taken aura is invisible to a shot.
        let melee = [modifier_aura(1, MOD_MELEE_DAMAGE_TAKEN, 0, -40)];
        assert_eq!(weapon_damage_taken_flat(&melee, false), -40);
        assert_eq!(weapon_damage_taken_flat(&melee, true), 0);

        // The percent arms split the same way; the empty side is the identity.
        let melee_pct = [modifier_aura(1, MOD_MELEE_DAMAGE_TAKEN_PCT, 0, -50)];
        assert!((weapon_damage_taken_pct(&melee_pct, false) - 0.5).abs() < 1e-9);
        assert!((weapon_damage_taken_pct(&melee_pct, true) - 1.0).abs() < f64::EPSILON);
    }

    /// Aura 122 `SPELL_AURA_MOD_OFFHAND_DAMAGE_PCT` multiplies the `0.5` an off-hand swing starts
    /// from: Dual Wield Specialization rank 5 (13852, `+50`) takes it to `0.75`.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModOffhandDamagePercent`
    #[test]
    fn dual_wield_specialization_raises_the_offhand_slot_above_half() {
        const MOD_OFFHAND_DAMAGE_PCT: u32 = 122;

        // Bare: the half-damage default.
        assert!((offhand_damage_mult(&[]) - 0.5).abs() < f64::EPSILON);

        // Rogue Dual Wield Specialization rank 5.
        let rogue = [modifier_aura(13852, MOD_OFFHAND_DAMAGE_PCT, 0, 50)];
        assert!((offhand_damage_mult(&rogue) - 0.75).abs() < 1e-9);

        // Two carriers stack multiplicatively, like every other percent slot.
        let both = [
            modifier_aura(13852, MOD_OFFHAND_DAMAGE_PCT, 0, 50),
            modifier_aura(23588, MOD_OFFHAND_DAMAGE_PCT, 0, 25),
        ];
        assert!((offhand_damage_mult(&both) - 0.5 * 1.5 * 1.25).abs() < 1e-9);
    }

    /// The shield-block-value base-mod group: aura 158 joins the flat slot, aura 150 multiplies
    /// the total. A warrior with a 60-block shield, 100 strength ("Block Value 30" 23562 on it) and
    /// Shield Specialization rank 5 (`+25%`) blocks for `(60 + 30 + 5 - 1) × 1.25`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetShieldBlockValue`
    #[test]
    fn shield_block_value_folds_the_flat_and_percent_slots() {
        const MOD_SHIELD_BLOCKVALUE: u32 = 158;
        const MOD_SHIELD_BLOCKVALUE_PCT: u32 = 150;

        // With no auras the caller's flat term passes straight through.
        assert_eq!(shield_block_value(64, &[]), 64);

        let geared = [
            modifier_aura(23562, MOD_SHIELD_BLOCKVALUE, 0, 30),
            modifier_aura(16301, MOD_SHIELD_BLOCKVALUE_PCT, 0, 25),
        ];
        assert_eq!(shield_block_value(64, &geared), 117, "(64 + 30) × 1.25");
        // The flat slot alone, and the percent slot alone.
        assert_eq!(
            shield_block_value(64, &[modifier_aura(23562, MOD_SHIELD_BLOCKVALUE, 0, 30)]),
            94
        );
        assert_eq!(
            shield_block_value(
                64,
                &[modifier_aura(16301, MOD_SHIELD_BLOCKVALUE_PCT, 0, 25)]
            ),
            80
        );
        // A negative total floors at 0 rather than wrapping.
        assert_eq!(
            shield_block_value(4, &[modifier_aura(1, MOD_SHIELD_BLOCKVALUE, 0, -30)]),
            0
        );
    }

    /// The max-health and max-power aura slots: aura 34 is a flat `TOTAL_VALUE` add (Dire Bear
    /// Form's `+600` health), aura 35 the same for a power pool keyed on the `Powers` index in its
    /// misc value, and aura 132 a multiplicative `TOTAL_PCT` on that pool (Arcane Mind, Ancestral
    /// Knowledge, Mental Strength — all mana).
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`,
    /// `Aura::HandleAuraModIncreaseEnergy`, `Aura::HandleAuraModIncreaseEnergyPercent`
    #[test]
    fn max_health_and_power_auras_fill_their_stat_slots() {
        const MOD_INCREASE_HEALTH: u32 = 34;
        const MOD_INCREASE_ENERGY: u32 = 35;
        const MOD_INCREASE_ENERGY_PERCENT: u32 = 132;
        /// `POWER_MANA`. upstream: SharedDefines.h `Powers`.
        const MANA: i32 = 0;
        /// `POWER_ENERGY`.
        const ENERGY: i32 = 3;

        // Dire Bear Form (9635) carries +600 max health on its aura-34 slot.
        let dire_bear = [modifier_aura(9635, MOD_INCREASE_HEALTH, 0, 600)];
        assert_eq!(max_health_flat(&dire_bear), 600);
        assert_eq!(max_health_flat(&[]), 0);

        // Vigor (14983) is +10 ENERGY and must not land in the mana pool.
        let vigor = [modifier_aura(14983, MOD_INCREASE_ENERGY, ENERGY, 10)];
        assert_eq!(max_power_flat(&vigor, ENERGY), 10);
        assert_eq!(max_power_flat(&vigor, MANA), 0);

        // Arcane Mind rank 5 (+10%) with Mental Strength rank 5 (+10%) stacks multiplicatively.
        let mana_talents = [
            modifier_aura(12503, MOD_INCREASE_ENERGY_PERCENT, MANA, 10),
            modifier_aura(18555, MOD_INCREASE_ENERGY_PERCENT, MANA, 10),
        ];
        assert!((max_power_pct(&mana_talents, MANA) - 1.21).abs() < 1e-9);
        // Not the energy pool, and the empty set is the identity.
        assert!((max_power_pct(&mana_talents, ENERGY) - 1.0).abs() < f64::EPSILON);
        assert!((max_power_pct(&[], MANA) - 1.0).abs() < f64::EPSILON);
    }

    /// Hunter's Mark is aura **127**, not 163: the marked target hands every ranged attacker the
    /// flat bonus. Aura 163 (`MOD_CRIT_DAMAGE_BONUS`) has zero 1.12 carriers, so a lookup keyed to
    /// it can only ever return 0.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone`
    /// (`victim->GetTotalAuraModifier(SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS)`)
    #[test]
    fn hunters_mark_hands_the_ranged_attacker_its_attack_power() {
        const RANGED_ATTACK_POWER_ATTACKER_BONUS: u32 = 127;
        const MOD_CRIT_DAMAGE_BONUS: u32 = 163;

        // Hunter's Mark rank 4 (14325) on the victim.
        let marked = [modifier_aura(
            14325,
            RANGED_ATTACK_POWER_ATTACKER_BONUS,
            0,
            110,
        )];
        assert_eq!(ranged_ap_attacker_bonus(&marked), 110);
        // Expose Weakness (23577) stacks on top of it.
        let both = [
            modifier_aura(14325, RANGED_ATTACK_POWER_ATTACKER_BONUS, 0, 110),
            modifier_aura(23577, RANGED_ATTACK_POWER_ATTACKER_BONUS, 0, 450),
        ];
        assert_eq!(ranged_ap_attacker_bonus(&both), 560);
        // An unmarked victim, and an unrelated aura id, both contribute nothing.
        assert_eq!(ranged_ap_attacker_bonus(&[]), 0);
        let wrong = [modifier_aura(14325, MOD_CRIT_DAMAGE_BONUS, 0, 110)];
        assert_eq!(ranged_ap_attacker_bonus(&wrong), 0);
    }

    /// Aura 131 `SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS` rides a ranged shot only against the
    /// creature types in its misc mask. "Undead Slayer 81" (17319, misc 32 = `CREATURE_TYPE_UNDEAD`)
    /// is worth +81 ranged AP against an undead and nothing at all against a beast; Champion of the
    /// Dawn (29112, misc 36) covers undead *and* demon in one mask.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeDamageBonusDone`
    /// (`GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_RANGED_ATTACK_POWER_VERSUS, creatureTypeMask)`)
    #[test]
    fn ranged_attack_power_versus_only_counts_the_matching_creature_type() {
        const MOD_RANGED_ATTACK_POWER_VERSUS: u32 = 131;
        // Creature-type bits, upstream `CREATURE_TYPE_MASK_*`: beast 1, dragonkin 2, demon 4,
        // elemental 8, giant 16, undead 32.
        const BEAST: u32 = 1;
        const DEMON: u32 = 4;
        const UNDEAD: u32 = 32;

        let quiver = [
            modifier_aura(17319, MOD_RANGED_ATTACK_POWER_VERSUS, 32, 81),
            modifier_aura(13492, MOD_RANGED_ATTACK_POWER_VERSUS, 1, 63),
        ];
        assert_eq!(ranged_ap_versus(&quiver, UNDEAD), 81, "Undead Slayer 81");
        assert_eq!(ranged_ap_versus(&quiver, BEAST), 63, "Beast Slaying 63");
        assert_eq!(
            ranged_ap_versus(&quiver, DEMON),
            0,
            "neither covers a demon"
        );
        assert_eq!(ranged_ap_versus(&[], UNDEAD), 0);

        // Champion of the Dawn (29112) carries a two-type mask (undead 32 | demon 4 = 36).
        let dawn = [modifier_aura(
            29112,
            MOD_RANGED_ATTACK_POWER_VERSUS,
            36,
            150,
        )];
        assert_eq!(ranged_ap_versus(&dawn, UNDEAD), 150);
        assert_eq!(ranged_ap_versus(&dawn, DEMON), 150);
        assert_eq!(ranged_ap_versus(&dawn, BEAST), 0);
    }

    /// Aura 51 `SPELL_AURA_MOD_BLOCK_PERCENT` adds to the pre-skill block chance. Shield Block
    /// (2565) is the headline `+75`; Shield Specialization rank 5 (12727) `+5` stacks on top, and
    /// Decimate (13459) subtracts `70`. A unit that cannot block at all (base `0`) is left alone by
    /// the caller, which never reaches this fold.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetBlockChance` /
    /// `Player::UpdateBlockPercentage`
    #[test]
    fn block_percent_auras_add_to_the_base_block_chance() {
        const MOD_BLOCK_PERCENT: u32 = 51;

        // No aura: the bare 5% base.
        assert!((block_chance_of(5.0, &[]) - 5.0).abs() < f32::EPSILON);

        // Shield Block on a warrior who also has Shield Specialization rank 5.
        let warrior = [
            modifier_aura(2565, MOD_BLOCK_PERCENT, 0, 75),
            modifier_aura(12727, MOD_BLOCK_PERCENT, 0, 5),
        ];
        assert!(
            (block_chance_of(5.0, &warrior) - 85.0).abs() < f32::EPSILON,
            "5 base + 75 Shield Block + 5 Shield Specialization"
        );

        // Decimate (13459) is the negative carrier; the clamp lives in the avoidance roll.
        let decimated = [modifier_aura(13459, MOD_BLOCK_PERCENT, 0, -70)];
        assert!((block_chance_of(5.0, &decimated) + 65.0).abs() < f32::EPSILON);
    }

    /// The holder-side half of aura 41: a registered `DispelType` refuses every spell carrying it.
    /// Stoneform (20594 poison / 20612 disease) makes a dwarf immune to Crippling Poison for the
    /// duration; Flare (1543, misc 5 `DISPEL_STEALTH`) refuses Stealth and Prowl, which both carry
    /// `Dispel = 5`; and the immunity is per-type, so a poison-immune target still takes a curse.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell`
    /// (`itr.type == spellInfo->Dispel`)
    #[test]
    fn an_aura_granted_dispel_immunity_refuses_every_spell_of_that_dispel_type() {
        use crate::spells::SpellTemplate;
        const DISPEL_IMMUNITY: u32 = 41;
        const DISPEL_MAGIC: u32 = 1;
        const DISPEL_CURSE: u32 = 2;
        const DISPEL_DISEASE: u32 = 3;
        const DISPEL_POISON: u32 = 4;
        const DISPEL_STEALTH: u32 = 5;

        // A dwarf under both Stoneform passives: poison and disease immunity.
        let stoneform = [
            modifier_aura(20594, DISPEL_IMMUNITY, 4, 0),
            modifier_aura(20612, DISPEL_IMMUNITY, 3, 0),
        ];
        let mut crippling_poison = SpellTemplate::test_zeroed();
        crippling_poison.dispel = DISPEL_POISON;
        assert!(
            spell_dispel_immune(&crippling_poison, &stoneform),
            "Stoneform must refuse a poison"
        );
        let mut plague = SpellTemplate::test_zeroed();
        plague.dispel = DISPEL_DISEASE;
        assert!(spell_dispel_immune(&plague, &stoneform), "…and a disease");
        // Immunity is per dispel type: a curse and a magic debuff still land.
        let mut curse = SpellTemplate::test_zeroed();
        curse.dispel = DISPEL_CURSE;
        assert!(!spell_dispel_immune(&curse, &stoneform));
        let mut polymorph = SpellTemplate::test_zeroed();
        polymorph.dispel = DISPEL_MAGIC;
        assert!(!spell_dispel_immune(&polymorph, &stoneform));
        // With no immunity aura at all every one of them lands.
        assert!(!spell_dispel_immune(&crippling_poison, &[]));

        // Flare registers DISPEL_STEALTH, and Stealth/Prowl/Shadowmeld all carry `Dispel = 5`.
        let flare = [modifier_aura(1543, DISPEL_IMMUNITY, 5, 0)];
        let mut stealth = SpellTemplate::test_zeroed();
        stealth.dispel = DISPEL_STEALTH;
        assert!(
            spell_dispel_immune(&stealth, &flare),
            "nobody re-stealths inside a Flare"
        );
        assert!(!spell_dispel_immune(&polymorph, &flare));
    }

    /// An aura carrying a single `(kind, misc, amount)` modifier.
    #[cfg(test)]
    fn modifier_aura(spell: u32, kind: u32, misc: i32, amount: i32) -> auras::ActiveAura {
        let mut aura = immunity_aura(spell, &[]);
        aura.modifiers = vec![(kind, misc, amount)];
        aura
    }

    /// Aura 142 `SPELL_AURA_MOD_BASE_RESISTANCE_PCT` scales the `BASE_VALUE` slot and nothing
    /// else. Bear Form (1178, misc `1` = `SPELL_SCHOOL_MASK_NORMAL`, `+180`) nearly triples a
    /// druid's *item* armor while leaving the agility-derived armor and the flat
    /// `SPELL_AURA_MOD_RESISTANCE` pool untouched; Dire Bear Form (9635) and Moonkin Form (24905)
    /// carry `+360`; Fire Weakness (25177) carries `-100` against fire alone.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModBaseResistancePercent`
    /// as read by `Unit::GetTotalResistanceValue`.
    #[test]
    fn base_resistance_percent_scales_only_the_base_slot() {
        const MOD_BASE_RESISTANCE_PCT: u32 = 142;
        const ARMOR_BIT: u32 = 1;
        const FIRE_BIT: u32 = 1 << 2;

        // With no aura 142 the slot is the identity and the chain is just base + total_value.
        assert!((base_resistance_pct(&[], ARMOR_BIT) - 1.0).abs() < f64::EPSILON);
        assert_eq!(resistance_chain(1000, 1.0, 250, 1.0), 1250);

        // Bear Form: ×2.8 on the base slot only.
        let bear = [modifier_aura(1178, MOD_BASE_RESISTANCE_PCT, 1, 180)];
        let pct = base_resistance_pct(&bear, ARMOR_BIT);
        assert!((pct - 2.8).abs() < 1e-9, "+180% base armor is a ×2.8 slot");
        assert_eq!(
            resistance_chain(1000, pct, 250, 1.0),
            3050,
            "1000 item armor scales to 2800; the 250 from agility/MOD_RESISTANCE does not scale"
        );
        // An armor-only aura leaves every magic school at the identity.
        assert!((base_resistance_pct(&bear, FIRE_BIT) - 1.0).abs() < f64::EPSILON);

        // Stacking is multiplicative, like every other percent slot: Dire Bear + Toughness rank 5.
        let stacked = [
            modifier_aura(9635, MOD_BASE_RESISTANCE_PCT, 1, 360),
            modifier_aura(16309, MOD_BASE_RESISTANCE_PCT, 1, 10),
        ];
        assert!((base_resistance_pct(&stacked, ARMOR_BIT) - 4.6 * 1.1).abs() < 1e-9);

        // Fire Weakness (25177): −100 folds to the −200 hack-fix, so the base slot flips sign and
        // a target that was not already vulnerable floors at 0.
        let weakness = [modifier_aura(25177, MOD_BASE_RESISTANCE_PCT, 4, -100)];
        let pct = base_resistance_pct(&weakness, FIRE_BIT);
        assert!((pct + 1.0).abs() < f64::EPSILON);
        assert_eq!(resistance_chain(100, pct, 0, 1.0), 0);
        // A `TOTAL_PCT` slot at or below zero zeroes the whole value.
        assert_eq!(resistance_chain(1000, 1.0, 0, 0.0), 0);
        // A creature with a negative create-resistance is *vulnerable* and stays negative.
        assert_eq!(resistance_chain(-50, 1.0, 0, 1.0), -50);
    }

    /// A creature folds the flat `SPELL_AURA_MOD_RESISTANCE` (22) physical pool into its armor
    /// exactly as a player does — `Creature::UpdateArmor` and `Player::UpdateArmor` both end in
    /// `Unit::GetTotalResistanceValue(SPELL_SCHOOL_NORMAL)`, whose `TOTAL_VALUE` slot is where
    /// `Aura::HandleAuraModResistance` puts every armor debuff. Five Sunder Armor (11597, −450 each)
    /// take 2250 armor off a 4000-armor mob; Faerie Fire (9907) takes 505; Curse of Recklessness
    /// (11717) 640. The `SPELL_AURA_MOD_RESISTANCE_PCT` (101) `TOTAL_PCT` slot then scales the lot
    /// (priest Inspiration 15357 `+25%`, warrior Recklessness 13847 `−30%`).
    /// upstream: classic/src/game/Entities/StatSystem.cpp `Creature::UpdateArmor` /
    /// `Player::UpdateArmor` → classic/src/game/Entities/Unit.cpp `Unit::GetTotalResistanceValue`.
    #[test]
    fn creature_armor_folds_the_flat_resistance_pool_like_a_player() {
        // A 4000-armor creature under five Sunder Armor ranks 5 keeps 1750.
        assert_eq!(armor_value(4000, 1.0, 0, -2250, 1.0), 1750);
        // Faerie Fire (9907, −505) on top of the sunders: the pool is additive.
        assert_eq!(armor_value(4000, 1.0, 0, -2755, 1.0), 1245);
        // Debuffs cannot drive armor below zero.
        assert_eq!(armor_value(500, 1.0, 0, -2250, 1.0), 0);
        // A player runs the same chain: 3000 item armor + 200 agility ×2 − 450 from one sunder.
        assert_eq!(armor_value(3000, 1.0, 200, -450, 1.0), 2950);
        // Bear Form's `BASE_PCT` (+180%) scales the item armor alone, not the pool or the agility.
        assert_eq!(armor_value(1000, 2.8, 100, -450, 1.0), 2550);
        // Aura 101 is the `TOTAL_PCT` slot and scales everything: Inspiration's +25%.
        assert_eq!(armor_value(4000, 1.0, 0, -2250, 1.25), 2187);
        // Frostwolf Muzzle (21794, −101%) folds to the −200 hack-fix, zeroing the whole value.
        assert_eq!(armor_value(4000, 1.0, 0, 0, -1.0), 0);
    }

    /// A player's worn resistance gear is the `BASE_VALUE` slot of the very same chain the combat
    /// path reads — `Player::UpdateResistances` writes `GetTotalResistanceValue` into the field
    /// `Unit::GetResistance` returns — so 200 fire resist from gear must mitigate a fire spell, not
    /// only decorate the paperdoll. 610 classic items carry resistance. The
    /// `SPELL_AURA_MOD_RESISTANCE_PCT` (101) `TOTAL_PCT` slot scales the assembled value (Soul
    /// Flame 23272, misc `127`, `+99%`), and penetration bites in afterwards but never below zero.
    /// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateResistances` →
    /// classic/src/game/Entities/Unit.cpp `Unit::GetTotalResistanceValue` /
    /// `Unit::CalculateEffectiveMagicResistancePercent` (the `amount - penetration` clamp).
    #[test]
    fn worn_resistance_gear_counts_against_a_spell() {
        // A player in 200 points of fire resist gear, no auras at all.
        assert_eq!(school_resistance_value(0, 200, 1.0, 0, 1.0, 0), 200);
        // Plus a Fire Resistance Aura-style flat pool (`SPELL_AURA_MOD_RESISTANCE`).
        assert_eq!(school_resistance_value(0, 200, 1.0, 60, 1.0, 0), 260);
        // A creature has no gear: its template resistance is the whole base slot.
        assert_eq!(school_resistance_value(100, 0, 1.0, 60, 1.0, 0), 160);
        // Aura 101 is the `TOTAL_PCT` slot: Soul Flame's +99% on 200 gear resist.
        assert_eq!(school_resistance_value(0, 200, 1.0, 0, 1.99, 0), 398);
        // Fire Weakness (25177, `BASE_PCT` −100 → the −200 hack-fix) strips the gear entirely.
        assert_eq!(school_resistance_value(0, 200, -1.0, 0, 1.0, 0), 0);
        // Penetration (stored negative) bites into the total but cannot go under zero.
        assert_eq!(school_resistance_value(0, 200, 1.0, 0, 1.0, -75), 125);
        assert_eq!(school_resistance_value(0, 200, 1.0, 0, 1.0, -400), 0);
        // A vulnerable creature (negative template resistance) stays negative.
        assert_eq!(school_resistance_value(-50, 0, 1.0, 0, 1.0, 0), -50);
    }

    /// `SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS` (180) is the Argent Dawn / Scourge-gear line:
    /// Rune of the Dawn (24198) and Increase Spell Dam Undead 14/26/35/48/60 (21010, 28876, 22849,
    /// 24197, 28890) carry misc `32` (`CREATURE_TYPE_UNDEAD`), Increase Spell Dam Demons 14 (21011)
    /// misc `4`, Champion of the Dawn (29113) misc `36` (undead + demons). The amount is added flat
    /// to the damage — it is `DoneTotal`, never scaled by the spell's coefficient or level penalty —
    /// and only against a victim whose creature-type bit the misc mask covers.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone`
    /// (`DoneTotal += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_FLAT_SPELL_DAMAGE_VERSUS, …)`).
    #[test]
    fn flat_spell_damage_versus_counts_only_the_matching_creature_type() {
        const MOD_FLAT_SPELL_DAMAGE_VERSUS: u32 = 180;
        /// `CREATURE_TYPE_UNDEAD` (6) → `1 << 5`.
        const UNDEAD: u32 = 32;
        /// `CREATURE_TYPE_HUMANOID` (7) → `1 << 6`.
        const HUMANOID: u32 = 64;
        /// `CREATURE_TYPE_DEMON` (3) → `1 << 2`.
        const DEMON: u32 = 4;

        let rune = [modifier_aura(24198, MOD_FLAT_SPELL_DAMAGE_VERSUS, 32, 48)];
        assert_eq!(flat_spell_damage_versus(&rune, UNDEAD), 48);
        assert_eq!(flat_spell_damage_versus(&rune, HUMANOID), 0);

        // Champion of the Dawn (29113) covers undead AND demons with one misc mask.
        let champion = [modifier_aura(29113, MOD_FLAT_SPELL_DAMAGE_VERSUS, 36, 85)];
        assert_eq!(flat_spell_damage_versus(&champion, UNDEAD), 85);
        assert_eq!(flat_spell_damage_versus(&champion, DEMON), 85);
        assert_eq!(flat_spell_damage_versus(&champion, HUMANOID), 0);

        // Two matching sources are additive (the aura is a plain by-mask modifier total).
        let both = [
            modifier_aura(24198, MOD_FLAT_SPELL_DAMAGE_VERSUS, 32, 48),
            modifier_aura(28876, MOD_FLAT_SPELL_DAMAGE_VERSUS, 32, 26),
        ];
        assert_eq!(flat_spell_damage_versus(&both, UNDEAD), 74);
        // A victim with no creature-type bits (mask 0) matches nothing.
        assert_eq!(flat_spell_damage_versus(&both, 0), 0);
    }

    /// `SPELL_AURA_MOD_CRIT_PERCENT_VERSUS` (169) is the hunter Survival slaying line: Humanoid
    /// Slaying (19151/19152/19153, misc `64` = `CREATURE_TYPE_HUMANOID`, `+1`/`+2`/`+3`) and
    /// Monster Slaying (24293/24294/24295, misc `19` = beast + dragonkin + giant). Despite the
    /// name it does not raise the crit CHANCE — it lands in `GetCritMultiplier`'s bonus percent,
    /// so it makes crits hit harder against that creature type, for melee swings and spells
    /// alike, exactly as the talents' "increases critical damage" tooltip says.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCritMultiplier`
    /// (`bonus += GetTotalAuraModifierByMiscMask(SPELL_AURA_MOD_CRIT_PERCENT_VERSUS,
    /// creatureTypeMask)`).
    #[test]
    fn crit_percent_versus_counts_only_the_matching_creature_type() {
        const MOD_CRIT_PERCENT_VERSUS: u32 = 169;
        /// `CREATURE_TYPE_HUMANOID` (7) → `1 << 6`.
        const HUMANOID: u32 = 64;
        /// `CREATURE_TYPE_UNDEAD` (6) → `1 << 5`.
        const UNDEAD: u32 = 32;
        /// `CREATURE_TYPE_BEAST` (1) → `1 << 0`.
        const BEAST: u32 = 1;

        let slaying = [modifier_aura(19153, MOD_CRIT_PERCENT_VERSUS, 64, 3)];
        assert_eq!(crit_percent_versus(&slaying, HUMANOID), 3);
        assert_eq!(crit_percent_versus(&slaying, UNDEAD), 0);

        // Monster Slaying's misc 19 covers beasts, dragonkin and giants at once.
        let monster = [modifier_aura(24295, MOD_CRIT_PERCENT_VERSUS, 19, 3)];
        assert_eq!(crit_percent_versus(&monster, BEAST), 3);
        assert_eq!(crit_percent_versus(&monster, HUMANOID), 0);

        // Two matching sources are additive against a matching victim.
        let both = [
            modifier_aura(19153, MOD_CRIT_PERCENT_VERSUS, 64, 3),
            modifier_aura(19152, MOD_CRIT_PERCENT_VERSUS, 64, 2),
        ];
        assert_eq!(crit_percent_versus(&both, HUMANOID), 5);
        // The bonus feeds the crit multiplier: a ×2 melee crit becomes ×2.1 against humanoids.
        assert_eq!(
            spell_crit_amount(
                spells::DAMAGE_CLASS_MELEE,
                crit_percent_versus(&both, HUMANOID),
                1000,
                false
            ),
            2100
        );
    }

    /// `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS` (168) is the by-creature-type PERCENT damage bonus. Its
    /// 1.12 carriers are the Troll racial Beast Slaying (20557, misc `1` = beast, `+5%`), the rogue
    /// talent Murder (14158/14159, misc `211` = beast + dragonkin + giant + humanoid + mechanical,
    /// `+1%`/`+2%`), the slaying weapon enchants Humanoid Slaying (19151-19153, misc `64`) and
    /// Monster Slaying (24293-24295, misc `19`), Elemental Slayer (24991, misc `8`, `+40%`) and the
    /// Echoes of Lordaeron / Increased Damage lines (misc `32` = undead).
    ///
    /// Unlike its flat siblings (180, 169) upstream folds it with
    /// `GetTotalAuraMultiplierByMiscMask`, so two matching sources stack MULTIPLICATIVELY and a
    /// victim with no creature-type bits (mask `0`) short-circuits to the identity.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` /
    /// `Unit::MeleeDamageBonusDone`
    /// (`DoneTotalMod *= GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_DAMAGE_DONE_VERSUS, …)`).
    #[test]
    fn damage_done_versus_multiplies_only_the_matching_creature_type() {
        const MOD_DAMAGE_DONE_VERSUS: u32 = 168;
        /// `CREATURE_TYPE_BEAST` (1) → `1 << 0`.
        const BEAST: u32 = 1;
        /// `CREATURE_TYPE_ELEMENTAL` (4) → `1 << 3`.
        const ELEMENTAL: u32 = 8;
        /// `CREATURE_TYPE_UNDEAD` (6) → `1 << 5`.
        const UNDEAD: u32 = 32;
        /// `CREATURE_TYPE_HUMANOID` (7) → `1 << 6`.
        const HUMANOID: u32 = 64;

        // Beast Slaying (20557): a Troll deals +5% to beasts and nothing extra to anything else.
        let troll = [modifier_aura(20557, MOD_DAMAGE_DONE_VERSUS, 1, 5)];
        assert!((damage_done_versus_mult(&troll, BEAST) - 1.05).abs() < 1e-9);
        assert!((damage_done_versus_mult(&troll, HUMANOID) - 1.0).abs() < f64::EPSILON);

        // Murder rank 2 (14159): one misc mask covers five creature types at once.
        let murder = [modifier_aura(14159, MOD_DAMAGE_DONE_VERSUS, 211, 2)];
        assert!((damage_done_versus_mult(&murder, HUMANOID) - 1.02).abs() < 1e-9);
        assert!((damage_done_versus_mult(&murder, BEAST) - 1.02).abs() < 1e-9);
        assert!((damage_done_versus_mult(&murder, UNDEAD) - 1.0).abs() < f64::EPSILON);

        // Two matching sources stack MULTIPLICATIVELY (1.05 × 1.02), not additively (1.07).
        let both = [
            modifier_aura(20557, MOD_DAMAGE_DONE_VERSUS, 1, 5),
            modifier_aura(14159, MOD_DAMAGE_DONE_VERSUS, 211, 2),
        ];
        assert!((damage_done_versus_mult(&both, BEAST) - 1.071).abs() < 1e-9);

        // Elemental Slayer (24991) is the big one: +40% against elementals.
        let slayer = [modifier_aura(24991, MOD_DAMAGE_DONE_VERSUS, 8, 40)];
        assert!((damage_done_versus_mult(&slayer, ELEMENTAL) - 1.4).abs() < 1e-9);

        // A victim with no creature-type bits (`GetCreatureTypeMask` == 0 — a game object, a
        // `CREATURE_TYPE` of 0) takes the identity: upstream returns 1.0 before scanning.
        assert!((damage_done_versus_mult(&both, 0) - 1.0).abs() < f64::EPSILON);
    }

    /// `SPELL_AURA_MOD_LANGUAGE` (75) overrides the language a player speaks in: the five Curse of
    /// Tongues ranks (1714, 11719, 12889, 13338, 15470 and the creature-cast 25195) force Demonic
    /// (misc `8`), Fury of Forgewright (15494) Dwarvish (`6`), Speak Draconic (23758) Draconic
    /// (`11`). Upstream takes the FIRST such aura's misc value, not the strongest or the newest —
    /// "only single case used".
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode`
    /// (`lang = ModLangAuras.front()->GetModifier()->m_miscvalue`).
    #[test]
    fn a_mod_language_aura_overrides_the_spoken_language() {
        const MOD_LANGUAGE: u32 = 75;
        // No aura: the player keeps the language they typed in.
        assert_eq!(forced_language(&[]), None);
        // Curse of Tongues forces Demonic (8).
        let tongues = [modifier_aura(1714, MOD_LANGUAGE, 8, 0)];
        assert_eq!(forced_language(&tongues), Some(8));
        // Two overrides: the FIRST-applied one wins, matching `ModLangAuras.front()`.
        let both = [
            modifier_aura(1714, MOD_LANGUAGE, 8, 0),
            modifier_aura(23758, MOD_LANGUAGE, 11, 0),
        ];
        assert_eq!(forced_language(&both), Some(8));
        // An unrelated aura does not force anything.
        let other = [modifier_aura(1714, 65, 0, -60)];
        assert_eq!(forced_language(&other), None);
    }

    /// `SPELL_AURA_STATE_IMMUNITY` (38) makes its holder immune to incoming effects that apply the
    /// aura type in its misc value — `m_spellImmune[IMMUNITY_STATE]`, checked by
    /// `Unit::IsImmuneToSpellEffect` alongside the mechanic list. Recklessness (13847) names aura
    /// `7` (`SPELL_AURA_MOD_FEAR`), Thickskull (829) and Blood Siphon (24322/24323) aura `12`
    /// (`SPELL_AURA_MOD_STUN`), Attract Rager (20544) and Immune Effect: Taunt & `AttackMe` (26602)
    /// aura `11` (`SPELL_AURA_MOD_TAUNT`). Only the immune slot is dropped; the rest of the spell
    /// still lands.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModStateImmunity`
    /// (`ApplySpellImmune(this, IMMUNITY_STATE, misc, apply)`) →
    /// classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpellEffect`.
    #[test]
    fn a_state_immunity_aura_drops_the_effect_that_applies_that_aura() {
        const STATE_IMMUNITY: u32 = 38;
        /// `SPELL_AURA_MOD_FEAR`.
        const MOD_FEAR: u32 = 7;
        /// `SPELL_AURA_PERIODIC_DAMAGE`.
        const PERIODIC_DAMAGE: u32 = 3;
        // A two-effect Fear: slot 0 applies MOD_FEAR, slot 1 a periodic damage.
        let mut fear = spells::SpellTemplate::test_zeroed();
        fear.effect = [6, 6, 0];
        fear.apply_aura = [MOD_FEAR, PERIODIC_DAMAGE, 0];
        let live = 0b011;

        // Recklessness on the holder: the fear slot is immune, the damage slot still lands.
        let reckless = [modifier_aura(13847, STATE_IMMUNITY, 7, 0)];
        assert_eq!(
            effect_immune_mask(&fear, live, &reckless),
            0b010,
            "aura 38 misc 7 must drop the MOD_FEAR slot and leave the rest"
        );
        // A holder immune to a different aura type keeps both slots.
        let thickskull = [modifier_aura(829, STATE_IMMUNITY, 12, 0)];
        assert_eq!(effect_immune_mask(&fear, live, &thickskull), live);
        // No immunity at all: nothing is dropped.
        assert_eq!(effect_immune_mask(&fear, live, &[]), live);
        // A slot that applies no aura (`EffectApplyAuraName == 0`) is never state-immune.
        let mut strike = spells::SpellTemplate::test_zeroed();
        strike.effect = [2, 0, 0];
        strike.apply_aura = [0, 0, 0];
        assert_eq!(effect_immune_mask(&strike, 0b001, &reckless), 0b001);
    }

    /// `SPELL_AURA_EFFECT_IMMUNITY` (37) makes its holder immune to incoming effects whose
    /// `SpellEffects` id its misc value names — upstream's `m_spellImmune[IMMUNITY_EFFECT]`, the
    /// first list `Unit::IsImmuneToSpellEffect` walks. The Warsong/Silverwing flags (23333/23335)
    /// and Silithyst (29519) name `85` (`SPELL_EFFECT_SUMMON_PLAYER`) so a flag carrier cannot be
    /// summoned out of the field; Immune Effect: Taunt (20027) names `63` (`SPELL_EFFECT_THREAT`)
    /// and Immune Effect: Taunt & `AttackMe` (26602) `114` (`SPELL_EFFECT_ATTACK_ME`). Only the
    /// immune slot is dropped; the rest of the spell still lands.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModEffectImmunity`
    /// (`ApplySpellImmune(this, IMMUNITY_EFFECT, misc, apply)`) →
    /// classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpellEffect`.
    #[test]
    fn an_effect_immunity_aura_drops_the_slot_carrying_that_effect() {
        const EFFECT_IMMUNITY: u32 = 37;
        /// `SPELL_EFFECT_SUMMON_PLAYER`.
        const SUMMON_PLAYER: i32 = 85;
        /// `SPELL_EFFECT_THREAT`.
        const THREAT: i32 = 63;
        /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
        const SCHOOL_DAMAGE: i32 = 2;

        // Ritual of Summoning's summon slot plus an unrelated damage slot.
        let mut summon = spells::SpellTemplate::test_zeroed();
        summon.effect = [SUMMON_PLAYER, SCHOOL_DAMAGE, 0];
        let live = 0b011;

        // Warsong Flag (23333) names effect 85: the summon slot is stripped, the damage still lands.
        let flag = [modifier_aura(23333, EFFECT_IMMUNITY, SUMMON_PLAYER, 0)];
        assert_eq!(
            effect_immune_mask(&summon, live, &flag),
            0b010,
            "aura 37 misc 85 must drop the SUMMON_PLAYER slot and leave the rest"
        );
        assert!(aura_effect_immune(&flag, SUMMON_PLAYER));
        assert!(!aura_effect_immune(&flag, THREAT));

        // A holder immune to a different effect id keeps both slots.
        let taunt_immune = [modifier_aura(20027, EFFECT_IMMUNITY, THREAT, 0)];
        assert_eq!(effect_immune_mask(&summon, live, &taunt_immune), live);
        // No immunity at all: nothing is dropped.
        assert_eq!(effect_immune_mask(&summon, live, &[]), live);

        // Veil of Darkness (28350) carries two aura-37 effects at once (10 HEAL, 67 HEAL_MAX_HEALTH).
        let veil = {
            let mut aura = modifier_aura(28350, EFFECT_IMMUNITY, 10, 0);
            aura.modifiers.push((EFFECT_IMMUNITY, 67, 0));
            [aura]
        };
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.effect = [10, 67, SCHOOL_DAMAGE];
        assert_eq!(
            effect_immune_mask(&heal, 0b111, &veil),
            0b100,
            "both named effects are dropped, the third slot survives"
        );
    }

    /// `SPELL_AURA_MECHANIC_IMMUNITY_MASK` (147) is the bitmask form of aura 77: bit `N-1` of its
    /// misc value names mechanic `N`, so Blue Dragon Immunity (18747, misc `817` = bits 0/4/5/8/9)
    /// covers charm (1), fear (5), grip (6), silence (9) and sleep (10) with one effect. It is read
    /// at exactly the same two places as the scalar sibling — the spell-wide `Mechanic` arm of
    /// `IsImmuneToSpell` and the per-effect `EffectMechanic` arm of `IsImmuneToSpellEffect`.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToSpell` /
    /// `Unit::IsImmuneToSpellEffect` (`m_miscvalue & (1 << (mechanic - 1))`).
    #[test]
    fn a_mechanic_immunity_mask_aura_covers_every_mechanic_in_its_bitmask() {
        const MECHANIC_IMMUNITY_MASK: u32 = 147;
        /// Blue Dragon Immunity's misc: charm | fear | grip | silence | sleep.
        const BLUE_DRAGON: i32 = 817;
        const MECHANIC_CHARM: u32 = 1;
        const MECHANIC_FEAR: u32 = 5;
        const MECHANIC_SLEEP: u32 = 10;
        const MECHANIC_STUN: u32 = 12;

        let blue = [modifier_aura(18747, MECHANIC_IMMUNITY_MASK, BLUE_DRAGON, 0)];
        assert!(aura_mechanic_immune(&blue, MECHANIC_CHARM), "bit 0 = charm");
        assert!(aura_mechanic_immune(&blue, MECHANIC_FEAR), "bit 4 = fear");
        assert!(aura_mechanic_immune(&blue, MECHANIC_SLEEP), "bit 9 = sleep");
        assert!(
            !aura_mechanic_immune(&blue, MECHANIC_STUN),
            "bit 11 is clear: stun still lands"
        );
        // Mechanic 0 means "no mechanic" and must never match, whatever the mask holds.
        assert!(!aura_mechanic_immune(&blue, 0));
        assert!(!aura_mechanic_immune(
            &[modifier_aura(18747, MECHANIC_IMMUNITY_MASK, -1, 0)],
            0
        ));

        // Spell-wide: a Fear (MECHANIC_FEAR) is refused outright.
        let mut fear = spells::SpellTemplate::test_zeroed();
        fear.mechanic = MECHANIC_FEAR;
        assert!(spell_mechanic_immune(&fear, &blue));
        assert!(!spell_mechanic_immune(&fear, &[]));

        // Per-effect: only the slot carrying a covered EffectMechanic is stripped.
        let mut mixed = spells::SpellTemplate::test_zeroed();
        mixed.effect = [2, 6, 0];
        mixed.effect_mechanic = [0, MECHANIC_SLEEP, 0];
        assert_eq!(effect_immune_mask(&mixed, 0b011, &blue), 0b001);
        let mut stunner = spells::SpellTemplate::test_zeroed();
        stunner.effect = [2, 6, 0];
        stunner.effect_mechanic = [0, MECHANIC_STUN, 0];
        assert_eq!(effect_immune_mask(&stunner, 0b011, &blue), 0b011);
    }

    /// `SPELL_AURA_DAMAGE_IMMUNITY` (40) makes its holder take no damage of the schools in its
    /// misc mask — upstream's `m_spellImmune[IMMUNITY_DAMAGE]`, which `Unit::IsImmuneToDamage`
    /// checks alongside the school-immunity list. Self Invulnerability (16621), Sanctuary
    /// (2351/2353/2354), Shadowskin (409/410/411), Blur III (863) and Water Bubble (7383) all name
    /// mask `1` (physical); Stoneskin (28995) and Stun Self + Immune (28782) name `127` (every
    /// school). Unlike `SPELL_AURA_SCHOOL_IMMUNITY` (39) it stops damage only — the spell itself
    /// still lands — so it must NOT be folded into the spell-level immunity gate.
    /// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModDmgImmunity`
    /// (`ApplySpellImmune(this, IMMUNITY_DAMAGE, misc, apply)`) →
    /// classic/src/game/Entities/Unit.cpp `Unit::IsImmuneToDamage`.
    #[test]
    fn a_damage_immunity_aura_zeroes_damage_of_its_schools() {
        const DAMAGE_IMMUNITY: u32 = 40;
        const SCHOOL_IMMUNITY: u32 = 39;
        /// `SPELL_SCHOOL_MASK_NORMAL`.
        const PHYSICAL: u32 = 0x01;
        /// `SPELL_SCHOOL_MASK_FIRE`.
        const FIRE: u32 = 0x04;

        // Self Invulnerability (16621): physical damage only.
        let invuln = [modifier_aura(16621, DAMAGE_IMMUNITY, 1, 0)];
        assert!(damage_school_immune(&invuln, PHYSICAL));
        assert!(!damage_school_immune(&invuln, FIRE));

        // Stoneskin (28995) names every school (mask 127).
        let stoneskin = [modifier_aura(28995, DAMAGE_IMMUNITY, 127, 0)];
        assert!(damage_school_immune(&stoneskin, FIRE));

        // The school-immunity aura (39) still counts at the damage gate, as upstream checks both.
        let school = [modifier_aura(642, SCHOOL_IMMUNITY, 127, 0)];
        assert!(damage_school_immune(&school, FIRE));
        // And an unrelated aura grants nothing.
        assert!(!damage_school_immune(&[modifier_aura(1, 137, 0, 50)], FIRE));
        // A damage immunity is NOT a spell-school immunity: the cast still lands on the holder.
        assert!(!school_mask_immune(&invuln, PHYSICAL));
    }

    #[test]
    fn stealth_detection_range_grows_with_level_and_shrinks_with_strength() {
        // 30 base + 5/level past 1, minus stealth strength, at 0.3 yd/point, floored at the
        // observer's combat reach (1.5 for a player).
        // A level-1 observer vs a strength-30 stealther: 30 + 0 − 30 = 0 points → floored to 1.5 yd.
        assert!((stealth_visibility_distance(1, 0, 30, false, 1.5) - 1.5).abs() < 0.001);
        // A higher-level observer detects from further: level 11 → (30 + 50 − 30)·0.3 = 15 yd.
        assert!((stealth_visibility_distance(11, 0, 30, false, 1.5) - 15.0).abs() < 0.001);
        // Stronger stealth shrinks the range back to the floor.
        assert!((stealth_visibility_distance(1, 0, 1000, false, 1.5) - 1.5).abs() < 0.001);
    }

    /// `std::max(target->GetCombatReach(), visibilityRange)` — and `target` is the observer, so a
    /// wide-reach observer keeps detecting at its own reach even when every point term cancels.
    ///
    /// upstream: classic/src/game/Entities/ObjectVisibility.cpp
    /// `VisibilityData::GetStealthVisibilityDistance` (:186)
    #[test]
    fn the_detection_floor_is_the_observers_own_combat_reach() {
        // 2950 of the 10,534 live `creature_model_info` rows carry `combat_reach > 1.5`; a 6-yard
        // scanner floors there, not at the player's 1.5.
        assert!((stealth_visibility_distance(1, 0, 1000, false, 6.0) - 6.0).abs() < 0.001);
        // The floor never shrinks a range the points already earned.
        assert!((stealth_visibility_distance(11, 0, 30, false, 6.0) - 15.0).abs() < 0.001);
    }

    #[test]
    fn stealth_detect_auras_extend_the_range() {
        // A level-1 observer vs strength-30 stealth normally floors at 1.5 yd; a +60 stealth-detect
        // aura turns it into (30 + 60 − 30)·0.3 = 18 yd. upstream: GetStealthDetectionStrength term.
        assert!((stealth_visibility_distance(1, 60, 30, false, 1.5) - 18.0).abs() < 0.001);
    }

    #[test]
    fn player_observer_stealth_detection_is_capped() {
        // A very high-level NPC observer detects far: level 200 → (30 + 995)·0.3 ≈ 307 yd.
        assert!(stealth_visibility_distance(200, 0, 0, false, 1.5) > 300.0);
        // The same observer as a *player* is hard-capped at MAX_PLAYER_STEALTH_DETECT_RANGE (45 yd).
        assert!((stealth_visibility_distance(200, 0, 0, true, 1.5) - 45.0).abs() < 0.001);
    }

    #[test]
    fn power_drain_caps_at_current_and_energizes_only_a_shared_pool() {
        // Arrange / Act / Assert: a 200-roll against 120 current power drains 120; sharing the pool
        // at a 0 (⇒ default 1×) multiplier returns the drained amount as the caster's gain.
        assert_eq!(power_drain_amounts(200, 120, 0.0, true), (120, 120));
        // A non-default multiplier scales only the caster's gain, not the amount drained.
        assert_eq!(power_drain_amounts(50, 300, 1.5, true), (50, 75));
        // A self-drain (or a power-type mismatch) drains but grants no power.
        assert_eq!(power_drain_amounts(50, 300, 1.5, false), (50, 0));
    }

    #[test]
    fn power_burn_caps_at_current_and_takes_the_multiplier_literally() {
        // Arrange / Act / Assert: Mana Burn's 0.5 ratio turns the burned power into half as much
        // school damage, and the burn is capped at the target's current power.
        assert_eq!(power_burn_amounts(500, 500, 0.5), (500, 250));
        assert_eq!(power_burn_amounts(500, 300, 0.5), (300, 150));
        // A zero multiplier (unlike drain, no 1× default) burns the power for no damage.
        assert_eq!(power_burn_amounts(500, 300, 0.0), (300, 0));
    }

    #[test]
    fn cast_denied_aura_bounced_maps_to_the_aura_bounced_wire_reason() {
        use crate::spells::CastFailure as Reason;
        // Power Infusion's refusal against Arcane Power surfaces SPELL_FAILED_AURA_BOUNCED.
        assert_eq!(
            cast_denied_reason(crate::scripts::CastDenied::AuraBounced),
            Reason::AURA_BOUNCED
        );
        // The pre-existing variants still map as before.
        assert_eq!(
            cast_denied_reason(crate::scripts::CastDenied::BadTargets),
            Reason::BAD_TARGETS
        );
    }

    #[test]
    fn ignite_banks_the_talent_percentage_of_the_crit() {
        // Arrange / Act: Ignite rank 5 (20%) of a 1000-damage fire crit.
        let banked = ignite_banked_damage(1000, 20);

        // Assert
        assert_eq!(banked, 200);
    }

    #[test]
    fn ignite_truncates_toward_zero() {
        // Arrange / Act: rank 1 (4%) of 99 → 3.96, truncated to 3 (the C++ int32 cast).
        let banked = ignite_banked_damage(99, 4);

        // Assert
        assert_eq!(banked, 3);
    }

    #[test]
    fn flametongue_scales_damage_by_weapon_speed() {
        // Arrange / Act: a 2.6s weapon, dummy value 25 → round(25 * 0.01 * 2.6) = round(0.65) = 1.
        let damage = flametongue_weapon_damage(25, 2600);

        // Assert
        assert_eq!(damage, 1);
    }

    #[test]
    fn flametongue_scales_with_a_slower_weapon() {
        // Arrange / Act: a 3.8s weapon, dummy value 100 → round(100 * 0.01 * 3.8) = round(3.8) = 4.
        let damage = flametongue_weapon_damage(100, 3800);

        // Assert
        assert_eq!(damage, 4);
    }

    /// The Flametongue Totem proc "does not scale with gear": weapon speed only, times the
    /// Improved-Weapon-Totems enchantment modifier, truncated like the C++ `int32` conversion.
    /// upstream: `Spell::EffectDummy` (the `SpellFamilyFlags & 0x400000000` arm)
    #[test]
    fn flametongue_totem_folds_the_enchantment_modifier() {
        // Rank 4 (16389)'s dummy value 122 on a 2.0s weapon: 122 * 0.01 * 2.0 = 2.44 → 2.
        assert_eq!(flametongue_totem_damage(122, 2000, 0), 2);
        // Improved Weapon Totems rank 2 (+24% Flametongue): 2.44 * 1.24 = 3.0256 → 3.
        assert_eq!(flametongue_totem_damage(122, 2000, 24), 3);
        // A zero/negative dummy value deals nothing.
        assert_eq!(flametongue_totem_damage(0, 2000, 24), 0);
    }

    /// Every Lightning Shield rank remaps to its damage spell (spell.dbc's own trigger 26545 is
    /// an inert dummy), and the Ten Storms set procs remap with 23551's zap forced at the victim.
    /// upstream: `Unit::HandleProcTriggerSpellAuraProc` (the `SPELLFAMILY_SHAMAN` arm)
    #[test]
    fn shaman_proc_overrides_map_each_lightning_shield_rank_to_its_damage_spell() {
        // The seven ranks, in rank order — note rank 7 maps to 26363, BELOW rank 1's 26364.
        for (rank_aura, damage_spell) in [
            (324, 26_364),
            (325, 26_365),
            (905, 26_366),
            (945, 26_367),
            (8_134, 26_369),
            (10_431, 26_370),
            (10_432, 26_363),
        ] {
            assert_eq!(
                shaman_proc_trigger_override(rank_aura, 26_545),
                (damage_spell, false),
                "rank aura {rank_aura}"
            );
        }
        // The Ten Storms: 23551 zaps the ATTACKER (upstream's `target = pVictim`), its damage
        // aura 23552 chains into 27635.
        assert_eq!(shaman_proc_trigger_override(23_551, 0), (23_552, true));
        assert_eq!(shaman_proc_trigger_override(23_552, 0), (27_635, false));
        // An unlisted aura keeps its data trigger.
        assert_eq!(shaman_proc_trigger_override(974, 28_820), (28_820, false));
    }

    /// Totems refuse taunts, direct heals/energizes, negative aura applies and positive periodic
    /// regeneration — but never a fitting shaman totem-benefit spell (the caller's carve-out).
    /// upstream: `Totem::IsImmuneToSpellEffect` (:260-296)
    #[test]
    fn totem_effect_immunities_follow_the_reference_switch() {
        /// `TARGET_UNIT_FRIEND` (helpful) / `TARGET_UNIT_ENEMY` (harmful).
        const TARGET_FRIEND: u32 = 21;
        const TARGET_ENEMY: u32 = 6;
        // A direct heal is immune whatever its polarity says.
        let mut heal = spells::SpellTemplate::test_zeroed();
        heal.effect = [10, 0, 0];
        heal.implicit_target_a = [TARGET_FRIEND, 0, 0];
        assert!(totem_immune_effect(&heal, 0));
        // So are energize (30), heal-max-health (67), heal-mechanical (75) and taunt (114).
        for kind in [30, 67, 75, 114] {
            let mut spell = spells::SpellTemplate::test_zeroed();
            spell.effect = [kind, 0, 0];
            assert!(totem_immune_effect(&spell, 0), "effect {kind}");
        }
        // A negative aura apply (a curse) is immune…
        let mut curse = spells::SpellTemplate::test_zeroed();
        curse.effect = [6, 0, 0];
        curse.apply_aura = [29, 0, 0];
        curse.implicit_target_a = [TARGET_ENEMY, 0, 0];
        assert!(totem_immune_effect(&curse, 0));
        // …a positive periodic heal (Renew) too…
        let mut renew = spells::SpellTemplate::test_zeroed();
        renew.effect = [6, 0, 0];
        renew.apply_aura = [8, 0, 0];
        renew.implicit_target_a = [TARGET_FRIEND, 0, 0];
        assert!(totem_immune_effect(&renew, 0));
        // …but a positive flat buff (a stat aura) lands.
        let mut buff = spells::SpellTemplate::test_zeroed();
        buff.effect = [6, 0, 0];
        buff.apply_aura = [29, 0, 0];
        buff.implicit_target_a = [TARGET_FRIEND, 0, 0];
        assert!(!totem_immune_effect(&buff, 0));
        // A plain school-damage effect lands whatever the polarity.
        let mut nuke = spells::SpellTemplate::test_zeroed();
        nuke.effect = [2, 0, 0];
        nuke.implicit_target_a = [TARGET_ENEMY, 0, 0];
        assert!(!totem_immune_effect(&nuke, 0));
    }

    #[test]
    fn touch_of_weakness_maps_each_rank_to_its_debuff() {
        // Arrange / Act / Assert
        assert_eq!(touch_of_weakness_debuff(2652), Some(2943));
        assert_eq!(touch_of_weakness_debuff(25461), Some(25460));
        assert_eq!(touch_of_weakness_debuff(0), None);
    }

    #[test]
    fn wyvern_sting_maps_each_rank_to_its_dot() {
        // Arrange / Act / Assert
        assert_eq!(wyvern_sting_dot(19386), Some(24131));
        assert_eq!(wyvern_sting_dot(24133), Some(24135));
        assert_eq!(wyvern_sting_dot(0), None);
    }

    #[test]
    fn sanctuary_clears_root_only_for_rogue_vanish() {
        // Arrange / Act / Assert: Vanish (rogue family, flag 0x800) frees the caster from root.
        assert!(sanctuary_clears_caster_root(
            spells::SPELLFAMILY_ROGUE,
            0x0000_0000_0000_0800
        ));
    }

    #[test]
    fn sanctuary_spares_root_for_non_vanish_rogue_spell() {
        // Arrange / Act / Assert: a rogue spell without the Vanish flag does not clear root.
        assert!(!sanctuary_clears_caster_root(
            spells::SPELLFAMILY_ROGUE,
            0x0000_0000_0000_0001
        ));
    }

    #[test]
    fn sanctuary_spares_root_for_non_rogue_family() {
        // Arrange / Act / Assert: Divine Intervention (generic family) carries the Vanish bit value
        // but a non-rogue family never triggers the root clear.
        assert!(!sanctuary_clears_caster_root(
            spells::SPELLFAMILY_GENERIC,
            0x0000_0000_0000_0800
        ));
    }

    /// The script-facing refusal variants map to their exact wire codes — Conflagrate's two arms
    /// (`SPELL_FAILED_BAD_IMPLICIT_TARGETS` with no target, `SPELL_FAILED_TARGET_AURASTATE` when
    /// the caster's own Immolate is absent) and Create Healthstone's
    /// `SPELL_FAILED_TOO_MANY_OF_ITEM`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5289-5312) +
    /// classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp
    /// `CreateHealthStoneWarlock::OnCheckCast`
    #[test]
    fn cast_denied_maps_the_exact_upstream_failure_codes() {
        use crate::spells::CastFailure as Reason;
        assert_eq!(
            cast_denied_reason(crate::scripts::CastDenied::TargetAurastate),
            Reason::TARGET_AURASTATE
        );
        assert_eq!(
            cast_denied_reason(crate::scripts::CastDenied::BadImplicitTargets),
            Reason::BAD_IMPLICIT_TARGETS
        );
        assert_eq!(
            cast_denied_reason(crate::scripts::CastDenied::TooManyOfItem),
            Reason::TOO_MANY_OF_ITEM
        );
    }
}
