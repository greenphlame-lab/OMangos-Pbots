//! Creature stat/scaling/model resolution + summon-template loading, extracted from [`super`](super)
//! (the `entities.rs` monolith split).
//!
//! The creature-construction data layer: `creature_template_classlevelstats` base stats, level and
//! vitals resolution, pet scaling, creature model/scale/display-id resolution, conditional-spawn
//! (`creature_conditional_spawn`) data, and the summoned creature/gameobject template loaders. Pure
//! data/logic — no `MapState` coupling. Byte-identical: the items move verbatim from `entities.rs`.

use std::collections::HashMap;

use db::PgPool;
use dbc::Dbc;
use rand::Rng;
use shared::{HighGuid, ObjectGuid};
use sqlx::Row as _;

use super::{Creature, GameObject, LoadError, Position, byte, count, count_i64};

/// A creature's level-and-class base stats, drawn from `creature_template_classlevelstats`.
/// upstream: `CreatureClassLvlStats`.
///
/// A missing `(level, unitclass)` lookup means the caller keeps the template's old-style damage,
/// exactly as `Creature::SelectLevel` falls back when `GetCreatureClassLvlStats` returns null.
#[derive(Clone, Copy)]
pub(crate) struct ClassLevelStats {
    base_health: i32,
    base_mana: i32,
    base_armor: i32,
    base_damage: f32,
    base_melee_attack_power: f32,
    /// `creature_template_classlevelstats.baserangedattackpower` — the ranged band's AP term and
    /// `m_baseRAP`. upstream: `CreatureClassLvlStats::BaseRangedAttackPower`.
    base_ranged_attack_power: f32,
    strength: i32,
    /// `creature_template_classlevelstats.intellect` — `sqrt(intellect)` leads the in-combat mana
    /// regen arm. upstream: `CreatureClassLvlStats::Intellect`.
    intellect: i32,
    /// `creature_template_classlevelstats.spirit` — `Unit::OCTRegenMPPerSpirit`'s only input.
    /// upstream: `CreatureClassLvlStats::Spirit`.
    spirit: i32,
    /// `creature_template_classlevelstats.agility` — the create agility, `GetStat(STAT_AGILITY)`'s
    /// base: twice it is armor, and the owner's pet frame shows it. upstream:
    /// `CreatureClassLvlStats::Agility`.
    agility: i32,
}

impl ClassLevelStats {
    /// `BaseDamage` — the melee band's centre, and the creature-level spell scaling's measure of a
    /// level's power. upstream: `CreatureClassLvlStats::BaseDamage`.
    pub(crate) const fn base_damage(&self) -> f32 {
        self.base_damage
    }
}

/// Every `creature_template_classlevelstats` row, keyed by `(level, class)` (both `smallint`).
/// upstream: `ObjectMgr::GetCreatureClassLvlStats` (a store lookup, not a join — matching the C++).
pub(crate) type ClassLevelStatStore = HashMap<(i16, i16), ClassLevelStats>;

/// Loads the whole class-level-stats table once for a bulk creature load.
pub(crate) async fn load_class_level_stats(
    pool: &PgPool,
) -> Result<ClassLevelStatStore, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB — and,
    // here, so widening the SELECT needs no `.sqlx` churn. Columns are read BY NAME through
    // `try_get`, never positionally: eight of these ten are `i32`/`i16` and a positional tuple
    // would happily bind `spirit` into `base_armor` with no compile error and no DB error.
    let rows = sqlx::query(
        "SELECT level, class AS unitclass, basehealthexp0, basemana, basearmor, \
                basedamageexp0, basemeleeattackpower, baserangedattackpower, strength, intellect, \
                spirit, agility \
         FROM vanilla.creature_template_classlevelstats",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok((
                (row.try_get("level")?, row.try_get("unitclass")?),
                class_level_stats_from_row(&row)?,
            ))
        })
        .collect()
}

/// Reads one `creature_template_classlevelstats` row into [`ClassLevelStats`], by column NAME.
///
/// Shared by the bulk load and the single-row summon fetch so the two can never drift in which
/// columns they read — the shape this campaign keeps finding defects in.
fn class_level_stats_from_row(row: &sqlx::postgres::PgRow) -> Result<ClassLevelStats, sqlx::Error> {
    Ok(ClassLevelStats {
        base_health: row.try_get("basehealthexp0")?,
        base_mana: row.try_get("basemana")?,
        base_armor: row.try_get("basearmor")?,
        base_damage: row.try_get("basedamageexp0")?,
        base_melee_attack_power: row.try_get("basemeleeattackpower")?,
        base_ranged_attack_power: row.try_get("baserangedattackpower")?,
        strength: row.try_get("strength")?,
        intellect: row.try_get("intellect")?,
        spirit: row.try_get("spirit")?,
        agility: row.try_get("agility")?,
    })
}

/// Fetches the single class-level-stats row for one summon's `(level, class)`.
async fn fetch_class_level_stats(
    pool: &PgPool,
    level: i16,
    unit_class: i16,
) -> Result<Option<ClassLevelStats>, sqlx::Error> {
    // Runtime query, read by column NAME — see [`load_class_level_stats`].
    sqlx::query(
        "SELECT basehealthexp0, basemana, basearmor, \
                basedamageexp0, basemeleeattackpower, baserangedattackpower, strength, intellect, \
                spirit, agility \
         FROM vanilla.creature_template_classlevelstats \
         WHERE level = $1 AND class = $2",
    )
    .bind(level)
    .bind(unit_class)
    .fetch_optional(pool)
    .await?
    .map(|row| class_level_stats_from_row(&row))
    .transpose()
}

/// Derives the main-hand swing range from class-level stats: a band centred on `BaseDamage` and
/// widened by `DamageVariance`, plus the attack-power term, scaled by `DamageMultiplier`.
///
/// ```text
/// min = (BaseDamage·(1 - variance/2) + BaseMeleeAttackPower/14) · DamageMultiplier
/// max = (BaseDamage·(1 + variance/2) + BaseMeleeAttackPower/14) · DamageMultiplier
/// ```
///
/// The off-hand uses the same range (the swing path halves it). The per-rank damage rate
/// (`_GetDamageMod`) is the config default 1.0 here, so it is folded out.
///
/// # Why this does not transcribe the reference literally
///
/// `101a87e2a` ("[z2836] Rework CLS formulae") replaced the old
/// `BaseDamage·variance … ·1.5`, `·attackTime/1000` shape with the centred band above — and the
/// port must move with it, because `classic-db` shipped the re-derived `basedamageexp0`,
/// `DamageMultiplier` and `DamageVariance` values in the same wave. Reading new-formula columns
/// with the old formula is what made every creature swing roughly 30% too hard.
///
/// `SelectLevel` computes exactly these two expressions into `modifiedMainMinDmg` /
/// `modifiedMainMaxDmg` and never reads them (`docs/porting/UPSTREAM_BUGS.md` U7, a defect upstream
/// fixed elsewhere in `9c4fb5556`). It stores the bare band, `m_baseAP` and `m_damageMultiplier`
/// instead, and `Creature::UpdateDamagePhysical` applies `band × m_damageMultiplier +
/// GetTotalAttackPowerValue / 14` with an attack power of `m_baseAP × m_damageMultiplier` — which
/// folds to the expression above. This is the reference's behaviour, folded into the spawn band; the
/// live attack power's movement over its spawn value is added per swing
/// (`MapState::creature_swing_band`).
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1333-1350, :1462-1482)
/// → classic/src/game/Entities/StatSystem.cpp `Creature::UpdateDamagePhysical` (:761-767) /
/// `Creature::UpdateAttackPowerAndDamage` (:715)
pub(crate) fn class_level_melee_damage(
    stats: &ClassLevelStats,
    damage_multiplier: f32,
    damage_variance: f32,
) -> (f32, f32) {
    let ap_term = stats.base_melee_attack_power / 14.0;
    let half_spread = stats.base_damage * (damage_variance / 2.0);
    let min = (stats.base_damage - half_spread + ap_term) * damage_multiplier;
    let max = (stats.base_damage + half_spread + ap_term) * damage_multiplier;
    (min, max)
}

/// Resolves a creature's melee swing range and strength from its class-level stats, falling back
/// to the template's stored damage when no class row applies or the multipliers are negative —
/// the same branch `Creature::SelectLevel` takes. Returns `(min_damage, max_damage, strength)`.
/// upstream: `Creature::SelectLevel`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "creature strength is a small non-negative integer; SelectLevel truncates to uint32"
)]
pub(crate) fn resolve_creature_stats(
    class_stats: Option<ClassLevelStats>,
    stored_min: f32,
    stored_max: f32,
    damage_multiplier: f32,
    damage_variance: f32,
    armor_multiplier: f32,
    strength_multiplier: f32,
) -> (f32, f32, u32) {
    match class_stats {
        // upstream: SelectLevel uses class stats only when both multipliers are non-negative.
        Some(stats) if damage_multiplier >= 0.0 && armor_multiplier >= 0.0 => {
            let (min, max) = class_level_melee_damage(&stats, damage_multiplier, damage_variance);
            let strength = if strength_multiplier >= 0.0 {
                (stats.strength as f32 * strength_multiplier).max(0.0) as u32
            } else {
                0
            };
            (min, max, strength)
        }
        _ => (stored_min, stored_max, 0),
    }
}

/// A creature's base melee attack power, `m_baseAP × m_damageMultiplier`: the class-level
/// `BaseMeleeAttackPower` on the same class path [`resolve_creature_stats`] takes (both damage and
/// armor multipliers non-negative), times the template `DamageMultiplier` and the rank damage
/// rate — upstream's `damageMulti = DamageMultiplier * _GetDamageMod(rank)`. Off that path
/// `meleeAttackPwr` stays `0`. A player pet takes rank 0, as everywhere in `SelectLevel`.
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (`meleeAttackPwr =
/// cCLS->BaseMeleeAttackPower`, `m_baseAP`, `m_damageMultiplier = damageMulti`)
pub(crate) fn resolve_creature_base_attack_power(
    class_stats: Option<ClassLevelStats>,
    damage_multiplier: f32,
    armor_multiplier: f32,
    rates: &crate::config::CreatureRates,
    rank: u8,
    is_pet: bool,
) -> f32 {
    match class_stats {
        Some(stats) if damage_multiplier >= 0.0 && armor_multiplier >= 0.0 => {
            let rank = if is_pet { 0 } else { rank };
            stats.base_melee_attack_power * damage_multiplier * rates.damage.for_rank(rank)
        }
        _ => 0.0,
    }
}

/// A creature's ranged shot band and base ranged attack power, `(min, max, base_rap)` — the ranged
/// twin of [`resolve_creature_stats`] + [`resolve_creature_base_attack_power`] +
/// [`apply_creature_rank_rates`], on the same class-level path and the same fallback:
///
/// ```text
/// min = (BaseDamage·(1 - variance/2) + BaseRangedAttackPower/14) · DamageMultiplier · rank rate
/// max = (BaseDamage·(1 + variance/2) + BaseRangedAttackPower/14) · DamageMultiplier · rank rate
/// base_rap = BaseRangedAttackPower · DamageMultiplier · rank rate
/// ```
///
/// Upstream builds exactly these `modifiedMinRangedDmg`/`modifiedMaxRangedDmg` and then drops them,
/// as it does the melee pair, but `UpdateDamagePhysical(RANGED_ATTACK)` over `m_baseRAP ×
/// m_damageMultiplier` folds to the same figures — see [`class_level_melee_damage`] and
/// `docs/porting/UPSTREAM_BUGS.md` U7. Off the class-level path the template's stored
/// `MinRangedDmg`/`MaxRangedDmg` stand (rank-scaled), with no base ranged attack power, exactly as
/// the melee fallback keeps `MinMeleeDmg`/`MaxMeleeDmg`.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1341-1355,
/// :1399-1404, :1466-1471)
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the SelectLevel input set"
)]
pub(crate) fn resolve_creature_ranged(
    class_stats: Option<ClassLevelStats>,
    stored_min: f32,
    stored_max: f32,
    damage_multiplier: f32,
    damage_variance: f32,
    armor_multiplier: f32,
    rates: &crate::config::CreatureRates,
    rank: u8,
    is_pet: bool,
) -> (f32, f32, f32) {
    let rank = if is_pet { 0 } else { rank };
    let rate = rates.damage.for_rank(rank);
    match class_stats {
        Some(stats) if damage_multiplier >= 0.0 && armor_multiplier >= 0.0 => {
            let rap_term = stats.base_ranged_attack_power / 14.0;
            let half_spread = stats.base_damage * (damage_variance / 2.0);
            let multiplier = damage_multiplier * rate;
            (
                (stats.base_damage - half_spread + rap_term) * multiplier,
                (stats.base_damage + half_spread + rap_term) * multiplier,
                stats.base_ranged_attack_power * multiplier,
            )
        }
        _ => (stored_min * rate, stored_max * rate, 0.0),
    }
}

/// A creature's intellect, spirit and agility create stats — the two inputs of the in-combat mana
/// regen arm, and the agility twice of which is armor (`Creature::UpdateArmor`).
///
/// Deliberately NOT folded into [`resolve_creature_stats`]: upstream assigns the attributes inside
/// `SelectLevel`'s `if (cCLS)` block but OUTSIDE the `damage`/`armor` multiplier fallback gate that
/// function reproduces for strength, so a template with a negative damage or armor multiplier still
/// gets its attributes.
///
/// `f32`, not `u32` like strength: upstream keeps them float from `SetCreateStat` all the way into
/// `sqrt()`, and never truncates.
///
/// **`IntellectMultiplier`/`SpiritMultiplier`/`AgilityMultiplier` are deliberately not read.**
/// (Measured 2026-10-21: every row carries `1` for `AgilityMultiplier` too.) Upstream scales by them
/// (`cinfo->IntellectMultiplier >= 0` guarded, like strength's), but measured 2026-08-04 **all
/// 10,384 `creature_template` rows carry exactly `1` for both** — min equals max — so threading two
/// more columns through the 65-to-76-column spawn queries and the spawn context would be dead code
/// on this data. Recorded here rather than silently omitted; if a future dataset carries a real
/// multiplier this is where it goes, guarded `>= 0.0` exactly as strength's is.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1398-1402, :1514-1515)
#[expect(
    clippy::cast_precision_loss,
    reason = "creature attributes are small non-negative integers"
)]
pub(crate) fn resolve_creature_attributes(class_stats: Option<ClassLevelStats>) -> (f32, f32, f32) {
    class_stats.map_or((0.0, 0.0, 0.0), |stats| {
        (
            stats.intellect as f32,
            stats.spirit as f32,
            stats.agility as f32,
        )
    })
}

/// Whether `Creature::SelectLevel` took the class-level damage path (`usedDamageMulti`): a class
/// row applies and neither the damage nor the armor multiplier is negative. On it the off hand's
/// base swing is the main hand's ("Unitmod handles 50%"); off it the template's stored swing is
/// halved for the off hand, and the off-hand modifier halves it again.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1334-1342,
/// :1395-1398 — `offMinDmg = mainMinDmg` / `offMinDmg = cinfo->MinMeleeDmg * damageMulti / 2.0f`)
pub(crate) fn uses_class_level_damage(
    class_stats: Option<ClassLevelStats>,
    damage_multiplier: f32,
    armor_multiplier: f32,
) -> bool {
    class_stats.is_some() && damage_multiplier >= 0.0 && armor_multiplier >= 0.0
}

/// The `creature_template` inputs `Pet::InitStatsForLevel`'s `SUMMON_PET` branch reads which a loaded
/// [`Creature`] does not keep, plus the pet's `pet_levelstats.str`. Gathered at load, where the
/// template row is in hand.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::InitStatsForLevel` (the `SUMMON_PET` case)
#[derive(Debug, Clone, Copy)]
pub(crate) struct SummonPetSwing {
    /// `creature_template.entry` — the imp's `416` picks a different attack-power formula.
    pub entry: u32,
    /// The level the pet is being scaled to (`petlevel`).
    pub level: u8,
    /// `MeleeBaseAttackTime`.
    pub attack_time_ms: u32,
    /// `DamageMultiplier`.
    pub damage_multiplier: f32,
    /// `DamageVariance`.
    pub damage_variance: f32,
    /// `MinMeleeDmg` — read only by the missing-class-row fallback.
    pub min_melee_damage: f32,
    /// `MaxMeleeDmg` — read only by the missing-class-row fallback.
    pub max_melee_damage: f32,
    /// `MinLevel` — read only by the missing-class-row fallback.
    pub min_level: i16,
    /// `MaxLevel` — read only by the missing-class-row fallback.
    pub max_level: i16,
    /// `pet_levelstats.str` for this (entry, level) — the pet's create strength, which drives its
    /// attack power. `0` when the pet has no level row.
    pub strength: u32,
}

/// A warlock-style minion's melee swing: `Pet::InitStatsForLevel`'s `SUMMON_PET` weapon damage with
/// `Pet::UpdateAttackPowerAndDamage`'s strength-derived attack power folded in.
///
/// This is deliberately NOT [`class_level_melee_damage`]. Upstream's pet formula is
/// `(BaseDamage·DamageVariance + (BaseMeleeAttackPower/14)·(attackTime/1000))·DamageMultiplier`
/// with `max = min·1.5`, where `Creature::SelectLevel`'s is
/// `((BaseDamage·DamageVariance) + BaseMeleeAttackPower/14)·(attackTime/1000)·DamageMultiplier`
/// with the `1.5` on the variance term instead: the attack-time factor applies to the attack-power
/// term ONLY, and the max comes off the min. Without a class-level row upstream derives the swing
/// from the template's stored melee damage per level instead.
///
/// The attack power is `STR − 10` for the imp (entry 416) and `2·STR − 20` for every other pet,
/// clamped at 0 (`GetTotalAttackPowerValue` returns 0 for a negative attack power) and folded into
/// the swing as `AP/14 × attackTime/1000`.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::InitStatsForLevel` (:1305-1330) +
/// classic/src/game/Entities/StatSystem.cpp `Pet::UpdateAttackPowerAndDamage` (:903-940) and
/// `Creature::UpdateDamagePhysical` (:746-776)
#[expect(
    clippy::cast_precision_loss,
    reason = "small template integers widened exactly as the reference does"
)]
pub(crate) fn summon_pet_melee_damage(
    class_stats: Option<ClassLevelStats>,
    input: &SummonPetSwing,
) -> (f32, f32) {
    /// The imp's `creature_template` entry — the one pet with a halved attack-power formula.
    /// upstream: `Pet::UpdateAttackPowerAndDamage`'s `if (GetEntry() == 416)`.
    const IMP_ENTRY: u32 = 416;
    let seconds = input.attack_time_ms as f32 / 1000.0;
    let pet_level = f32::from(u16::from(input.level));
    let weapon_min = if let Some(stats) = class_stats {
        (stats.base_damage * input.damage_variance
            + (stats.base_melee_attack_power / 14.0) * seconds)
            * input.damage_multiplier
    } else {
        // `dMinLevel = MinMeleeDmg / MinLevel; dMaxLevel = MaxMeleeDmg / MaxLevel;`
        // `mDmg = (dMaxLevel - ((dMaxLevel - dMinLevel) / 2)) * petlevel;` then `mDmg - mDmg/4`.
        let d_min_level = input.min_melee_damage / f32::from(input.min_level);
        let d_max_level = input.max_melee_damage / f32::from(input.max_level);
        let m_dmg = (d_max_level - ((d_max_level - d_min_level) / 2.0)) * pet_level;
        m_dmg - m_dmg / 4.0
    };
    let strength = f32::from(u16::try_from(input.strength).unwrap_or(u16::MAX));
    let attack_power = if input.entry == IMP_ENTRY {
        strength - 10.0
    } else {
        2.0 * strength - 20.0
    };
    let ap_damage = attack_power.max(0.0) / 14.0 * seconds;
    (weapon_min + ap_damage, weapon_min * 1.5 + ap_damage)
}

/// Resolves a summon's spawn level: either the rolled template level (`scaling.owner_level ==
/// None`), the owner's level clamped into `[minlevel, maxlevel]` (`clamp_to_band`, for
/// guardians/wild summons), or the owner's level taken directly (pets/totems).
/// upstream: the per-handler level choice in the `Spell::EffectSummon*` family.
pub(crate) fn resolve_summon_level(
    min_level: i16,
    max_level: i16,
    scaling: SummonScaling,
    rng: &mut dyn rand::RngCore,
) -> i16 {
    match scaling.owner_level {
        Some(owner_level) => {
            let owner = i16::from(owner_level);
            if scaling.clamp_to_band {
                match scaling.wild_band_bonus {
                    Some(_) if owner >= max_level => max_level,
                    Some(_) if owner <= min_level => min_level,
                    Some(bonus) => owner + i16::from(bonus),
                    None => owner.min(max_level).max(min_level),
                }
            } else {
                owner
            }
        }
        None => select_creature_level(min_level, max_level, rng),
    }
}

/// Rolls a creature's spawn level: the template minimum when it equals the maximum, otherwise a
/// uniform draw across `[minlevel, maxlevel]` (inclusive).
/// upstream: `Creature::SelectLevel` — `level = minlevel == maxlevel ? minlevel : urand(minlevel, maxlevel)`.
pub(crate) fn select_creature_level(
    min_level: i16,
    max_level: i16,
    rng: &mut dyn rand::RngCore,
) -> i16 {
    let (lo, hi) = if min_level <= max_level {
        (min_level, max_level)
    } else {
        // Mirror urand's tolerance for swapped bounds rather than panicking on bad data.
        (max_level, min_level)
    };
    if lo == hi {
        lo
    } else {
        rng.random_range(lo..=hi)
    }
}

/// Resolves a creature's max health, mana, and armor, mirroring the coupled control flow of
/// `Creature::SelectLevel` + `Creature::UpdateMaxHealth`:
///
/// * When a class-level row exists and `ArmorMultiplier >= 0`, the class path is taken:
///   `health = round(max(BaseHealth, 1) · HealthMultiplier)`, `mana = round(BaseMana · PowerMultiplier)`,
///   `armor = round(BaseArmor · ArmorMultiplier)`. `HealthMultiplier`/`PowerMultiplier` only scale
///   when `> 0` (a `0` multiplier leaves the value unscaled, as in the C++ `> 0` gate); a negative
///   `HealthMultiplier`/`PowerMultiplier` leaves health/mana at the old-style value.
/// * Otherwise (no class row, or `ArmorMultiplier < 0` — the `armor == -1.f` sentinel) the whole
///   block falls back to the legacy `minlevelhealth`/`minlevelmana`/`armor` template columns.
///
/// The per-rank `_GetHealthMod` rate is NOT applied here — every caller runs
/// [`apply_creature_rank_rates`] on the result, which is the one place `Rate.Creature.<rank>.HP`
/// lands. Splitting it out is what let two of the three construction paths skip it silently.
/// Returns `(health, mana, armor)`. `health` is floored to 1, mirroring `if (health < 1) health = 1`.
/// upstream: `Creature::SelectLevel`, `Creature::UpdateMaxHealth`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "creature vitals are small non-negative integers; SelectLevel rounds to uint32"
)]
pub(crate) fn resolve_creature_vitals(
    class_stats: Option<ClassLevelStats>,
    stored_health: u32,
    stored_mana: u32,
    stored_armor: u32,
    health_multiplier: f32,
    power_multiplier: f32,
    armor_multiplier: f32,
) -> (u32, u32, u32) {
    match class_stats {
        // The class path runs only when `ArmorMultiplier >= 0` — the same `armor == -1.f` sentinel
        // that, in the C++, gates whether the legacy health/mana/armor block runs at all.
        Some(stats) if armor_multiplier >= 0.0 => {
            // health: `BaseHealth` (rank mod 1.0) floored to 1, then scaled by `HealthMultiplier`
            // when positive (UpdateMaxHealth's `m_healthMultiplier`), then rounded and floored to 1.
            let base_health = (stats.base_health as f32).max(1.0);
            let health_scaled = if health_multiplier > 0.0 {
                base_health * health_multiplier
            } else {
                base_health
            };
            let health = (health_scaled.round().max(1.0)) as u32;

            // mana: `BaseMana`, scaled by `PowerMultiplier` (TOTAL_PCT) when positive.
            let base_mana = (stats.base_mana as f32).max(0.0);
            let mana_scaled = if power_multiplier > 0.0 {
                base_mana * power_multiplier
            } else {
                base_mana
            };
            let mana = mana_scaled.round().max(0.0) as u32;

            // armor: `round(BaseArmor · ArmorMultiplier)`.
            let armor = ((stats.base_armor as f32) * armor_multiplier)
                .round()
                .max(0.0) as u32;

            (health, mana, armor)
        }
        // No class row / negative ArmorMultiplier → legacy template columns.
        _ => (stored_health.max(1), stored_mana, stored_armor),
    }
}

/// Applies the `Rate.Creature.<rank>.{HP,Damage}` config multipliers to one creature's vitals and
/// melee swing.
///
/// Upstream does both inside `Creature::SelectLevel`, which is the ONE routine every construction
/// path funnels through: `float damageMod = _GetDamageMod(rank)` folded into `damageMulti`
/// (`Creature.cpp:1352`) and `health *= _GetHealthMod(rank)` with a floor of 1 (`:1451`). Every
/// damage arm — the class-stats arm and the legacy `MinMeleeDmg * damageMulti` fallback alike — is
/// exactly linear in `damageMod`, so scaling the resolved swing afterwards is algebraically the
/// same value.
///
/// **`is_pet` is not decoration:** `SelectLevel` opens with
/// `uint32 rank = IsPet() ? 0 : cinfo->Rank` (`:1315`), so a pet takes the *normal* rate whatever
/// its template's rank says. A player pet's swing is rebuilt by `Pet::InitStatsForLevel` after this
/// and is not `SelectLevel`'s number at all, which is why the caller applies this to the
/// `SelectLevel` values and lets the pet rebuild overwrite them.
///
/// upstream: classic/src/game/Entities/Creature.cpp [`Creature::SelectLevel`] (:1309-1451)
pub(crate) fn apply_creature_rank_rates(
    rates: &crate::config::CreatureRates,
    rank: u8,
    is_pet: bool,
    health: u32,
    min_damage: f32,
    max_damage: f32,
) -> (u32, f32, f32) {
    let rank = if is_pet { 0 } else { rank };
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "health scales by a small per-rank config rate; SelectLevel floors it to 1"
    )]
    let health = ((health as f32) * rates.hp.for_rank(rank)).max(1.0) as u32;
    let damage_rate = rates.damage.for_rank(rank);
    (health, min_damage * damage_rate, max_damage * damage_rate)
}

/// The world state a summon's template load reads: the content pool, `Map.dbc` for the level cap,
/// and the `Rate.Creature.*` multipliers `Creature::SelectLevel` applies. Grouped because all three
/// are environment rather than request, and because the loaders take five request parameters
/// already.
#[derive(Clone, Copy)]
pub struct SummonContext<'a> {
    /// The content pool the template is read from.
    pub pool: &'a PgPool,
    /// `Map.dbc`, for the summon level clamp. `None` outside a map task.
    pub dbc: Option<&'a Dbc>,
    /// `Rate.Creature.<rank>.{HP,Damage}` — see [`apply_creature_rank_rates`].
    pub rates: &'a crate::config::CreatureRates,
}

/// How a temporary summon's level and health are chosen, mirroring the divergent C++ summon
/// handlers (`EffectSummonGuardian` / `EffectSummonTotem` / `EffectSummon{,Wild}` /
/// `EffectSummonPet`).
///
/// upstream: the level/health logic inside the `Spell::EffectSummon*` family.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SummonScaling {
    /// The owner's level. `None` keeps the template's rolled level (`Creature::SelectLevel`),
    /// the engine default for unscaled spawns.
    pub owner_level: Option<u8>,
    /// Whether `owner_level` is clamped into the template's `[minlevel, maxlevel]` band before
    /// use. Guardians and wild summons clamp (`max(min(level, MaxLevel), MinLevel)`); pets and
    /// totems take the caster level directly. upstream: the per-handler clamp difference.
    pub clamp_to_band: bool,
    /// `EffectSummonWild`'s band rule in place of the plain clamp, with the level bonus a
    /// non-player summoner adds: the summoner's OWN level is tested against the band (`>=
    /// MaxLevel` → `MaxLevel`, `<= MinLevel` → `MinLevel`, tested in that order), and only a
    /// summoner inside it takes `owner_level + bonus`, unclamped. `None` keeps the guardian clamp.
    /// Read only with `clamp_to_band`. upstream: classic/src/game/Spells/SpellEffects.cpp
    /// `Spell::EffectSummonWild` (:2732-2754)
    pub wild_band_bonus: Option<u8>,
    /// An explicit max-health override (the totem's effect base points). `None` keeps the
    /// level-derived health. upstream: `EffectSummonTotem`'s `if (damage) SetMaxHealth(damage)`.
    pub health_override: Option<u32>,
}

/// One pet's base stats at a given level (`pet_levelstats`). A warlock summon reads its own
/// creature-entry row; a hunter pet reads the shared `creature_entry = 1` curve.
/// upstream: `PetLevelInfo` (`ObjectMgr::GetPetLevelInfo`).
#[derive(Debug, Clone, Copy)]
pub struct PetLevelStats {
    /// Base health before the stamina bonus (`pet_levelstats.hp`).
    pub health: u32,
    /// Base mana before the intellect bonus (`pet_levelstats.mana`); ignored for hunter pets.
    pub mana: u32,
    /// Base armor (`pet_levelstats.armor`).
    pub armor: u32,
    /// Strength (`pet_levelstats.str`) — feeds the pet's attack power.
    pub strength: u32,
    /// Stamina (`pet_levelstats.sta`) — feeds the health bonus.
    pub stamina: u32,
    /// Intellect (`pet_levelstats.inte`) — feeds the mana bonus.
    pub intellect: u32,
    /// Agility (`pet_levelstats.agi`).
    pub agility: u32,
    /// Spirit (`pet_levelstats.spi`) — feeds the pet's health and mana regeneration.
    pub spirit: u32,
}

/// `pet_levelstats`: the per-(entry, level) base stats a player's pet scales from, instead of the
/// generic `creature_template_classlevelstats`, plus the per-level XP curve a hunter pet levels on.
/// upstream: `ObjectMgr::mPetInfoMap` + `ObjectMgr::GetXPForPetLevel`.
#[derive(Default)]
pub struct PetLevelStatsStore {
    stats: HashMap<(u32, u8), PetLevelStats>,
    /// `xp_for_level[lvl]` = the XP a *player* needs to go from `lvl` to `lvl + 1` (a pet needs a
    /// quarter of it). Indexed by level; `0` past the cap.
    xp_for_level: Vec<u32>,
}

impl PetLevelStatsStore {
    /// Loads every `pet_levelstats` row and the player XP-per-level curve.
    ///
    /// # Errors
    /// Returns the `sqlx` error if a query fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        // Runtime query, read by column NAME (see `load_class_level_stats`): widening the SELECT
        // needs no `.sqlx` churn, and every column here is an `i16`/`i32` a positional tuple could
        // silently cross-bind.
        let rows = sqlx::query(
            "SELECT creature_entry, level, hp, mana, armor, str, agi, sta, inte, spi \
             FROM vanilla.pet_levelstats",
        )
        .fetch_all(pool)
        .await?;
        let mut stats = HashMap::with_capacity(rows.len());
        for row in rows {
            let int = |column: &str| -> Result<i64, sqlx::Error> {
                row.try_get::<i32, _>(column)
                    .map(i64::from)
                    .or_else(|_| row.try_get::<i16, _>(column).map(i64::from))
                    .or_else(|_| row.try_get::<i64, _>(column))
            };
            let Ok(entry) = u32::try_from(int("creature_entry")?) else {
                continue;
            };
            let Ok(level) = u8::try_from(int("level")?) else {
                continue;
            };
            stats.insert(
                (entry, level),
                PetLevelStats {
                    health: u32::try_from(int("hp")?).unwrap_or(1),
                    mana: u32::try_from(int("mana")?).unwrap_or(0),
                    armor: u32::try_from(int("armor")?).unwrap_or(0),
                    strength: u32::try_from(int("str")?).unwrap_or(0),
                    stamina: u32::try_from(int("sta")?).unwrap_or(0),
                    intellect: u32::try_from(int("inte")?).unwrap_or(0),
                    agility: u32::try_from(int("agi")?).unwrap_or(0),
                    spirit: u32::try_from(int("spi")?).unwrap_or(0),
                },
            );
        }
        let xp_rows =
            sqlx::query!("SELECT lvl, xp_for_next_level FROM vanilla.player_xp_for_level")
                .fetch_all(pool)
                .await?;
        let max_lvl = xp_rows
            .iter()
            .filter_map(|r| usize::try_from(r.lvl).ok())
            .max();
        let mut xp_for_level = vec![0u32; max_lvl.map_or(0, |m| m + 1)];
        for row in xp_rows {
            if let Ok(lvl) = usize::try_from(row.lvl)
                && let Some(slot) = xp_for_level.get_mut(lvl)
            {
                *slot = u32::try_from(row.xp_for_next_level).unwrap_or(0);
            }
        }
        Ok(Self {
            stats,
            xp_for_level,
        })
    }

    /// Builds a store from an explicit stat map and player XP curve — the seam a test fills where
    /// production uses the DB-backed [`load`](Self::load). `xp_for_level` is indexed by level, the
    /// same shape `load` builds.
    #[must_use]
    pub fn from_parts(stats: HashMap<(u32, u8), PetLevelStats>, xp_for_level: Vec<u32>) -> Self {
        Self {
            stats,
            xp_for_level,
        }
    }

    /// The stats for a pet `entry` at `level` (`1` for hunter pets).
    #[must_use]
    pub fn get(&self, entry: u32, level: u8) -> Option<PetLevelStats> {
        self.stats.get(&(entry, level)).copied()
    }

    /// The owner XP a hunter pet must earn before its next loyalty rank may be reached: 5% of the
    /// XP bar the owner is filling. `next_level_xp` is the owner's own bar, i.e.
    /// `GetXPForLevel(ownerLevel)`.
    ///
    /// A **max-level** owner is charged against the PREVIOUS level's row instead. That arm is not a
    /// rounding nicety: upstream sizes `mPlayerXPperLevel` to `MAX_PLAYER_LEVEL` and drops every
    /// `player_xp_for_level` row at or past the cap, so `GetXPForLevel(maxLevel)` reads out of range
    /// and returns `0` — charging the cap's own row would make every rank-up of a capped owner's pet
    /// free. Measured on the live curve: a level-60 owner is charged `209800 × 5 / 100 = 10490`
    /// (row 59), not `217400 × 5 / 100 = 10870` (row 60).
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::SetRequiredXpForNextLoyaltyLevel`
    #[must_use]
    pub fn loyalty_xp_requirement(
        &self,
        owner_level: u8,
        next_level_xp: u32,
        max_player_level: u8,
    ) -> u32 {
        let bar = if owner_level < max_player_level {
            next_level_xp
        } else {
            self.xp_for_level
                .get(usize::from(owner_level.saturating_sub(1)))
                .copied()
                .unwrap_or(0)
        };
        bar.saturating_mul(5) / 100
    }

    /// The XP a hunter pet needs to advance from `level` (a quarter of the player figure), `0` past
    /// the cap. upstream: `ObjectMgr::GetXPForPetLevel` = `GetXPForLevel(level) / 4`.
    #[must_use]
    pub fn xp_for_pet_level(&self, level: u8) -> u32 {
        self.xp_for_level
            .get(usize::from(level))
            .copied()
            .unwrap_or(0)
            / 4
    }

    /// Number of loaded stat rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.stats.len()
    }

    /// Whether the stat store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stats.is_empty()
    }
}

/// Re-scales an already-loaded pet creature from its `pet_levelstats` row, replacing the generic
/// creature-template scaling for a warlock summon or hunter pet. Health, mana, armor and strength
/// come straight from the pet table (hunter pets use focus, so mana is forced to 0). A hunter pet's
/// swing is rebuilt from its attack time and level and then given the strength-derived attack
/// power; a warlock minion keeps the creature class-level swing (see `entities__Pet#F10` — folding
/// its attack power in needs the class-level row at the call site).
///
/// The stamina/intellect columns deliberately do **not** add anything here. `Pet::UpdateMaxHealth`
/// adds `max((stamina - 20) * 10, 0) + min(20, stamina)` where `stamina = GetStat(STA) -
/// GetCreateStat(STA)`, and `Unit::GetTotalStatValue` is `m_auraModifiersGroup[BASE_VALUE] +
/// GetCreateStat(stat)` — so with no stat auras that delta is zero and the pet's max health is
/// exactly `pet_levelstats.hp`. `Pet::UpdateMaxPower` is the same shape (`max((0 - 20) * 15 + 20,
/// 0) == 0`), leaving max mana at `pet_levelstats.mana`. The bonus belongs to a later recompute fed
/// the *delta above* the create stat, once pet stat auras exist.
///
/// upstream: `Pet::InitStatsForLevel` + `Pet::UpdateMaxHealth`/`Pet::UpdateMaxPower`.
pub fn apply_pet_scaling(creature: &mut Creature, hunter: bool, stats: PetLevelStats) {
    // max health = SetCreateHealth(pInfo->health), floored at 1 ("a pet cannot not have health").
    let max_health = stats.health.max(1);
    creature.max_health = max_health;
    creature.health = max_health;
    // max mana = SetCreateMana(pInfo->mana); a hunter pet's power is focus, so it keeps none.
    let max_mana = if hunter { 0 } else { stats.mana };
    creature.mana = max_mana;
    creature.max_mana = max_mana;
    creature.armor = stats.armor;
    creature.strength = stats.strength;
    // Every create stat comes from the pet row — intellect and spirit drive the pet's mana and
    // health regeneration. upstream: `Pet::InitStatsForLevel`'s
    // `SetCreateStat(Stats(i), float(pInfo->stats[i]))` loop.
    #[expect(
        clippy::cast_precision_loss,
        reason = "pet_levelstats columns are small non-negative integers"
    )]
    {
        creature.intellect = stats.intellect as f32;
        creature.spirit = stats.spirit as f32;
        creature.agility = stats.agility as f32;
    }
    if hunter {
        // A tamed beast's swing comes from its attack time and level, not the class-level table:
        // `mDmg = (attackTime × petlevel) / 2000` (integer), min `mDmg − mDmg/4`, max `× 1.5`.
        // upstream: `Pet::InitStatsForLevel`'s HUNTER_PET branch.
        let m_dmg = creature
            .attack_time_ms
            .saturating_mul(u32::from(creature.level))
            / 2_000;
        let min = f32::from(u16::try_from(m_dmg).unwrap_or(u16::MAX)) * 0.75;
        creature.min_damage = min;
        creature.max_damage = min * 1.5;
        // Attack power `2 × STR − 20`, floored at 0, folded into the swing at `AP/14` per second of
        // attack time. upstream: `Pet::UpdateAttackPowerAndDamage` + `Creature::UpdateDamagePhysical`
        // (`GetTotalAttackPowerValue` returns 0 for a negative attack power).
        let strength = f32::from(u16::try_from(stats.strength).unwrap_or(u16::MAX));
        let attack_power = (2.0 * strength - 20.0).max(0.0);
        let seconds =
            f32::from(u16::try_from(creature.attack_time_ms).unwrap_or(u16::MAX)) / 1000.0;
        let ap_damage = attack_power / 14.0 * seconds;
        creature.min_damage += ap_damage;
        creature.max_damage += ap_damage;
    }
}

/// One creature display model's gender pairing + physical dimensions. upstream: `CreatureModelInfo`.
#[derive(Debug, Clone, Copy)]
pub struct CreatureModelInfo {
    /// The opposite-gender model id, or `0` if the model has no gender pair. upstream:
    /// `modelid_other_gender`.
    pub other_gender: u32,
    /// Model bounding radius. upstream: `bounding_radius`.
    pub bounding_radius: f32,
    /// Melee reach. upstream: `combat_reach`.
    pub combat_reach: f32,
    /// The model's gender (0 male, 1 female, 2 none). upstream: `gender`.
    pub gender: u8,
}

impl Default for CreatureModelInfo {
    fn default() -> Self {
        // The fallback dimensions a creature uses when its model has no `creature_model_info` row.
        Self {
            other_gender: 0,
            bounding_radius: 0.389,
            combat_reach: 1.5,
            gender: 0,
        }
    }
}

/// A `creature_model_info.gender` column as a model gender: anything past `GENDER_NONE` is male,
/// the value the loader corrects an invalid row to.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadCreatureModelInfo`
/// (`if (minfo->gender >= MAX_GENDER) … gender = GENDER_MALE`)
fn model_gender(column: i16) -> u8 {
    /// `MAX_GENDER` (male, female, none). upstream: SharedDefines.h.
    const MAX_GENDER: i16 = 3;
    if (0..MAX_GENDER).contains(&column) {
        u8::try_from(column).unwrap_or(0)
    } else {
        0
    }
}

/// The scale a creature spawns at: its `creature_template.scale`, or — when that is 0 — the model's
/// intrinsic `CreatureDisplayInfo.dbc` scale for `display_id`, falling back to 1.0 when no DBC is
/// available. Baked in at load like the reference (rather than resolved on every wire send), so a
/// stored 0 never reaches the client as an invisible zero-size model. upstream:
/// `ObjectMgr::LoadCreatureTemplates`' `if (cInfo->Scale <= 0) cInfo->Scale = displayScaleEntry->scale`.
pub(crate) fn resolve_creature_scale(row_scale: f32, display_id: u32, dbc: Option<&Dbc>) -> f32 {
    if row_scale > 0.0 {
        row_scale
    } else {
        dbc.map_or(1.0, |dbc| dbc.display_scale(display_id))
    }
}

/// Rolls a creature's display id from up to four template models weighted by their probabilities,
/// falling back to the first non-zero model. upstream: `Creature::ChooseDisplayId`.
#[must_use]
pub fn choose_display_id(models: [(u32, u32); 4], rng: &mut impl rand::Rng) -> u32 {
    let first = models
        .iter()
        .map(|&(id, _)| id)
        .find(|&id| id != 0)
        .unwrap_or(0);
    let total: u32 = models
        .iter()
        .filter(|(id, _)| *id != 0)
        .map(|&(_, p)| p)
        .sum();
    if total == 0 {
        return first;
    }
    let mut roll = rng.random_range(0..total);
    for (id, prob) in models {
        if id != 0 {
            if roll < prob {
                return id;
            }
            roll -= prob;
        }
    }
    first
}

/// Applies the 50% random-gender swap to a rolled display id and yields the bounding radius,
/// combat reach and gender **of whichever model won** (defaults when the model has no
/// `creature_model_info`).
///
/// `other` is the `creature_model_info` row of `info.other_gender`, which the caller can always
/// resolve up front because the paired id is known before the coin is flipped. It has to be the
/// swapped model's OWN row: upstream returns `minfo_tmp`, not `minfo`, so a gender-swapped creature
/// takes the swapped model's dimensions. Live, 1,379 of the 2,516 paired rows differ, by up to 5.0
/// yards of combat reach — melee range, not decoration.
///
/// When the paired row is MISSING, upstream logs and `return minfo` — the whole base row, so the
/// **display id reverts too**. Swapping the id while keeping the base dimensions would be a third
/// behaviour belonging to neither side.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetCreatureModelRandomGender`
/// (:1613-1631)
#[must_use]
pub fn resolve_creature_model(
    display_id: u32,
    info: Option<CreatureModelInfo>,
    other: Option<CreatureModelInfo>,
    rng: &mut impl rand::Rng,
) -> (u32, f32, f32, u8) {
    let info = info.unwrap_or_default();
    // The `other.is_some()` arm is upstream's `return minfo_tmp`; falling through when the paired
    // row is missing is its `sLog.outErrorDb(...); return minfo;` — not fatal, use the previous one.
    if info.other_gender != 0
        && rng.random_bool(0.5)
        && let Some(other) = other
    {
        return (
            info.other_gender,
            other.bounding_radius,
            other.combat_reach,
            other.gender,
        );
    }
    (
        display_id,
        info.bounding_radius,
        info.combat_reach,
        info.gender,
    )
}

/// The paired opposite-gender `creature_model_info` row from an already-loaded map — the bulk-load
/// counterpart of [`paired_gender_model`].
#[must_use]
pub fn paired_model<S: std::hash::BuildHasher>(
    model_infos: &HashMap<u32, CreatureModelInfo, S>,
    info: Option<CreatureModelInfo>,
) -> Option<CreatureModelInfo> {
    let info = info?;
    (info.other_gender != 0)
        .then(|| model_infos.get(&info.other_gender).copied())
        .flatten()
}

/// The `creature_model_info` row of `info`'s paired opposite-gender model, or `None` when the model
/// has no pair. Lets a single-row (async) caller hand [`resolve_creature_model`] both rows, since
/// the paired id is fixed before the gender coin is flipped.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn paired_gender_model(
    pool: &PgPool,
    info: Option<CreatureModelInfo>,
) -> Result<Option<CreatureModelInfo>, LoadError> {
    match info {
        Some(info) if info.other_gender != 0 => {
            fetch_creature_model_info(pool, info.other_gender).await
        }
        _ => Ok(None),
    }
}

/// Looks up one display id's `creature_model_info`. upstream: `ObjectMgr::GetCreatureModelInfo`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn fetch_creature_model_info(
    pool: &PgPool,
    display_id: u32,
) -> Result<Option<CreatureModelInfo>, LoadError> {
    let row = sqlx::query!(
        "SELECT modelid_other_gender, bounding_radius, combat_reach, gender
           FROM vanilla.creature_model_info WHERE modelid = $1",
        i32::try_from(display_id).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| CreatureModelInfo {
        other_gender: u32::try_from(r.modelid_other_gender).unwrap_or(0),
        bounding_radius: r.bounding_radius,
        combat_reach: r.combat_reach,
        gender: model_gender(r.gender),
    }))
}

/// Loads every `creature_model_info` row, keyed by display id, so a bulk creature load can roll +
/// gender-swap models without a query per spawn. upstream: `ObjectMgr::LoadCreatureModelInfo`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_creature_model_infos(
    pool: &PgPool,
) -> Result<HashMap<u32, CreatureModelInfo>, LoadError> {
    let rows = sqlx::query!(
        "SELECT modelid, modelid_other_gender, bounding_radius, combat_reach, gender
           FROM vanilla.creature_model_info"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let id = u32::try_from(r.modelid).ok()?;
            Some((
                id,
                CreatureModelInfo {
                    other_gender: u32::try_from(r.modelid_other_gender).unwrap_or(0),
                    bounding_radius: r.bounding_radius,
                    combat_reach: r.combat_reach,
                    gender: model_gender(r.gender),
                },
            ))
        })
        .collect())
}

/// A `creature_conditional_spawn` row: a spawn point whose creature entry is chosen by the
/// dungeon's controlling team rather than fixed in the `creature` row (whose `id` is `0`). Either
/// faction entry may be `0`, meaning "no spawn for that team" (a one-faction-only conditional
/// spawn). upstream: `CreatureConditionalSpawn` (`classic/src/game/Entities/Creature.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConditionalSpawn {
    /// The creature entry used when the controlling team is the Alliance (`0` = no Alliance spawn).
    pub entry_alliance: u32,
    /// The creature entry used when the controlling team is the Horde (`0` = no Horde spawn).
    pub entry_horde: u32,
}

impl ConditionalSpawn {
    /// The faction-appropriate entry for `team`, or `None` when that faction has no spawn (the
    /// column is `0`) or the controlling team is undecided (`team` is `None`, mirroring
    /// upstream's `TEAM_NONE` short-circuit). upstream: `Creature::GetCreatureConditionalSpawnEntry`.
    #[must_use]
    pub fn entry_for(&self, team: Option<crate::bg_wsg::Team>) -> Option<u32> {
        let entry = match team? {
            crate::bg_wsg::Team::Alliance => self.entry_alliance,
            crate::bg_wsg::Team::Horde => self.entry_horde,
        };
        (entry != 0).then_some(entry)
    }
}

/// Every `creature_conditional_spawn` row, keyed by spawn guid. Loaded once and shared read-only
/// across maps (like the other static creature stores); a dungeon's creature load resolves a
/// guid present here to its faction entry via [`ConditionalSpawn::entry_for`].
/// upstream: `ObjectMgr::sCreatureConditionalSpawnStore`.
pub type ConditionalSpawnStore = HashMap<u32, ConditionalSpawn>;

/// Loads `creature_conditional_spawn` into a [`ConditionalSpawnStore`], warning on rows whose
/// alliance and horde entries are *both* missing templates (an unspawnable row — a single-faction
/// spawn, with one entry `0`, is allowed). The table is empty in the shipped data set, so this is
/// inert until conditional dual-spawn content lands; the loader and apply path are built so it
/// works the moment a row appears. upstream: `ObjectMgr::LoadCreatureConditionalSpawn`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
pub async fn load_creature_conditional_spawns(
    pool: &PgPool,
) -> Result<ConditionalSpawnStore, LoadError> {
    let rows = sqlx::query!(
        "SELECT guid, entryalliance, entryhorde FROM vanilla.creature_conditional_spawn"
    )
    .fetch_all(pool)
    .await?;
    let mut store = ConditionalSpawnStore::with_capacity(rows.len());
    for row in rows {
        let guid = count_i64(row.guid, "creature_conditional_spawn guid")?;
        let entry_alliance = count(
            row.entryalliance,
            "creature_conditional_spawn entryalliance",
        )?;
        let entry_horde = count(row.entryhorde, "creature_conditional_spawn entryhorde")?;
        // Mirror upstream's post-load validation: a row with neither a valid Alliance nor a valid
        // Horde template can never spawn anything, so flag it. A single-faction row (one entry 0)
        // is legitimate and stays silent.
        let alliance_ok =
            entry_alliance != 0 && creature_template_exists(pool, entry_alliance).await?;
        let horde_ok = entry_horde != 0 && creature_template_exists(pool, entry_horde).await?;
        if !alliance_ok && !horde_ok {
            tracing::error!(
                guid,
                entry_alliance,
                entry_horde,
                "creature_conditional_spawn row has no existing alliance or horde creature entry; \
                 it will never spawn"
            );
        }
        store.insert(
            guid,
            ConditionalSpawn {
                entry_alliance,
                entry_horde,
            },
        );
    }
    Ok(store)
}

/// Whether a `creature_template` row exists for `entry`. Used only by the (empty-by-default)
/// conditional-spawn validation, so the extra query is cold. upstream: `ObjectMgr::GetCreatureTemplate`.
async fn creature_template_exists(pool: &PgPool, entry: u32) -> Result<bool, LoadError> {
    let entry = i32::try_from(entry).map_err(|source| LoadError::OutOfRange {
        field: "creature_template entry",
        value: i64::from(entry),
        source,
    })?;
    // The plugin-aware union view, so a conditional spawn keyed on a plugin-defined entry validates.
    let exists = sqlx::query_scalar!(
        "SELECT EXISTS(SELECT 1 FROM plugins.creature_template_all WHERE entry = $1)",
        entry,
    )
    .fetch_one(pool)
    .await?;
    Ok(exists.unwrap_or(false))
}

/// Rolls a single creature template's display id the same way a spawn does (weighted slot pick +
/// 50% gender swap), for callers that need only the model — e.g. a taxi flight mount.
/// upstream: `Creature::ChooseDisplayId` + `ObjectMgr::GetCreatureModelRandomGender`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn fetch_rolled_display_id(pool: &PgPool, entry: u32) -> Result<Option<u32>, LoadError> {
    // The plugin-aware union view; the `!` aliases keep the columns non-null through the set
    // operation (Postgres drops NOT NULL across a UNION).
    let Some(row) = sqlx::query!(
        r#"SELECT displayid1 AS "displayid1!", displayid2 AS "displayid2!",
                  displayid3 AS "displayid3!", displayid4 AS "displayid4!",
                  displayidprobability1 AS "displayidprobability1!",
                  displayidprobability2 AS "displayidprobability2!",
                  displayidprobability3 AS "displayidprobability3!",
                  displayidprobability4 AS "displayidprobability4!"
           FROM plugins.creature_template_all WHERE entry = $1"#,
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let rolled = choose_display_id(
        [
            (
                count(row.displayid1, "displayid1")?,
                count(row.displayidprobability1, "displayidprobability1")?,
            ),
            (
                count(row.displayid2, "displayid2")?,
                count(row.displayidprobability2, "displayidprobability2")?,
            ),
            (
                count(row.displayid3, "displayid3")?,
                count(row.displayidprobability3, "displayidprobability3")?,
            ),
            (
                count(row.displayid4, "displayid4")?,
                count(row.displayidprobability4, "displayidprobability4")?,
            ),
        ],
        &mut rand::rng(),
    );
    let model_info = fetch_creature_model_info(pool, rolled).await?;
    // The paired id is known before the coin flip, so the swapped row can always be resolved up
    // front — including on this async path, which is why the swap does not have to be weakened here.
    let other = paired_gender_model(pool, model_info).await?;
    let (display_id, _, _, _) = resolve_creature_model(rolled, model_info, other, &mut rand::rng());
    Ok(Some(display_id))
}

/// Builds a temporary summon's creature from its template alone (no spawn row): the caller
/// allocates the synthetic counter and position; the summon neither wanders nor respawns.
///
/// `scaling` overrides the level and/or max-health the way the C++ summon handlers do: a
/// guardian/totem/pet takes its caster's level (clamped into the template's level band), and a
/// totem additionally pins its max-health to the spell's effect base points.
///
/// upstream: `Creature::Create` for `WorldObject::SummonCreature` (`TemporarySpawn`).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
pub async fn load_summon_template(
    ctx: SummonContext<'_>,
    entry: u32,
    counter: u32,
    position: Position,
    scaling: SummonScaling,
) -> Result<Option<Creature>, LoadError> {
    load_template_creature(ctx, entry, counter, position, scaling, None).await
}

/// [`load_summon_template`] for a **player pet**: identical, except the melee swing is rebuilt the
/// `Pet::InitStatsForLevel` way rather than the `Creature::SelectLevel` way, with the pet's
/// strength-derived attack power folded in (see [`summon_pet_melee_damage`]). `pet_strength` is the
/// `pet_levelstats.str` of the pet's (entry, level) — `0` when it has no row, which reproduces
/// upstream's "'Weakifying' pet" create stat of 1 closely enough that the attack power clamps to 0
/// either way.
///
/// A tamed beast may load through here too: [`apply_pet_scaling`] overwrites a `HUNTER_PET`'s swing
/// wholesale from the shared level curve, so the shape chosen here does not survive for one.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::InitStatsForLevel`
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
pub async fn load_pet_template(
    ctx: SummonContext<'_>,
    entry: u32,
    counter: u32,
    position: Position,
    scaling: SummonScaling,
    pet_strength: u32,
) -> Result<Option<Creature>, LoadError> {
    load_template_creature(ctx, entry, counter, position, scaling, Some(pet_strength)).await
}

/// The shared body of [`load_summon_template`] and [`load_pet_template`]: `pet_strength` is `Some`
/// only on the pet path, which swaps in `Pet::InitStatsForLevel`'s swing.
// One row-to-creature mapping; the length is the column count, not complexity.
#[expect(clippy::too_many_lines)]
async fn load_template_creature(
    ctx: SummonContext<'_>,
    entry: u32,
    counter: u32,
    position: Position,
    scaling: SummonScaling,
    pet_strength: Option<u32>,
) -> Result<Option<Creature>, LoadError> {
    let SummonContext { pool, dbc, rates } = ctx;
    let Some(row) = sqlx::query!(
        // The plugin-aware union view, so a summon (script/spell `SummonCreature`) of a
        // plugin-registered entry resolves. The view drops NOT NULL, so each plain `t.<col>` carries
        // an explicit `!` override — sound because both base tables share the same NOT NULL
        // constraints and the mapping below treats every column as non-null.
        r#"SELECT t.name AS "name!", t.minlevel AS "minlevel!", t.maxlevel AS "maxlevel!", t.minlevelhealth AS "minlevelhealth!", t.minlevelmana AS "minlevelmana!", t.faction AS "faction!", t.family AS "family!",
                  t.displayid1 AS "displayid1!", t.displayid2 AS "displayid2!", t.displayid3 AS "displayid3!", t.displayid4 AS "displayid4!",
                  t.displayidprobability1 AS "displayidprobability1!", t.displayidprobability2 AS "displayidprobability2!", t.displayidprobability3 AS "displayidprobability3!", t.displayidprobability4 AS "displayidprobability4!",
                  t.healthmultiplier::real AS "healthmultiplier!",
                  t.powermultiplier::real AS "powermultiplier!",
                  t.scale AS "scale!", t.minmeleedmg::real AS "minmeleedmg!",
                  t.minrangeddmg::real AS "minrangeddmg!", t.maxrangeddmg::real AS "maxrangeddmg!",
                  t.maxmeleedmg::real AS "maxmeleedmg!",
                  t.meleebaseattacktime AS "meleebaseattacktime!", t.rangedbaseattacktime AS "rangedbaseattacktime!", t.unitclass AS "unitclass!", t.npcflags AS "npcflags!", t.scriptname AS "scriptname!",
                  t.spelllist AS "spelllist!",
                  t.unitflags AS "unitflags!", t.dynamicflags AS "dynamicflags!", t.armor AS "armor!", t.rank AS "rank!", t.pursuit AS "pursuit!", t.leash AS "leash!",
                  t.resistanceholy AS "resistanceholy!", t.resistancefire AS "resistancefire!", t.resistancenature AS "resistancenature!",
                  t.resistancefrost AS "resistancefrost!", t.resistanceshadow AS "resistanceshadow!", t.resistancearcane AS "resistancearcane!",
                  t.damageschool AS "damageschool!",
                  t.lootid AS "lootid!", t.minlootgold AS "minlootgold!", t.maxlootgold AS "maxlootgold!", t.extraflags AS "extraflags!", t.civilian AS "civilian!", t.racialleader AS "racialleader!", t.regeneratestats AS "regeneratestats!",
                  t.creaturetypeflags AS "creaturetypeflags!",
                  t.creaturetype AS "creaturetype!", t.experiencemultiplier::real AS "experiencemultiplier!",
                  t.staticflags1 AS "staticflags1!", t.staticflags2 AS "staticflags2!", t.staticflags3 AS "staticflags3!", t.staticflags4 AS "staticflags4!",
                  t.gossipmenuid AS "gossipmenuid!", t.trainertype AS "trainertype!", t.trainerclass AS "trainerclass!", t.trainerrace AS "trainerrace!",
                  t.trainertemplateid AS "trainertemplateid!", t.trainerspell AS "trainerspell!", t.vendortemplateid AS "vendortemplateid!", t.pickpocketlootid AS "pickpocketlootid!", t.skinninglootid AS "skinninglootid!",
                  t.damagemultiplier::real AS "damagemultiplier!",
                  t.damagevariance::real AS "damagevariance!",
                  t.armormultiplier::real AS "armormultiplier!",
                  t.strengthmultiplier::real AS "strengthmultiplier!"
           FROM plugins.creature_template_all t
           WHERE t.entry = $1"#,
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    // Roll the display model from the template's four weighted slots, then 50% gender-swap it and
    // take its bounding radius / combat reach. upstream: Creature::ChooseDisplayId +
    // ObjectMgr::GetCreatureModelRandomGender.
    let rolled = choose_display_id(
        [
            (
                count(row.displayid1, "displayid1")?,
                count(row.displayidprobability1, "displayidprobability1")?,
            ),
            (
                count(row.displayid2, "displayid2")?,
                count(row.displayidprobability2, "displayidprobability2")?,
            ),
            (
                count(row.displayid3, "displayid3")?,
                count(row.displayidprobability3, "displayidprobability3")?,
            ),
            (
                count(row.displayid4, "displayid4")?,
                count(row.displayidprobability4, "displayidprobability4")?,
            ),
        ],
        &mut rand::rng(),
    );
    let model_info = fetch_creature_model_info(pool, rolled).await?;
    let other = paired_gender_model(pool, model_info).await?;
    let (display_id, bounding_radius, combat_reach, gender) =
        resolve_creature_model(rolled, model_info, other, &mut rand::rng());
    // A scaled summon takes its owner's level clamped into the template band; otherwise roll the
    // spawn level in [minlevel, maxlevel]. Every level-keyed stat keys off the result.
    // upstream: Creature::SelectLevel — `urand(minlevel, maxlevel)`; the summon handlers'
    // `level = max(min(owner->GetLevel(), MaxLevel), MinLevel)` override.
    let level = resolve_summon_level(row.minlevel, row.maxlevel, scaling, &mut rand::rng());
    let attack_time = count_i64(row.meleebaseattacktime, "meleebaseattacktime")?;
    let class_stats = fetch_class_level_stats(pool, level, row.unitclass).await?;
    let (intellect, spirit, agility) = resolve_creature_attributes(class_stats);
    let class_level_damage =
        uses_class_level_damage(class_stats, row.damagemultiplier, row.armormultiplier);
    let (mut min_damage, mut max_damage, strength) = resolve_creature_stats(
        class_stats,
        row.minmeleedmg,
        row.maxmeleedmg,
        row.damagemultiplier,
        row.damagevariance,
        row.armormultiplier,
        row.strengthmultiplier,
    );
    // A player pet's swing is NOT `Creature::SelectLevel`'s: `Pet::InitStatsForLevel` puts the
    // attack-time factor on the attack-power term only and derives the max from the min, and
    // `Pet::UpdateAttackPowerAndDamage` gives the pet its own strength-derived attack power.
    // upstream: `Pet::InitStatsForLevel` (SUMMON_PET) + `Pet::UpdateAttackPowerAndDamage`.
    if let Some(pet_strength) = pet_strength {
        let swing = SummonPetSwing {
            entry,
            level: byte(level, "level")?,
            attack_time_ms: attack_time,
            damage_multiplier: row.damagemultiplier,
            damage_variance: row.damagevariance,
            min_melee_damage: row.minmeleedmg,
            max_melee_damage: row.maxmeleedmg,
            min_level: row.minlevel,
            max_level: row.maxlevel,
            strength: pet_strength,
        };
        (min_damage, max_damage) = summon_pet_melee_damage(class_stats, &swing);
    }
    // Health/mana/armor: class-level path with the legacy-template fallback. Zero-health templates
    // (visual swarms) still stand at 1 hp. upstream: Creature::SelectLevel / UpdateMaxHealth.
    let (health, mana, armor) = resolve_creature_vitals(
        class_stats,
        count_i64(row.minlevelhealth, "minlevelhealth")?,
        count_i64(row.minlevelmana, "minlevelmana")?,
        count(row.armor, "armor")?,
        row.healthmultiplier,
        row.powermultiplier,
        row.armormultiplier,
    );
    // The same `SelectLevel` rank scaling the DB-spawn loader applies. A summon is a creature like
    // any other upstream — `SelectLevel` is where both mods live, so skipping it here left every
    // script and spell summon unscaled. A pet takes rank 0 whatever its template says
    // (`Creature.cpp:1315`), and its swing is overwritten above by `Pet::InitStatsForLevel`
    // regardless, so the rate lands on the `SelectLevel` numbers exactly as upstream's does.
    let (health, min_damage, max_damage) = apply_creature_rank_rates(
        rates,
        byte(row.rank, "rank")?,
        pet_strength.is_some(),
        health,
        min_damage,
        max_damage,
    );
    let base_attack_power = resolve_creature_base_attack_power(
        class_stats,
        row.damagemultiplier,
        row.armormultiplier,
        rates,
        byte(row.rank, "rank")?,
        pet_strength.is_some(),
    );
    let (min_ranged_damage, max_ranged_damage, base_ranged_attack_power) = resolve_creature_ranged(
        class_stats,
        row.minrangeddmg,
        row.maxrangeddmg,
        row.damagemultiplier,
        row.damagevariance,
        row.armormultiplier,
        rates,
        byte(row.rank, "rank")?,
        pet_strength.is_some(),
    );
    // A totem pins its max-health to the spell's effect base points (when non-zero); other
    // summons keep the level-derived health. upstream: `EffectSummonTotem`'s
    // `if (damage) { SetMaxHealth(damage); SetHealth(damage); }`.
    let health = scaling.health_override.unwrap_or(health);
    Ok(Some(Creature::with_captured_defaults(Creature {
        guid: ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter),
        entry,
        name: row.name.trim_end().to_owned(),
        position,
        level: byte(level, "level")?,
        health,
        max_health: health,
        faction: count(row.faction, "faction")?,
        family: count(i32::from(row.family), "family")?,
        display_id,
        scale: resolve_creature_scale(row.scale, display_id, dbc),
        movement_type: 0,
        wander_distance: 0.0,
        min_damage,
        max_damage,
        base_attack_power,
        min_ranged_damage,
        max_ranged_damage,
        base_ranged_attack_power,
        attack_time_ms: attack_time,
        ranged_attack_time_ms: count_i64(row.rangedbaseattacktime, "rangedbaseattacktime")?,
        pursuit_ms: count_i64(row.pursuit, "pursuit")?,
        leash: count_i64(row.leash, "leash")?,
        respawn_secs: 0,
        rank: byte(row.rank, "rank")?,
        damage_multiplier: row.damagemultiplier,
        unit_class: byte(row.unitclass, "unitclass")?,
        power_type: super::default_power_type(byte(row.unitclass, "unitclass")?),
        mana,
        max_mana: mana,
        strength,
        intellect,
        spirit,
        agility,
        class_level_damage,
        npc_flags: count_i64(row.npcflags, "npcflags")?,
        script_name: row.scriptname.trim_end().to_owned(),
        spell_list_id: count(row.spelllist, "spelllist")?,
        spawn_string_id: 0,
        spawn_runs: false,
        unit_flags: u32::from_ne_bytes(i32::try_from(row.unitflags).unwrap_or(0).to_ne_bytes()),
        dynamic_flags: count_i64(row.dynamicflags, "dynamicflags")?,
        armor,
        loot_id: count(row.lootid, "lootid")?,
        min_gold: count(row.minlootgold, "minlootgold")?,
        max_gold: count(row.maxlootgold, "maxlootgold")?,
        bounding_radius,
        combat_reach,
        gender,
        dual_wields: row.extraflags & 0x0080_0000 != 0,
        extra_flags: u32::try_from(row.extraflags).unwrap_or(0),
        regenerates_health: regenerates_health(row.regeneratestats, row.creaturetypeflags),
        regenerates_power: row.regeneratestats & 0x8 != 0,
        regenerates_power_in_combat: row.regeneratestats & 0x4 != 0,
        invisible: row.extraflags & 0x0080 != 0,
        binds_instance: row.extraflags & 0x1 != 0,
        civilian: row.civilian != 0,
        guard: row.extraflags & 0x0400 != 0,
        // upstream: CREATURE_EXTRA_FLAG_ACTIVE (0x1000).
        active: row.extraflags & 0x1000 != 0,
        racial_leader: row.racialleader != 0,
        type_flags: u32::try_from(row.creaturetypeflags).unwrap_or(0),
        gossip_menu_id: row.gossipmenuid.unsigned_abs(),
        override_gossip_menu_id: None,
        trainer_type: u8::try_from(row.trainertype).unwrap_or(0),
        trainer_class: u8::try_from(row.trainerclass).unwrap_or(0),
        trainer_race: u8::try_from(row.trainerrace).unwrap_or(0),
        trainer_template: row.trainertemplateid.unsigned_abs(),
        trainer_spell: row.trainerspell.unsigned_abs(),
        vendor_template: row.vendortemplateid.unsigned_abs(),
        pickpocket_loot_id: row.pickpocketlootid.unsigned_abs(),
        skinning_loot_id: row.skinninglootid.unsigned_abs(),
        resistances: [
            row.resistanceholy.into(),
            row.resistancefire.into(),
            row.resistancenature.into(),
            row.resistancefrost.into(),
            row.resistanceshadow.into(),
            row.resistancearcane.into(),
        ],
        // upstream: Creature::Create's SetMeleeDamageSchool(SpellSchools(cinfo->DamageSchool)) —
        // a summoned creature runs the same Create path as a spawned one.
        damage_school: melee_damage_school(row.damageschool),
        creature_type: byte(row.creaturetype, "creaturetype")?,
        experience_multiplier: row.experiencemultiplier,
        grants_no_xp: row.staticflags1 & 0x2 != 0,
        static_flags: static_flags_array(
            row.staticflags1,
            row.staticflags2,
            row.staticflags3,
            row.staticflags4,
        ),
        tapper: None,
        damage_by_others: 0,
        entry_defaults: crate::entities::EntryDefaults::default(),
        addon: None,
        stand_state: 0,
        vis_flags: 0,
        sheath_state: None,
        emote_state: None,
        hover: false,
        levitating: false,
        equipment: Default::default(),
    })))
}

/// Packs the four `staticflags*` bigint columns into the `[u32; 4]` bitmask array the runtime
/// translation reads. Each column stores a 32-bit `CreatureStaticFlags*` mask; a value out of u32
/// range (never the case for real data) folds to zero rather than aborting the load.
pub(crate) fn static_flags_array(f1: i64, f2: i64, f3: i64, f4: i64) -> [u32; 4] {
    [f1, f2, f3, f4].map(|v| u32::try_from(v).unwrap_or(0))
}

/// Whether a creature template heals itself out of combat: `REGEN_FLAG_HEALTH` (`0x2`) set on
/// `creature_template.regeneratestats`, *and* `ALLOW_INTERACTION_WHILE_IN_COMBAT` (`0x0004_0000`)
/// clear on `creature_template.creaturetypeflags` — the type flag vetoes the regen outright.
///
/// upstream: classic/src/game/Entities/Creature.h [`Creature::IsRegeneratingHealth`]
pub(crate) fn regenerates_health(regenerate_stats: i16, type_flags: i64) -> bool {
    /// `REGEN_FLAG_HEALTH`. upstream: classic/src/game/Entities/Creature.h.
    const REGEN_FLAG_HEALTH: i16 = 0x002;
    /// `CreatureTypeFlags::ALLOW_INTERACTION_WHILE_IN_COMBAT`.
    /// upstream: classic/src/game/Entities/CreatureDefines.h.
    const ALLOW_INTERACTION_WHILE_IN_COMBAT: i64 = 0x0004_0000;
    regenerate_stats & REGEN_FLAG_HEALTH != 0 && type_flags & ALLOW_INTERACTION_WHILE_IN_COMBAT == 0
}

/// The `creature_template.damageschool` column as a [`SpellSchools`] index, sanitized the way the
/// reference's template check does: anything outside `0..MAX_SPELL_SCHOOL` (7) — including the
/// negative values a `smallint` column technically admits — is logged and forced back to
/// `SPELL_SCHOOL_NORMAL` rather than rejected.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckCreatureTemplates`
/// (`if (cInfo->DamageSchool >= MAX_SPELL_SCHOOL) … DamageSchool = SPELL_SCHOOL_NORMAL;`)
pub(crate) fn melee_damage_school(raw: i16) -> u8 {
    /// `MAX_SPELL_SCHOOL` — schools run `0` physical … `6` arcane.
    /// upstream: classic/src/game/Globals/SharedDefines.h.
    const MAX_SPELL_SCHOOL: i16 = 7;
    match u8::try_from(raw) {
        Ok(school) if raw < MAX_SPELL_SCHOOL => school,
        _ => 0,
    }
}

/// Builds a temporary game object from its template alone (`SUMMON_OBJECT_WILD`).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
pub async fn load_summon_gameobject(
    pool: &PgPool,
    entry: u32,
    counter: u32,
    position: Position,
) -> Result<Option<GameObject>, LoadError> {
    let Some(row) = sqlx::query!(
        r#"SELECT t.type AS go_type, t.displayid, t.faction, t.flags, t.size,
                  t.data0, t.data1, t.data2, t.data3, t.data4, t.data5, t.data6, t.data7,
                  t.data8, t.data9, t.data10, t.data11, t.data12, t.data13, t.data14, t.data15,
                  t.data16, t.data17, t.data18, t.data19, t.data20, t.data21, t.data22, t.data23
           FROM vanilla.gameobject_template t WHERE t.entry = $1"#,
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let reinterpret =
        |value: i64| u32::from_ne_bytes(i32::try_from(value).unwrap_or(0).to_ne_bytes());
    let data = [
        reinterpret(row.data0),
        reinterpret(i64::from(row.data1)),
        reinterpret(row.data2),
        reinterpret(row.data3),
        reinterpret(row.data4),
        reinterpret(row.data5),
        reinterpret(i64::from(row.data6)),
        reinterpret(row.data7),
        reinterpret(row.data8),
        reinterpret(row.data9),
        reinterpret(row.data10),
        reinterpret(row.data11),
        reinterpret(row.data12),
        reinterpret(row.data13),
        reinterpret(row.data14),
        reinterpret(row.data15),
        reinterpret(row.data16),
        reinterpret(row.data17),
        reinterpret(row.data18),
        reinterpret(row.data19),
        reinterpret(row.data20),
        reinterpret(row.data21),
        reinterpret(row.data22),
        reinterpret(row.data23),
    ];
    Ok(Some(GameObject {
        guid: ObjectGuid::from_high_entry_counter(HighGuid::GameObject, entry, counter),
        entry,
        position,
        rotation: [
            0.0,
            0.0,
            (position.orientation / 2.0).sin(),
            (position.orientation / 2.0).cos(),
        ],
        display_id: count(row.displayid, "displayid")?,
        go_type: byte(row.go_type, "go type")?,
        faction: count(row.faction, "faction")?,
        flags: u32::from_ne_bytes(i32::try_from(row.flags).unwrap_or(0).to_ne_bytes()),
        size: row.size,
        data,
        state: 1,
        anim_progress: 100,
        level: 0,
        hidden: false,
        // A wild summon is not a DB spawn, so it carries no template active flag.
        active: false,
        respawn_secs: 0,
        script_spawn_secs: None,
    }))
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    /// `creature_template.damageschool` maps straight onto `SpellSchools`, with the reference's
    /// out-of-range sanitizer: anything at or past `MAX_SPELL_SCHOOL` (7) — and the negative values
    /// the `smallint` column technically admits — falls back to `SPELL_SCHOOL_NORMAL` rather than
    /// failing the load. Measured 2026-08-01: the live table only carries 0 and 2..=6.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp's
    /// `if (cInfo->DamageSchool >= MAX_SPELL_SCHOOL) … = SPELL_SCHOOL_NORMAL;` (:505-508)
    #[test]
    fn damage_school_sanitizes_out_of_range_columns_to_physical() {
        // The five schools live data actually uses, plus holy and physical.
        assert_eq!(melee_damage_school(0), 0, "physical");
        assert_eq!(melee_damage_school(1), 1, "holy");
        assert_eq!(melee_damage_school(2), 2, "fire");
        assert_eq!(melee_damage_school(6), 6, "arcane");
        // MAX_SPELL_SCHOOL and beyond, and negatives, all sanitize to physical.
        assert_eq!(melee_damage_school(7), 0, "MAX_SPELL_SCHOOL");
        assert_eq!(melee_damage_school(300), 0, "far out of range");
        assert_eq!(melee_damage_school(-1), 0, "negative");
    }

    /// `Creature::IsRegeneratingHealth` is `(RegenerateStats & REGEN_FLAG_HEALTH) != 0 &&
    /// !HasFlag(CreatureTypeFlags::ALLOW_INTERACTION_WHILE_IN_COMBAT)` — the type flag *vetoes*
    /// out-of-combat health regen even when `REGEN_FLAG_HEALTH` is set. Both bits checked by
    /// number: `REGEN_FLAG_HEALTH = 0x002` (Creature.h), `ALLOW_INTERACTION_WHILE_IN_COMBAT =
    /// 0x0004_0000` in `CreatureTypeFlags` (CreatureDefines.h:302), read off
    /// `creature_template.creaturetypeflags`. Note `0x001` is `REGEN_FLAG_HEALTH_IN_COMBAT` and
    /// `0x008` is the power flag — neither may open this gate.
    ///
    /// upstream: classic/src/game/Entities/Creature.h [`Creature::IsRegeneratingHealth`]
    #[test]
    fn regenerating_health_is_vetoed_by_allow_interaction_while_in_combat() {
        // The plain case: REGEN_FLAG_HEALTH alone regenerates.
        assert!(regenerates_health(0x2, 0), "REGEN_FLAG_HEALTH alone");
        assert!(
            regenerates_health(0xF, 0),
            "REGEN_FLAG_HEALTH among the other regen bits"
        );
        // Neither neighbouring regen bit opens the gate on its own.
        assert!(!regenerates_health(0x1, 0), "REGEN_FLAG_HEALTH_IN_COMBAT");
        assert!(!regenerates_health(0x8, 0), "the power flag");
        // ALLOW_INTERACTION_WHILE_IN_COMBAT vetoes it.
        assert!(
            !regenerates_health(0x2, 0x0004_0000),
            "the type flag vetoes health regen"
        );
        // Adjacent type-flag bits must not veto: 0x0002_0000 is USE_MODEL_COLLISION_SIZE and
        // 0x0008_0000 is COLLIDE_WITH_MISSILES.
        assert!(
            regenerates_health(0x2, 0x0002_0000),
            "USE_MODEL_COLLISION_SIZE does not veto"
        );
        assert!(
            regenerates_health(0x2, 0x0008_0000),
            "COLLIDE_WITH_MISSILES does not veto"
        );
    }

    /// The class-level ranged band carries `BaseRangedAttackPower / 14` and the damage multiplier
    /// (and the rank rate), with `m_baseRAP` scaled the same; off the class path the template's
    /// stored band stands with no base ranged attack power.
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` (:1341-1355)
    #[test]
    fn the_ranged_band_is_built_like_the_melee_one() {
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 50.0,
            base_melee_attack_power: 0.0,
            base_ranged_attack_power: 28.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };
        let rates = crate::config::CreatureRates::default();
        let (min, max, rap) =
            resolve_creature_ranged(Some(stats), 1.0, 1.0, 2.0, 0.2, 1.0, &rates, 0, false);
        assert!((min - 2.0 * (50.0 - 5.0 + 2.0)).abs() < 1e-3, "got {min}");
        assert!((max - 2.0 * (50.0 + 5.0 + 2.0)).abs() < 1e-3, "got {max}");
        assert!((rap - 56.0).abs() < 1e-3, "got {rap}");
        let (min, max, rap) =
            resolve_creature_ranged(None, 7.0, 9.0, 2.0, 0.2, 1.0, &rates, 0, false);
        assert_eq!(
            (min, max, rap),
            (7.0, 9.0, 0.0),
            "the template band off the class path"
        );
    }

    #[test]
    fn class_level_damage_matches_select_level_formula() {
        // Thuros Lightfingers (level-11 warrior) class-level stats reproduce the C++ SelectLevel
        // output: (BaseDamage·variance[·1.5] + BaseMeleeAttackPower/14)·attackTime·DamageMultiplier.
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 4.6996,
            base_melee_attack_power: 38.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        // base 4.6996, variance 1.0 -> a band of +/- half the base, plus 38/14 attack power,
        // times a multiplier of 1. The old expectation (12.6-16.6) came from the pre-z2836 shape,
        // which multiplied by attackTime/1000 and never centred the band.
        let (min, max) = class_level_melee_damage(&stats, 1.0, 1.0);

        assert!((min - 5.06).abs() < 0.01, "min ~5.06, got {min}");
        assert!((max - 9.76).abs() < 0.01, "max ~9.76, got {max}");
    }

    #[test]
    fn resolve_falls_back_to_template_damage_without_class_stats() {
        // No class row → keep the template's stored damage (the SelectLevel old-style branch).
        let (min, max, strength) = resolve_creature_stats(None, 7.0, 9.0, 1.0, 1.0, 1.0, 1.0);

        assert_eq!((min, max, strength), (7.0, 9.0, 0));
    }

    #[test]
    fn resolve_applies_strength_multiplier_from_class_stats() {
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 4.0,
            base_melee_attack_power: 28.0,
            base_ranged_attack_power: 0.0,
            strength: 50,
            // Not exercised by these damage/strength tests; the live rows are non-zero.
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (.., strength) = resolve_creature_stats(Some(stats), 99.0, 99.0, 1.0, 1.0, 1.0, 1.2);

        assert_eq!(strength, 60, "50 strength × 1.2 multiplier");
    }

    #[test]
    fn negative_multipliers_keep_old_style_damage() {
        // upstream: SelectLevel uses class stats only when both multipliers are non-negative.
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 4.0,
            base_melee_attack_power: 28.0,
            base_ranged_attack_power: 0.0,
            strength: 50,
            // Not exercised by these damage/strength tests; the live rows are non-zero.
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (min, max, strength) =
            resolve_creature_stats(Some(stats), 7.0, 9.0, -1.0, 1.0, 1.0, 1.0);

        assert_eq!(
            (min, max, strength),
            (7.0, 9.0, 0),
            "negative damage multiplier → old style"
        );
    }

    /// A bare creature to re-scale; only the vitals `apply_pet_scaling` writes are read back.
    fn pet_creature() -> Creature {
        Creature {
            guid: shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, 1, 1),
            entry: 1,
            name: String::new(),
            position: Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            level: 60,
            health: 1,
            max_health: 1,
            faction: 35,
            family: 1,
            display_id: 1,
            scale: 1.0,
            movement_type: 0,
            wander_distance: 0.0,
            min_damage: 1.0,
            max_damage: 1.0,
            base_attack_power: 0.0,
            min_ranged_damage: 0.0,
            max_ranged_damage: 0.0,
            base_ranged_attack_power: 0.0,
            attack_time_ms: 2000,
            ranged_attack_time_ms: 2000,
            pursuit_ms: 15_000,
            leash: 0,
            respawn_secs: 0,
            rank: 0,
            damage_multiplier: 1.0,
            unit_class: 1,
            power_type: crate::entities::default_power_type(1),
            gender: 0,
            mana: 0,
            max_mana: 0,
            strength: 0,
            intellect: 0.0,
            spirit: 0.0,
            agility: 0.0,
            class_level_damage: false,
            npc_flags: 0,
            script_name: String::new(),
            spell_list_id: 0,
            spawn_string_id: 0,
            spawn_runs: false,
            unit_flags: 0,
            dynamic_flags: 0,
            armor: 0,
            loot_id: 0,
            min_gold: 0,
            max_gold: 0,
            bounding_radius: 0.3,
            combat_reach: 1.5,
            dual_wields: false,
            extra_flags: 0,
            regenerates_health: true,
            regenerates_power: true,
            regenerates_power_in_combat: false,
            invisible: false,
            binds_instance: false,
            civilian: false,
            guard: false,
            active: false,
            racial_leader: false,
            type_flags: 0,
            addon: None,
            stand_state: 0,
            vis_flags: 0,
            sheath_state: None,
            emote_state: None,
            hover: false,
            levitating: false,
            equipment: [None; 3],
            gossip_menu_id: 0,
            override_gossip_menu_id: None,
            trainer_type: 0,
            trainer_class: 0,
            trainer_race: 0,
            trainer_template: 0,
            trainer_spell: 0,
            vendor_template: 0,
            pickpocket_loot_id: 0,
            skinning_loot_id: 0,
            resistances: [0; 6],
            damage_school: 0,
            creature_type: 1,
            experience_multiplier: 1.0,
            grants_no_xp: false,
            static_flags: [0; 4],
            tapper: None,
            damage_by_others: 0,
            entry_defaults: crate::entities::EntryDefaults::default(),
        }
    }

    #[test]
    fn pet_vitals_are_the_level_row_verbatim() {
        // upstream: Pet::InitStatsForLevel sets CreateHealth/CreateMana from pet_levelstats, then
        // Pet::UpdateMaxHealth adds `GetStat(STA) - GetCreateStat(STA)` — zero on a pet with no stat
        // auras, because Unit::GetTotalStatValue is `BASE_VALUE + GetCreateStat`. So max health is
        // exactly `pet_levelstats.hp` and max mana exactly `pet_levelstats.mana`.

        // Hunter pet, `pet_levelstats` (creature_entry 1, level 60): hp 3052, sta 256.
        let mut hunter = pet_creature();
        apply_pet_scaling(
            &mut hunter,
            true,
            PetLevelStats {
                health: 3_052,
                mana: 1,
                armor: 3_814,
                strength: 136,
                stamina: 256,
                intellect: 50,
                agility: 0,
                spirit: 0,
            },
        );
        assert_eq!(hunter.max_health, 3_052, "not 3052 + (20 + 236x10) = 5432");
        assert_eq!(hunter.health, 3_052);
        assert_eq!(hunter.max_mana, 0, "a hunter pet runs on focus, not mana");
        assert_eq!(hunter.armor, 3_814);
        assert_eq!(hunter.strength, 136);

        // Imp, `pet_levelstats` (creature_entry 416, level 40): hp 650, mana 1026, inte 156.
        let mut imp = pet_creature();
        apply_pet_scaling(
            &mut imp,
            false,
            PetLevelStats {
                health: 650,
                mana: 1_026,
                armor: 639,
                strength: 74,
                stamina: 147,
                intellect: 156,
                agility: 0,
                spirit: 0,
            },
        );
        assert_eq!(imp.max_health, 650, "not 650 + (20 + 127x10) = 1940");
        assert_eq!(imp.max_mana, 1_026, "not 1026 + (20 + 136x15) = 3086");
        assert_eq!(imp.mana, 1_026);

        // A missing/zero-health row still leaves the pet standing. upstream: `if (health < 1)
        // health = 1`.
        let mut weak = pet_creature();
        apply_pet_scaling(
            &mut weak,
            false,
            PetLevelStats {
                health: 0,
                mana: 0,
                armor: 0,
                strength: 0,
                stamina: 0,
                intellect: 0,
                agility: 0,
                spirit: 0,
            },
        );
        assert_eq!(weak.max_health, 1);
    }

    #[test]
    fn a_hunter_pet_swings_for_its_level_and_attack_power() {
        // upstream: Pet::InitStatsForLevel's HUNTER_PET branch sets the base weapon damage from
        // `mDmg = (GetAttackTime(BASE_ATTACK) * petlevel) / 2000` as `mDmg - mDmg/4` .. `×1.5`, and
        // Pet::UpdateAttackPowerAndDamage sets AP = `2 * STR - 20`, which UpdateDamagePhysical folds
        // in at `AP / 14 × attackTime/1000`.
        let mut pet = pet_creature();
        pet.level = 60;
        pet.attack_time_ms = 2_000;
        pet.min_damage = 999.0;
        pet.max_damage = 999.0;
        apply_pet_scaling(
            &mut pet,
            true,
            PetLevelStats {
                health: 3_052,
                mana: 1,
                armor: 3_814,
                strength: 136,
                stamina: 256,
                intellect: 50,
                agility: 0,
                spirit: 0,
            },
        );
        // mDmg = 2000·60/2000 = 60 → 45 .. 67.5, plus (2·136 − 20)/14 · 2 s = 36.
        assert!(
            (pet.min_damage - 81.0).abs() < 0.01,
            "min 45 + 36, got {}",
            pet.min_damage
        );
        assert!(
            (pet.max_damage - 103.5).abs() < 0.01,
            "max 67.5 + 36, got {}",
            pet.max_damage
        );

        // Re-scaling on level-up recomputes rather than compounds.
        let (min, max) = (pet.min_damage, pet.max_damage);
        apply_pet_scaling(
            &mut pet,
            true,
            PetLevelStats {
                health: 3_052,
                mana: 1,
                armor: 3_814,
                strength: 136,
                stamina: 256,
                intellect: 50,
                agility: 0,
                spirit: 0,
            },
        );
        assert!((pet.min_damage - min).abs() < 0.01);
        assert!((pet.max_damage - max).abs() < 0.01);

        // Attack power never goes negative (a level-1 pet with 1 strength).
        let mut cub = pet_creature();
        cub.level = 1;
        cub.attack_time_ms = 2_000;
        apply_pet_scaling(
            &mut cub,
            true,
            PetLevelStats {
                health: 42,
                mana: 0,
                armor: 20,
                strength: 1,
                stamina: 22,
                intellect: 10,
                agility: 0,
                spirit: 0,
            },
        );
        // mDmg = 2000·1/2000 = 1 → 0.75 .. 1.125, AP = max(2·1 − 20, 0) = 0.
        assert!((cub.min_damage - 0.75).abs() < 0.01, "{}", cub.min_damage);
        assert!((cub.max_damage - 1.125).abs() < 0.01, "{}", cub.max_damage);
    }

    #[test]
    fn a_warlock_minion_swings_the_pet_way_not_the_select_level_way() {
        // upstream: Pet::InitStatsForLevel's SUMMON_PET branch (Pet.cpp:1305-1317) —
        //   minDmg = (BaseDamage·DamageVariance + (BaseMeleeAttackPower/14)·(attackTime/1000))
        //            · DamageMultiplier
        //   maxDmg = minDmg · 1.5
        // Note where the attack-time factor sits: it multiplies the ATTACK-POWER term only, and the
        // max comes off the min, NOT off a 1.5× variance — both differ from Creature::SelectLevel
        // (Creature.cpp:1380-1381), which the port used for minions.
        // Then Pet::UpdateAttackPowerAndDamage (StatSystem.cpp:903-940) gives the minion its own
        // attack power — `STR − 10` for the imp (entry 416), `2·STR − 20` for every other pet —
        // which Creature::UpdateDamagePhysical folds in at `AP/14 × attackTime/1000`.
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 4.0,
            base_melee_attack_power: 28.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        // The imp: entry 416, `pet_levelstats.str` 74 at level 40, 2 s swing.
        let imp = SummonPetSwing {
            entry: 416,
            level: 40,
            attack_time_ms: 2_000,
            damage_multiplier: 1.0,
            damage_variance: 1.0,
            min_melee_damage: 10.0,
            max_melee_damage: 30.0,
            min_level: 1,
            max_level: 10,
            strength: 74,
        };
        let (min, max) = summon_pet_melee_damage(Some(stats), &imp);

        // weapon = (4·1 + (28/14)·2) · 1 = 8; AP = 74 − 10 = 64 → 64/14 · 2 = 9.142857.
        assert!(
            (min - 17.142_857).abs() < 0.001,
            "min 8 + 9.142857, got {min}"
        );
        assert!(
            (max - 21.142_857).abs() < 0.001,
            "max = weapon 8×1.5 + AP 9.142857, got {max}"
        );
        // SelectLevel's shape is a band centred on the base damage: (4 - 4·0.5 + 2)·1 = 4 ..
        // (4 + 4·0.5 + 2)·1 = 8. It carries no strength-derived attack power at all, which is the
        // contrast this test is drawing against the pet path above.
        let (select_min, select_max) = class_level_melee_damage(&stats, 1.0, 1.0);
        assert!((select_min - 4.0).abs() < 0.001, "{select_min}");
        assert!((select_max - 8.0).abs() < 0.001, "{select_max}");

        // Any other minion uses `2·STR − 20`: AP = 2·74 − 20 = 128 → 128/14 · 2 = 18.285714.
        let voidwalker = SummonPetSwing { entry: 1860, ..imp };
        let (vw_min, _) = summon_pet_melee_damage(Some(stats), &voidwalker);
        assert!((vw_min - 26.285_714).abs() < 0.001, "{vw_min}");
        // …floored at 0 (`GetTotalAttackPowerValue` returns 0 for a negative attack power).
        let (weak_min, _) = summon_pet_melee_damage(
            Some(stats),
            &SummonPetSwing {
                strength: 1,
                ..voidwalker
            },
        );
        assert!(
            (weak_min - 8.0).abs() < 0.001,
            "AP clamps at 0, got {weak_min}"
        );

        // No class-level row: upstream falls back to the template's stored melee damage per level.
        // `dMinLevel = 10/1 = 10`, `dMaxLevel = 30/10 = 3`,
        // `mDmg = (3 − ((3 − 10)/2)) · 40 = 260`, min `260 − 260/4 = 195`, max `195 · 1.5`,
        // AP = max(2·0 − 20, 0) = 0.
        let (fb_min, fb_max) = summon_pet_melee_damage(
            None,
            &SummonPetSwing {
                strength: 0,
                ..voidwalker
            },
        );
        assert!((fb_min - 195.0).abs() < 0.001, "{fb_min}");
        assert!((fb_max - 292.5).abs() < 0.001, "{fb_max}");
    }

    #[test]
    fn a_max_level_owner_is_charged_against_the_previous_levels_xp_bar() {
        // upstream: Pet::SetRequiredXpForNextLoyaltyLevel (Pet.cpp:754) —
        // `ownerLevel < MAX_PLAYER_LEVEL ? GetXPForLevel(ownerLevel) * 5 / 100
        //                                : GetXPForLevel(ownerLevel - 1) * 5 / 100`.
        // The cap arm exists because `mPlayerXPperLevel` is sized to MAX_PLAYER_LEVEL, so
        // `GetXPForLevel(60)` is out of range and returns 0.
        // Rows measured on the live DB (`vanilla.player_xp_for_level`): 58|202300, 59|209800,
        // 60|217400.
        let mut curve = vec![0u32; 61];
        if let Some(slot) = curve.get_mut(58) {
            *slot = 202_300;
        }
        if let Some(slot) = curve.get_mut(59) {
            *slot = 209_800;
        }
        if let Some(slot) = curve.get_mut(60) {
            *slot = 217_400;
        }
        let store = PetLevelStatsStore::from_parts(HashMap::new(), curve);

        // Below the cap: the owner's own bar.
        assert_eq!(
            store.loyalty_xp_requirement(59, 209_800, 60),
            10_490,
            "level 59 owner: 209800 × 5 / 100"
        );
        // At the cap: row 59, not row 60.
        assert_eq!(
            store.loyalty_xp_requirement(60, 217_400, 60),
            10_490,
            "level 60 owner is charged row 59 (209800), not row 60 (217400 → 10870)"
        );
    }

    #[test]
    fn vitals_take_class_base_scaled_by_multipliers() {
        // Class row present, ArmorMultiplier >= 0 → BaseHealth·HealthMultiplier,
        // BaseMana·PowerMultiplier, round(BaseArmor·ArmorMultiplier). upstream: SelectLevel.
        let stats = ClassLevelStats {
            base_health: 200,
            base_mana: 100,
            base_armor: 50,
            base_damage: 0.0,
            base_melee_attack_power: 0.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (health, mana, armor) =
            resolve_creature_vitals(Some(stats), 999, 999, 999, 1.0, 1.0, 1.0);

        assert_eq!((health, mana, armor), (200, 100, 50));
    }

    #[test]
    fn vitals_apply_non_default_multipliers() {
        let stats = ClassLevelStats {
            base_health: 200,
            base_mana: 100,
            base_armor: 50,
            base_damage: 0.0,
            base_melee_attack_power: 0.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (health, mana, armor) = resolve_creature_vitals(Some(stats), 0, 0, 0, 1.5, 2.0, 3.0);

        // 200·1.5=300, 100·2=200, round(50·3)=150.
        assert_eq!((health, mana, armor), (300, 200, 150));
    }

    #[test]
    fn vitals_fall_back_to_template_without_class_row() {
        // No class row → legacy minlevelhealth/minlevelmana/armor columns.
        let (health, mana, armor) = resolve_creature_vitals(None, 1234, 567, 89, 1.0, 1.0, 1.0);

        assert_eq!((health, mana, armor), (1234, 567, 89));
    }

    #[test]
    fn vitals_fall_back_to_template_when_armor_multiplier_negative() {
        // ArmorMultiplier < 0 is the `armor == -1.f` sentinel: the whole legacy block runs.
        let stats = ClassLevelStats {
            base_health: 200,
            base_mana: 100,
            base_armor: 50,
            base_damage: 0.0,
            base_melee_attack_power: 0.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (health, mana, armor) =
            resolve_creature_vitals(Some(stats), 1234, 567, 89, 1.0, 1.0, -1.0);

        assert_eq!((health, mana, armor), (1234, 567, 89));
    }

    #[test]
    fn vitals_floor_health_to_one() {
        // A zero-BaseHealth class row still stands at 1 hp.
        let stats = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 0.0,
            base_melee_attack_power: 0.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };

        let (health, ..) = resolve_creature_vitals(Some(stats), 0, 0, 0, 1.0, 1.0, 1.0);

        assert_eq!(health, 1);
    }

    #[test]
    fn select_level_pins_to_minimum_when_bounds_equal() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);

        let level = select_creature_level(11, 11, &mut rng);

        assert_eq!(level, 11);
    }

    #[test]
    fn summon_level_clamps_owner_into_template_band() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let scaling = SummonScaling {
            owner_level: Some(40),
            clamp_to_band: true,
            wild_band_bonus: None,
            health_override: None,
        };

        // Owner above the template's max is pulled down to the max.
        let level = resolve_summon_level(1, 30, scaling, &mut rng);

        assert_eq!(level, 30);
    }

    #[test]
    fn summon_level_clamps_up_to_template_minimum() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let scaling = SummonScaling {
            owner_level: Some(5),
            clamp_to_band: true,
            wild_band_bonus: None,
            health_override: None,
        };

        // Owner below the template's min is raised to the min.
        let level = resolve_summon_level(20, 30, scaling, &mut rng);

        assert_eq!(level, 20);
    }

    #[test]
    fn summon_level_within_band_uses_owner_level() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let scaling = SummonScaling {
            owner_level: Some(25),
            clamp_to_band: true,
            wild_band_bonus: None,
            health_override: None,
        };

        let level = resolve_summon_level(1, 60, scaling, &mut rng);

        assert_eq!(level, 25);
    }

    /// A creature's wild summon takes the summoner's level plus its bonus while the SUMMONER sits
    /// inside the template band, and the band edge once the summoner reaches it — the band test
    /// reads the summoner's level, not the bonused one.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonWild` (:2732-2754)
    #[test]
    fn a_creatures_wild_summon_takes_its_level_plus_one_inside_the_band() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let wild = |owner: u8| SummonScaling {
            owner_level: Some(owner),
            clamp_to_band: true,
            wild_band_bonus: Some(1),
            health_override: None,
        };

        assert_eq!(resolve_summon_level(20, 40, wild(30), &mut rng), 31);
        assert_eq!(resolve_summon_level(20, 30, wild(30), &mut rng), 30);
        assert_eq!(resolve_summon_level(20, 30, wild(29), &mut rng), 30);
        assert_eq!(resolve_summon_level(20, 30, wild(12), &mut rng), 20);
    }

    #[test]
    fn totem_summon_takes_owner_level_without_band_clamp() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        // Totems/pets take the caster level directly, even outside the template band.
        let scaling = SummonScaling {
            owner_level: Some(40),
            clamp_to_band: false,
            wild_band_bonus: None,
            health_override: None,
        };

        let level = resolve_summon_level(1, 1, scaling, &mut rng);

        assert_eq!(level, 40);
    }

    #[test]
    fn select_level_rolls_within_inclusive_range() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(42);

        for _ in 0..1000 {
            let level = select_creature_level(10, 12, &mut rng);
            assert!((10..=12).contains(&level), "rolled {level} outside [10,12]");
        }
    }

    /// `Rate.Creature.<rank>.{HP,Damage}` on the axes that can move it. All five rates default to
    /// `1.0`, so a fixture that leaves them there cannot tell this function from the identity — the
    /// zeroed-default trap for this helper — and every case below therefore sets a distinct rate.
    ///
    /// Mutation-checked: drop the `is_pet` clamp and the pet case fails alone; read `damage` from
    /// the `hp` table and the elite case fails alone; drop the `.max(1.0)` floor and the annihilated
    /// case fails alone.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel` — `rank = IsPet() ?
    /// 0 : cinfo->Rank` (:1315), `damageMod = _GetDamageMod(rank)` (:1352),
    /// `health *= _GetHealthMod(rank); if (health < 1) health = 1;` (:1451)
    #[test]
    fn the_rank_rates_scale_vitals_and_swing_and_a_pet_is_always_rank_zero() {
        let rates = crate::config::CreatureRates {
            aggro: 1.0,
            hp: crate::config::CreatureRankRates {
                normal: 2.0,
                elite: 3.0,
                rare_elite: 1.0,
                world_boss: 1.0,
                rare: 1.0,
            },
            damage: crate::config::CreatureRankRates {
                normal: 5.0,
                elite: 7.0,
                rare_elite: 1.0,
                world_boss: 1.0,
                rare: 1.0,
            },
            spell_damage: crate::config::CreatureRankRates::default(),
        };

        // Rank 0 takes the `normal` slot on both axes.
        assert_eq!(
            apply_creature_rank_rates(&rates, 0, false, 100, 10.0, 20.0),
            (200, 50.0, 100.0)
        );
        // Rank 1 takes `elite` — and the two axes read different tables, so a swap shows up here.
        assert_eq!(
            apply_creature_rank_rates(&rates, 1, false, 100, 10.0, 20.0),
            (300, 70.0, 140.0)
        );
        // `rank = IsPet() ? 0 : cinfo->Rank` — an elite-ranked pet template still takes `normal`.
        assert_eq!(
            apply_creature_rank_rates(&rates, 1, true, 100, 10.0, 20.0),
            (200, 50.0, 100.0)
        );
        // `if (health < 1) health = 1` — a rate that would annihilate a visual swarm does not.
        let zeroing = crate::config::CreatureRates {
            hp: crate::config::CreatureRankRates {
                normal: 0.0,
                ..crate::config::CreatureRankRates::default()
            },
            ..rates
        };
        assert_eq!(
            apply_creature_rank_rates(&zeroing, 0, false, 5_000, 1.0, 1.0).0,
            1
        );
    }

    /// The class-level swing band is centred on `BaseDamage` and carries both the attack-power term
    /// and `DamageMultiplier`, on values taken from the live content database.
    ///
    /// `101a87e2a` re-derived `basedamageexp0`, `DamageMultiplier` and `DamageVariance`, and
    /// classic-db shipped the new values — so reading them with the pre-rework formula
    /// (`BaseDamage·variance … ·1.5`, times `attackTime/1000`) made every creature swing roughly 30%
    /// too hard. Orgrimmar Grunt was 120.7-153.4 instead of 93.0-125.7.
    ///
    /// The expectations are the reference's behaviour at its current HEAD: `SelectLevel`'s dead
    /// `modified*` locals aside (`UPSTREAM_BUGS.md` U7), `UpdateDamagePhysical` multiplies the bare
    /// band by `DamageMultiplier` and adds an attack power built from `BaseMeleeAttackPower ×
    /// DamageMultiplier`, which folds to these figures.
    ///
    /// Mutation: restoring the `attackTime/1000` factor, the uncentred `variance … variance·1.5`
    /// band, or dropping the multiplier each fail this test.
    #[test]
    fn the_class_level_swing_band_matches_the_reworked_formula() {
        // Orgrimmar Grunt (3296): level 55, class 1. Values read from the live database.
        let grunt = ClassLevelStats {
            base_health: 0,
            base_mana: 0,
            base_armor: 0,
            base_damage: 47.9964,
            base_melee_attack_power: 228.0,
            base_ranged_attack_power: 0.0,
            strength: 0,
            intellect: 0,
            spirit: 0,
            agility: 0,
        };
        let (min, max) = class_level_melee_damage(&grunt, 1.70134, 0.4);
        assert!((min - 93.03).abs() < 0.05, "min ~93.0, got {min}");
        assert!((max - 125.68).abs() < 0.05, "max ~125.7, got {max}");

        // The band is symmetric about the unwidened value, which the old uncentred shape was not.
        let centre = f32::midpoint(min, max);
        let unwidened = (grunt.base_damage + grunt.base_melee_attack_power / 14.0) * 1.70134;
        assert!(
            (centre - unwidened).abs() < 0.05,
            "the variance band must be centred: {centre} vs {unwidened}"
        );

        // A zero multiplier collapses the band to nothing — proving the multiplier is applied at
        // all, to the attack-power term as well as the band.
        let (zero_min, zero_max) = class_level_melee_damage(&grunt, 0.0, 0.4);
        assert!(zero_min.abs() < f32::EPSILON && zero_max.abs() < f32::EPSILON);

        // And zero variance collapses min and max onto each other.
        let (flat_min, flat_max) = class_level_melee_damage(&grunt, 1.70134, 0.0);
        assert!(
            (flat_min - flat_max).abs() < f32::EPSILON,
            "no variance, no band"
        );
    }
}
