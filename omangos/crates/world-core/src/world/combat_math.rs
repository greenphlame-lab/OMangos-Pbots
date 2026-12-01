//! Melee / rage / haste / weapon / threat / damage math, relocated verbatim from [`super`](super).
//!
//! Pure module-scope helpers: rage and fall-damage curves, normalized-weapon and attack-power
//! riders, haste multipliers, combat-range and pushback checks, weapon/ammo predicates, GCD haste
//! scaling, cooldown-school matching, and the threat-coefficient math. Byte-identical moves —
//! bodies, doc comments, and `upstream:` provenance tags are carried unchanged.

use crate::auras;
use crate::entities;
use crate::spells;

use super::item_helpers::item_fits_spell_requirements;
use super::math::{to_f32_count, to_f32_mod};
use super::melee_leeway::MELEE_LEEWAY;

/// The melee reach a swing is gated on, with `MELEE_LEEWAY` added when BOTH combatants are moving
/// and neither is walking — the reference's forgiveness for two runners closing or circling each
/// other. upstream: `Unit::CanReachWithMeleeAttack` (`if (IsMoving() && !IsWalking() &&
/// pVictim->IsMoving() && !pVictim->IsWalking()) reach += MELEE_LEEWAY`).
pub(crate) fn melee_reach_with_leeway(
    base: f32,
    attacker_running: bool,
    target_running: bool,
) -> f32 {
    if attacker_running && target_running {
        base + MELEE_LEEWAY
    } else {
        base
    }
}

/// Whether a creature with these `UNIT_FIELD_FLAGS` may start an attack. Markers that are
/// `UNIT_FLAG_SPAWNING` (0x02, "not attackable") or `UNIT_FLAG_UNINTERACTIBLE` (0x02000000) — e.g. an
/// invisible "World Trigger" — never aggro, even on a hostile faction.
/// upstream: `Creature::CanInitiateAttack`'s `UNIT_FLAG_SPAWNING | UNIT_FLAG_UNINTERACTIBLE` gate.
pub(crate) fn can_initiate_attack(unit_flags: u32) -> bool {
    /// `UNIT_FLAG_SPAWNING` ("not attackable"). upstream: Unit.h.
    const UNIT_FLAG_SPAWNING: u32 = 0x0000_0002;
    /// `UNIT_FLAG_UNINTERACTIBLE`. upstream: Unit.h.
    const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
    unit_flags & (UNIT_FLAG_SPAWNING | UNIT_FLAG_UNINTERACTIBLE) == 0
}

/// The `UNIT_FIELD_FLAGS` half of `Unit::CanAttack`: the target's no-attack mask plus the immunity
/// cross-check in BOTH directions. `true` means the flags alone do not forbid the attack — the
/// faction / PvP relation is the caller's to decide.
///
/// The cross-check is symmetric on purpose. `UNIT_FLAG_IMMUNE_TO_PLAYER` does not only stop players
/// attacking the unit that carries it, it stops **that unit attacking players** — which is the whole
/// mechanism the scripted cinematic actors ride on: the Blackrock Spire arena announcer (Lord Victor
/// Nefarius) is summoned with a hostile faction *and* his template's `IMMUNE_TO_PLAYER`, so he reads
/// red and stays inert. vmangos documents the same bit as "Cannot be attacked by players. It also
/// prevents the unit from attacking other players." (`UnitDefines.h:553`) and enforces it in
/// `Unit::IsTargetableBy`'s "attacker flags prevent attacking victim too" arm (`Unit.cpp:6404`).
///
/// upstream: classic/src/game/Entities/Relations.cpp `Unit::CanAttack` (:363-385) — the `mask`
/// reject plus the two `thisPlayerControlled` / `unitPlayerControlled` immunity blocks.
pub(crate) fn attack_flags_admit(
    attacker_flags: u32,
    attacker_player_controlled: bool,
    target_flags: u32,
    target_player_controlled: bool,
) -> bool {
    /// Flags on a target that forbid any attack. upstream: `Unit::CanAttack`'s reject `mask`.
    const NO_ATTACK_MASK: u32 = 0x0000_0002      // UNIT_FLAG_SPAWNING ("not attackable")
        | 0x0000_0080                            // UNIT_FLAG_NOT_ATTACKABLE_1
        | 0x0001_0000                            // UNIT_FLAG_UNTARGETABLE
        | 0x0010_0000                            // UNIT_FLAG_TAXI_FLIGHT
        | 0x0200_0000; // UNIT_FLAG_UNINTERACTIBLE
    /// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
    const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
    /// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
    const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
    if target_flags & NO_ATTACK_MASK != 0 {
        return false;
    }
    // A player-controlled side respects immune-to-player on the other; an NPC side respects
    // immune-to-npc. Applied attacker→target, then target→attacker.
    let immune = |player_controlled: bool, flags: u32| {
        if player_controlled {
            flags & UNIT_FLAG_IMMUNE_TO_PLAYER != 0
        } else {
            flags & UNIT_FLAG_IMMUNE_TO_NPC != 0
        }
    };
    !immune(attacker_player_controlled, target_flags)
        && !immune(target_player_controlled, attacker_flags)
}

/// The UNFILTERED sum of a non-player's physical `+hit%` auras (`SPELL_AURA_MOD_HIT_CHANCE`, 54).
///
/// A creature has no inventory to fit a weapon-dependent aura against, so upstream does not try:
/// `Aura::HandleModHitChance`'s non-player arm adds the raw amount straight into all three
/// `m_modWeaponHitChance` slots, where the player arm re-runs the whole weapon-fit scan. Exactly one
/// 1.12 creature template reaches this — 4196 "Silithid Swarm" carries spell 6590 (`+99`, i.e. never
/// misses) through `creature_template_addon.auras`, measured 2026-08-06 against the live DB.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModHitChance` (:3856-3870), the
/// `else` branch.
pub(crate) fn unit_hit_chance_bonus(auras: &[auras::ActiveAura]) -> i32 {
    auras
        .iter()
        .flat_map(|aura| &aura.modifiers)
        .filter(|&&(kind, _, _)| kind == 54)
        .map(|&(_, _, amount)| amount)
        .sum()
}

/// The weapon-fit-filtered sum of a unit's physical `+hit%` auras (`SPELL_AURA_MOD_HIT_CHANCE`, 54):
/// a weapon-neutral aura (`EquippedItemClass == -1`) always counts; an item-dependent one counts only
/// when the equipped `weapon` fits its requirements. The spell lookup is injected so the weapon-fit
/// logic is unit-testable without a live map. upstream: `Player::UpdateWeaponHitChances`.
pub(crate) fn weapon_hit_chance_bonus<'s>(
    auras: &[auras::ActiveAura],
    weapon: Option<&entities::OwnedItem>,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> i32 {
    weapon_aura_bonus(auras, 54, weapon, spell)
}

/// The flat physical `SPELL_AURA_MOD_DAMAGE_DONE` (13) a hand's white-swing damage range carries —
/// the `UNIT_MOD_DAMAGE_* TOTAL_VALUE` slot. A physical aura (misc mask holding the normal school)
/// lands there for every hand when it is weapon-neutral (`EquippedItemClass == -1`) or its holder
/// is not a player; a player's item-class-restricted aura lands only on a hand whose weapon fits it,
/// and there a wand user's non-physical one counts too.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModDamageDone` (:4052-4061) +
/// classic/src/game/Entities/Player.cpp `Player::_ApplyWeaponDependentAuraDamageMod` (:7212)
pub(crate) fn physical_damage_done_flat<'s>(
    auras: &[auras::ActiveAura],
    weapon: Option<&entities::OwnedItem>,
    holder_is_player: bool,
    wand_user: bool,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> i32 {
    /// `SPELL_AURA_MOD_DAMAGE_DONE`.
    const MOD_DAMAGE_DONE: u32 = 13;
    weapon_damage_mod_amounts(
        auras,
        MOD_DAMAGE_DONE,
        weapon,
        holder_is_player,
        wand_user,
        spell,
    )
    .into_iter()
    .sum()
}

/// The physical `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE` (79) amounts a hand's weapon damage carries —
/// the `UNIT_MOD_DAMAGE_* TOTAL_PCT` slot, to be stacked multiplicatively. The same split as
/// [`physical_damage_done_flat`]: a weapon-neutral aura (or any aura on a non-player) counts on
/// every hand, a player's item-class-restricted one only on a hand whose `weapon` fits it — so
/// Two-Handed Weapon Specialization does nothing for a dual-wielder and a wand user's Wand
/// Specialization reaches the wand.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModDamagePercentDone`
/// (:4136-4149) + classic/src/game/Entities/Player.cpp `Player::_ApplyWeaponDependentAuraDamageMod`
/// (:7212)
pub(crate) fn physical_damage_done_pct_amounts<'s>(
    auras: &[auras::ActiveAura],
    weapon: Option<&entities::OwnedItem>,
    holder_is_player: bool,
    wand_user: bool,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> Vec<i32> {
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`.
    const MOD_DAMAGE_PERCENT_DONE: u32 = 79;
    weapon_damage_mod_amounts(
        auras,
        MOD_DAMAGE_PERCENT_DONE,
        weapon,
        holder_is_player,
        wand_user,
        spell,
    )
}

/// The amounts of `kind` (13 flat or 79 percent) that land in a hand's `UNIT_MOD_DAMAGE_*` slot:
/// a physical modifier from a weapon-neutral spell (or held by a non-player) always; otherwise only
/// when the hand's `weapon` fits the spell's item requirements, where a wand user's non-physical
/// modifier counts too.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleModDamageDone` (:4052-4061) /
/// `Aura::HandleModDamagePercentDone` (:4136-4149) + classic/src/game/Entities/Player.cpp
/// `Player::_ApplyWeaponDependentAuraDamageMod` (:7212)
fn weapon_damage_mod_amounts<'s>(
    auras: &[auras::ActiveAura],
    kind: u32,
    weapon: Option<&entities::OwnedItem>,
    holder_is_player: bool,
    wand_user: bool,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> Vec<i32> {
    /// `SPELL_SCHOOL_MASK_NORMAL`.
    const NORMAL: u32 = 0x1;
    auras
        .iter()
        .flat_map(|aura| {
            let template = spell(aura.spell);
            let neutral = template.is_none_or(|spell| spell.equipped_item_class == -1);
            aura.modifiers
                .iter()
                .filter(move |&&(each, _, _)| each == kind)
                .filter(move |&&(_, misc, _)| {
                    let physical = misc == -1 || misc.unsigned_abs() & NORMAL != 0;
                    if neutral || !holder_is_player {
                        physical
                    } else {
                        (physical || wand_user)
                            && template.is_some_and(|spell| {
                                weapon.is_some_and(|w| item_fits_spell_requirements(w, spell))
                            })
                    }
                })
                .map(|&(_, _, amount)| amount)
        })
        .collect()
}

/// A player's weapon-dependent aura sum for one hand: every aura of `kind` whose source spell is
/// weapon-neutral (`EquippedItemClass == -1`) or fits `weapon` — the shape both
/// `SPELL_AURA_MOD_HIT_CHANCE` (54) and `SPELL_AURA_MOD_CRIT_PERCENT` (52) take.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_ApplyWeaponDependentAuraCritMod`
/// (:7191) / `Player::UpdateWeaponHitChances`, over `Item::IsFitToSpellRequirements`
pub(crate) fn weapon_aura_bonus<'s>(
    auras: &[auras::ActiveAura],
    kind: u32,
    weapon: Option<&entities::OwnedItem>,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> i32 {
    auras
        .iter()
        .map(|aura| {
            let amount: i32 = aura
                .modifiers
                .iter()
                .filter(|&&(aura_kind, _, _)| aura_kind == kind)
                .map(|&(_, _, amount)| amount)
                .sum();
            if amount == 0 {
                return 0;
            }
            let counts = spell(aura.spell).is_some_and(|spell| {
                spell.equipped_item_class == -1
                    || weapon.is_some_and(|w| item_fits_spell_requirements(w, spell))
            });
            if counts { amount } else { 0 }
        })
        .sum()
}

/// One target's share of a split-damage cast's rolled school damage: `base` divided by the number
/// of struck targets (`count`, clamped to at least 1). A `count` of 0 or 1 leaves `base` untouched.
/// Meteor spreads a fixed total across the blast. upstream: `Spell::EffectSchoolDamage`'s
/// `damage /= unitTargetCount`.
pub(crate) fn split_damage_share(base: u32, count: u32) -> u32 {
    base / count.max(1)
}

/// The pushback per hit: a second for the first, 200ms less per further hit, min 200.
/// upstream: `Spell::GetNextDelayAtDamageMsTime`.
pub(crate) fn pushback_ms(hits: u32) -> u32 {
    if hits < 5 { 1000 - hits * 200 } else { 200 }
}

/// Which recovery time `SPELLMOD_COOLDOWN` is applied to when starting a cooldown.
/// upstream: `Player::AddCooldown`'s recTime-else-categoryRecTime selection.
/// Which recovery times `SPELLMOD_COOLDOWN` trims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CooldownModTargets {
    /// The spell's own recovery time (`recTime`), when it is non-zero.
    pub(crate) recovery: bool,
    /// The category recovery time (`categoryRecTime`), when the spell has a category and the
    /// category has a recovery.
    pub(crate) category: bool,
}

/// Picks which recovery times `SPELLMOD_COOLDOWN` trims: the spell cooldown when set AND,
/// independently, the category cooldown when the spell belongs to a category that has one.
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddCooldown` (:20258-20269) —
/// `if (recTime) ApplySpellMod(…, recTime)` then a separate
/// `if (spellCategory && categoryRecTime) ApplySpellMod(…, categoryRecTime)`.
pub(crate) fn cooldown_mod_targets(
    recovery_ms: u32,
    category: u32,
    category_recovery_ms: u32,
) -> CooldownModTargets {
    CooldownModTargets {
        recovery: recovery_ms > 0,
        category: category != 0 && category_recovery_ms > 0,
    }
}

/// Whether a cast triggers the standard, haste-scalable global cooldown: the 1500ms category-133
/// GCD on a non-physical, non-ranged, non-ability spell. Only this GCD is shortened by casting
/// haste. upstream: `Player::AddGCD` (the `StartRecoveryCategory == 133 && gcdDuration == 1500 &&
/// DmgClass != MELEE/RANGED && !USES_RANGED_SLOT && !IS_ABILITY` guard).
pub(crate) fn is_standard_haste_gcd(spell: &spells::SpellTemplate, gcd: u32) -> bool {
    const SPELL_DAMAGE_CLASS_MELEE: u8 = 2;
    const SPELL_DAMAGE_CLASS_RANGED: u8 = 3;
    const SPELL_ATTR_USES_RANGED_SLOT: u32 = 0x0000_0002;
    const SPELL_ATTR_IS_ABILITY: u32 = 0x0000_0010;
    spell.start_recovery_category == 133
        && gcd == 1500
        && spell.dmg_class != SPELL_DAMAGE_CLASS_MELEE
        && spell.dmg_class != SPELL_DAMAGE_CLASS_RANGED
        && spell.attributes & SPELL_ATTR_USES_RANGED_SLOT == 0
        && spell.attributes & SPELL_ATTR_IS_ABILITY == 0
}

/// Scales the standard GCD by the caster's cast-speed multiplier and clamps it to `[1000, 1500]`.
/// upstream: `Player::AddGCD` (`gcdDuration *= UNIT_MOD_CAST_SPEED`, then `max(_, 1000)` /
/// `min(_, 1500)`). The reference's subsequent client-latency / map-diff subtraction is omitted:
/// the session RTT is not plumbed into world-core.
pub(crate) fn gcd_haste_clamp(gcd: u32, cast_speed_mult: f64) -> u32 {
    // `int32(float(gcd) * mult)` truncates toward zero — it does NOT round — and only then clamps.
    // `cast_speed_mult` and `gcd` are both non-negative, so the product is too. upstream:
    // Player::AddGCD.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "product is non-negative; truncation matches the oracle's int32 cast"
    )]
    let scaled = (f64::from(gcd) * cast_speed_mult) as u32;
    scaled.clamp(1000, 1500)
}

/// The helpful-threat coefficient a cast scales its assist threat by — `1.0` for everything except
/// the few scripts that lower it. Priest Dispel Magic (527/988) halves the threat its dispel assists
/// onto the target's attackers (`SetHelpfulThreatCoefficient(0.5)`). A static lookup mirrors the C++
/// `SpellScript::OnInit` calls, which only ever set a constant for a handful of spell ids. upstream:
/// `Spell::m_helpfulThreatCoeff` (default 1.0), set by `DispelMagicPriest::OnInit`.
pub(crate) fn helpful_threat_coefficient(spell_id: u32) -> f32 {
    match spell_id {
        // Dispel Magic (rank 1 / rank 2). upstream: `DispelMagicPriest::OnInit`.
        527 | 988 => 0.5,
        _ => 1.0,
    }
}

/// The victim's "resilience-like" riders on an incoming swing, as `(crit, hit)` percent:
/// `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` (187) / `_RANGED_CRIT_CHANCE` (188) shift the
/// attacker's crit chance, and `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` (184) /
/// `_RANGED_HIT_CHANCE` (185) its hit chance — upstream subtracts the latter from the miss chance,
/// so a negative amount makes the attacker miss MORE. `ranged` picks the pair a shot reads
/// (188/185) over the pair a swing reads (187/184); the two sets never mix.
///
/// The 1.12 carriers are Sleight of Hand (30892/30893, `−1`/`−2` crit taken from both) and
/// Heightened Senses (30894/30895, `−2`/`−4` ranged hit taken).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCritTakenChance` (the melee/ranged
/// `dmgClass` switch) + `Unit::CalculateEffectiveMissChance`
/// (`chance -= victim->GetTotalAuraModifier(ranged ? … RANGED_HIT_CHANCE : … MELEE_HIT_CHANCE)`).
pub(crate) fn attacker_chance_riders(victim: &[auras::ActiveAura], ranged: bool) -> (i32, i32) {
    /// `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE`. upstream: SpellAuraDefines.h.
    const ATTACKER_MELEE_HIT: u32 = 184;
    /// `SPELL_AURA_MOD_ATTACKER_RANGED_HIT_CHANCE`.
    const ATTACKER_RANGED_HIT: u32 = 185;
    /// `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE`.
    const ATTACKER_MELEE_CRIT: u32 = 187;
    /// `SPELL_AURA_MOD_ATTACKER_RANGED_CRIT_CHANCE`.
    const ATTACKER_RANGED_CRIT: u32 = 188;
    let (crit_kind, hit_kind) = if ranged {
        (ATTACKER_RANGED_CRIT, ATTACKER_RANGED_HIT)
    } else {
        (ATTACKER_MELEE_CRIT, ATTACKER_MELEE_HIT)
    };
    victim.iter().flat_map(|aura| &aura.modifiers).fold(
        (0, 0),
        |(crit, hit), &(kind, _, amount)| {
            if kind == crit_kind {
                (crit + amount, hit)
            } else if kind == hit_kind {
                (crit, hit + amount)
            } else {
                (crit, hit)
            }
        },
    )
}

/// The quiver/ammo-pouch ranged haste that applies: the single HIGHEST
/// `SPELL_AURA_MOD_RANGED_AMMO_HASTE` (141) amount among the auras whose source spell fits the
/// equipped ranged `weapon`. A hunter carrying two quivers gets the better one, never their sum —
/// upstream keeps one `m_highestAmmoMod` and swaps the attack-time percent mod when a bigger one
/// arrives. A spell with `EquippedItemClass == -1` is unrestricted; every real carrier (the six
/// bow `Haste` ranks 14824…14829 and the six gun/crossbow ranks 29413…29418) names its weapon
/// class, so an unfitting quiver contributes nothing.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleRangedAmmoHaste`
/// (`Player::GetHighestAmmoMod` + `Item::IsFitToSpellRequirements`).
pub(crate) fn ranged_ammo_haste<'s>(
    auras: &[auras::ActiveAura],
    weapon: Option<&entities::OwnedItem>,
    spell: impl Fn(u32) -> Option<&'s spells::SpellTemplate>,
) -> i32 {
    /// `SPELL_AURA_MOD_RANGED_AMMO_HASTE`. upstream: SpellAuraDefines.h.
    const MOD_RANGED_AMMO_HASTE: u32 = 141;
    auras
        .iter()
        .filter_map(|aura| {
            let amount: i32 = aura
                .modifiers
                .iter()
                .filter(|&&(kind, _, _)| kind == MOD_RANGED_AMMO_HASTE)
                .map(|&(_, _, amount)| amount)
                .sum();
            if amount == 0 {
                return None;
            }
            let fits = spell(aura.spell).is_some_and(|spell| {
                spell.equipped_item_class == -1
                    || weapon.is_some_and(|w| item_fits_spell_requirements(w, spell))
            });
            fits.then_some(amount)
        })
        .max()
        .unwrap_or(0)
}

/// The combined attack-time multiplier of a set of `MOD_ATTACKSPEED`(9) / `MOD_MELEE_HASTE`(138)
/// aura amounts. Each aura scales the swing time independently — a positive (haste) amount `v`
/// divides the timer by `(100 + v) / 100`, a negative (slow) amount multiplies it by
/// `(100 - v) / 100` — so two +30% haste auras give `0.769² ≈ 0.592`, not the `0.625` an additive
/// sum would. The identity for an empty set is `1.0`.
/// upstream: `Unit::ApplyAttackTimePercentMod` -> `ApplyPercentModFloatVar` (Util.h).
pub(crate) fn attack_haste_mult(amounts: impl IntoIterator<Item = i32>) -> f64 {
    amounts.into_iter().fold(1.0_f64, |mult, amount| {
        // ApplyAttackTimePercentMod: val > 0 divides the timer (faster), val < 0 multiplies it
        // (slower). Both branches feed a non-negative percent into ApplyPercentModFloatVar, so the
        // `val == -100` guard there is unreachable here.
        if amount > 0 {
            mult * 100.0 / (100.0 + f64::from(amount))
        } else {
            mult * (100.0 - f64::from(amount)) / 100.0
        }
    })
}

/// Applies a haste/slow multiplier to a base swing time (ms), truncating toward zero.
/// upstream: `Unit::ApplyAttackTimePercentMod` (the rescaled `UNIT_FIELD_BASEATTACKTIME`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "swing times are small positive millisecond counts; the product stays in range"
)]
pub(crate) fn scaled_swing_ms(base_ms: u64, mult: f64) -> u64 {
    (base_ms as f64 * mult) as u64
}

/// Folds the melee done/taken bonus arms onto a (post-AP-rider, post-off-hand) `weapon` swing:
/// `(weapon + DoneTotal) × DoneTotalMod`, then `(… + TakenFlat) × TakenTotalMod`, flooring at 0 at
/// each stage. `done_total` is the done flat already scaled by the hand's `TOTAL_PCT` (see
/// `MapState::melee_bonus_damage`). upstream: `Unit::MeleeDamageBonusDone`/`MeleeDamageBonusTaken`
/// (`(int32(pdamage) + DoneTotal) * DoneTotalMod`, `tmpDamage > 0 ? … : 0`).
pub(crate) fn melee_bonus_value(
    weapon: f64,
    done_total: f64,
    done_mult: f64,
    taken_flat: i32,
    taken_mult: f64,
) -> f64 {
    let done = (weapon + done_total).max(0.0) * done_mult;
    ((done + f64::from(taken_flat)).max(0.0) * taken_mult).max(0.0)
}

/// The white-swing attack-power rider: `max(0, ap) / 14 × speed`. `ap` is the unit's total melee
/// attack power as `GetTotalAttackPowerValue` returns it — base + `MOD_ATTACK_POWER` flat auras,
/// scaled by the `MOD_ATTACK_POWER_PCT` (166) multiplier inside [`World::total_melee_attack_power`]
/// (via [`ap_pct_mult`]) — plus the target-specific melee AP-bonus auras, clamped at 0.
/// upstream: `Player::CalculateMinMaxDamage` (`GetTotalAttackPowerValue(...)/14 × GetAPMultiplier`).
pub(crate) fn attack_power_rider(ap: f32, speed: f32) -> f32 {
    ap.max(0.0) / 14.0 * speed
}

/// Whether an ammo item (class/subclass) feeds the equipped ranged weapon: arrows for bows and
/// crossbows, bullets for guns. Thrown and wand weapons take no ammo. upstream:
/// `Player::CheckAmmoCompatibility` (the weapon-subclass switch over `ITEM_SUBCLASS_ARROW/BULLET`).
pub(crate) fn ammo_compatible(weapon_subclass: u8, ammo_class: u8, ammo_subclass: u8) -> bool {
    /// `ITEM_CLASS_PROJECTILE`.
    const ITEM_CLASS_PROJECTILE: u8 = 6;
    /// `ITEM_SUBCLASS_ARROW` / `ITEM_SUBCLASS_BULLET`.
    const SUBCLASS_ARROW: u8 = 2;
    const SUBCLASS_BULLET: u8 = 3;
    /// Weapon subclasses: bow / gun / crossbow. upstream: ItemPrototype.h.
    const WEAPON_BOW: u8 = 2;
    const WEAPON_GUN: u8 = 3;
    const WEAPON_CROSSBOW: u8 = 18;
    if ammo_class != ITEM_CLASS_PROJECTILE {
        return false;
    }
    match weapon_subclass {
        WEAPON_BOW | WEAPON_CROSSBOW => ammo_subclass == SUBCLASS_ARROW,
        WEAPON_GUN => ammo_subclass == SUBCLASS_BULLET,
        _ => false,
    }
}

/// Whether a ranged weapon draws ammo from the quiver/pouch: bows, guns and crossbows do; wands
/// and thrown weapons do not (a thrown weapon spends itself, and a wand spends nothing).
/// upstream: the `ITEM_SUBCLASS_WEAPON_GUN/BOW/CROSSBOW` arm of `Spell::CheckCast`'s ammo check,
/// which is the only one that consults `PLAYER_AMMO_ID`.
pub(crate) fn ranged_weapon_draws_ammo(weapon_subclass: u8) -> bool {
    /// Weapon subclasses: bow / gun / crossbow. upstream: ItemPrototype.h.
    const WEAPON_BOW: u8 = 2;
    const WEAPON_GUN: u8 = 3;
    const WEAPON_CROSSBOW: u8 = 18;
    matches!(weapon_subclass, WEAPON_BOW | WEAPON_GUN | WEAPON_CROSSBOW)
}

/// Total attack power after the `MOD_ATTACK_POWER_PCT` (166) multiplier: `flat.max(0) × mult`.
/// The clamp precedes the multiply, exactly as `GetTotalAttackPowerValue` clamps `ap` to `>= 0`
/// before scaling by `(1 + UNIT_FIELD_ATTACK_POWER_MULTIPLIER)`. A non-positive product (a
/// stacked −100% AP debuff) floors to 0. upstream: `Unit::GetTotalAttackPowerValue`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "AP and the percent product are small bounded values, well inside f32 precision"
)]
pub(crate) fn ap_pct_mult(flat: f32, mult: f64) -> f32 {
    if mult <= 0.0 {
        return 0.0;
    }
    (f64::from(flat.max(0.0)) * mult) as f32
}

/// Applies the `UNIT_MOD_DAMAGE_* TOTAL_PCT` product to one end of a weapon swing: `damage × mult`,
/// flooring a non-positive product to 0 (mirroring `GetModifierValue` for a `TOTAL_PCT <= 0` slot).
/// upstream: `Player::CalculateMinMaxDamage` (`* total_pct`) + `Unit::GetModifierValue`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the swing and percent product are small bounded values, well inside f32 precision"
)]
pub(crate) fn pct_mult_damage(damage: f32, mult: f64) -> f32 {
    if mult <= 0.0 {
        return 0.0;
    }
    (f64::from(damage) * mult) as f32
}

/// The weapon-damage roll at the bottom of `Unit::CalculateDamage`: the float band is put in order,
/// a zero top end becomes 5, and BOTH ends are truncated to whole points before an inclusive
/// uniform integer roll — `urand((uint32)min_damage, (uint32)max_damage)`. A band of 10.9..20.9
/// therefore rolls 10..=20, never 21, and every whole value in it is equally likely.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateDamage` (:2794-2801)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "upstream's `(uint32)` casts truncate toward zero; a negative end saturates at 0"
)]
pub(crate) fn calculate_damage_roll(min: f32, max: f32, rng: &mut impl rand::Rng) -> u32 {
    let (min, max) = if min > max { (max, min) } else { (min, max) };
    let max = if max == 0.0 { 5.0 } else { max };
    let (low, high) = (min as u32, max as u32);
    rng.random_range(low..=high.max(low))
}

/// Raw rage (stored ×10) gained from a `damage`-point melee hit at `level`: the level-scaled
/// conversion gives 7.5× when dealing the hit and 2.5× when taking it, ×1.3 under Berserker Rage.
/// upstream: `Player::RewardRage`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rage conversion is a small level-scaled float; the product stays well inside u32"
)]
pub(crate) fn rage_from_damage(level: u8, damage: u32, dealt: bool, berserker: bool) -> u32 {
    let level = f64::from(level);
    let conversion = 0.009_110_783_6 * level * level + 3.225_598_133 * level + 4.265_291_1;
    let factor = if dealt { 7.5 } else { 2.5 } * if berserker { 1.3 } else { 1.0 };
    (f64::from(damage) / conversion * factor * 10.0) as u32
}

/// Fall damage for a `z_diff`-yard drop with `safe_fall` yards of `SPELL_AURA_SAFE_FALL` (144)
/// height reduction: `(0.018·(z_diff − safe_fall) − 0.2426) · maxHealth · rate`.
///
/// The 14.57-yard entry gate and the curve take **different** arguments upstream: the gate tests the
/// RAW drop, the curve the reduced one. So a Safe Fall rogue who clears the gate still takes the
/// sliver of damage the reduced height leaves — collapsing the two into one pre-subtracted value
/// would wrongly deal 0 in the band where the reduced height falls between the curve's root
/// (0.2426 / 0.018 ≈ 13.48 yd) and the 14.57 gate.
///
/// The rate is folded into the single truncation of the full product, then the result is clamped to
/// `[0, maxHealth]` — matching the oracle, which does `(uint32)(damageperc * maxHealth * rate)` and
/// only afterwards caps at maxHealth. upstream: `Player::HandleFall`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "fall damage is a small fraction of max health; the product stays inside u32"
)]
pub(crate) fn fall_damage(z_diff: f32, safe_fall: i32, max_health: u32, rate: f32) -> u32 {
    /// Below this raw drop there is no fall at all. upstream: the `z_diff >= 14.57f` gate, which
    /// reads the RAW height. It is a separate constant, NOT the curve's root: the curve crosses
    /// zero at 0.2426 / 0.018 ≈ 13.48 yd (upstream's "resolving damageperc formula below to 0"
    /// comment is wrong), so a raw 13.48..14.57 yd drop would have a small positive curve value
    /// and is still no fall.
    const FALL_DAMAGE_FLOOR: f32 = 14.57;
    if z_diff < FALL_DAMAGE_FLOOR {
        return 0;
    }
    let damage_perc = 0.018 * (z_diff - safe_fall as f32) - 0.2426;
    if damage_perc <= 0.0 {
        return 0;
    }
    ((damage_perc * max_health as f32 * rate) as u32).min(max_health)
}

/// The fixed weapon speed a normalized-weapon ability uses for its attack-power rider, by the
/// weapon's inventory type and subclass: 2H 3.3s, ranged/thrown 2.8s, dagger 1.7s, else 2.4s.
/// upstream: `Unit::GetAPMultiplier` (normalized branch).
pub(crate) fn normalized_weapon_speed(inventory_type: u8, item_subclass: u8) -> f32 {
    /// `INVTYPE_2HWEAPON`.
    const INVTYPE_2HWEAPON: u8 = 17;
    /// `INVTYPE_RANGED` / `INVTYPE_THROWN` / `INVTYPE_RANGEDRIGHT`.
    const INVTYPE_RANGED: u8 = 15;
    const INVTYPE_THROWN: u8 = 25;
    const INVTYPE_RANGEDRIGHT: u8 = 26;
    /// `ITEM_SUBCLASS_WEAPON_DAGGER`.
    const SUBCLASS_DAGGER: u8 = 15;
    match inventory_type {
        INVTYPE_2HWEAPON => 3.3,
        INVTYPE_RANGED | INVTYPE_THROWN | INVTYPE_RANGEDRIGHT => 2.8,
        _ if item_subclass == SUBCLASS_DAGGER => 1.7,
        _ => 2.4,
    }
}

/// The share of a creature's max health dealt by units outside its tapper's group, clamped to
/// `[0, 1]`. Feeds the kill-XP damage modifier. upstream: `GetModifierXpBasedOnDamageReceived`.
pub(crate) fn damage_fraction(damage_by_others: u32, max_health: u32) -> f32 {
    if max_health == 0 || damage_by_others == 0 {
        return 0.0;
    }
    (to_f32_count(damage_by_others as usize) / to_f32_count(max_health as usize)).min(1.0)
}

/// `WorldObject::IsInRange(..., combat = true)` for `EVENT_T_RANGE`: the combat `sizefactor`
/// (`boundingRadius(self) + boundingRadius(victim)`) widens both bounds, the min bound is only
/// enforced when `min > 0`, and both comparisons are strict `<` (so the victim is "in range"
/// only inside the widened max, never exactly on it). `distsq` is the squared 3D distance.
///
/// upstream: `WorldObject::IsInRange` (Object.cpp).
pub(crate) fn in_combat_range(distsq: f32, min: f32, max: f32, sizefactor: f32) -> bool {
    if min > 0.0 {
        let mindist = min + sizefactor;
        if distsq < mindist * mindist {
            return false;
        }
    }
    let maxdist = max + sizefactor;
    distsq < maxdist * maxdist
}

/// The multiplicative factor a threat-percent modifier applies (`-50` → 0.5, `+50` → 1.5),
/// floored so stacked reductions cannot invert threat. upstream: `ThreatManager::
/// modifyThreatPercent`'s `threat = threat * (100 + percent) / 100` with the negative-clamp.
pub(crate) fn threat_percent_factor(percent: i32) -> f32 {
    to_f32_mod((100 + percent).max(0)) / 100.0
}

/// The taunter's new threat: exactly the current highest threat on the list, `0.0` on an empty
/// list. Taunt forces the victim via the override, so the taunter is set EQUAL to the top — never
/// above it — and a previously-tied top-threat unit can reclaim aggro once the forced state lapses.
///
/// upstream: `Spell::EffectTaunt` — `addedThreat = GetHighestThreat() - getThreat(m_caster)`, so
/// after `addThreatDirectly` the taunter's threat equals `GetHighestThreat()`.
pub(crate) fn highest_threat(threats: impl IntoIterator<Item = f32>) -> f32 {
    threats.into_iter().reduce(f32::max).unwrap_or(0.0)
}

/// Whether a spell whose damage `school` index and recovery times are given should have its
/// cooldown cleared by a school-mask reset like Mage Cold Snap — its school (`1 << school`) overlaps
/// `school_mask` and it carries a real cooldown. The pure core of
/// [`MapState::reset_cooldowns_by_school`]. upstream: Cold Snap's `RemoveSomeCooldown` predicate
/// (`GetSpellSchoolMask(&e) & mask && GetSpellRecoveryTime(&e) > 0`).
///
/// "A real cooldown" is upstream's `GetSpellRecoveryTime` — `max(RecoveryTime,
/// CategoryRecoveryTime)`, NOT the spell recovery alone. Cold Snap's headline target, Frost Nova
/// (122), has no spell recovery at all: its 25 s wait is the category-35 recovery, so gating on
/// `recovery_time` would have Cold Snap skip it.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `GetSpellRecoveryTime`
pub(crate) fn cooldown_matches_school(
    school: u8,
    recovery_time: u32,
    category_recovery_ms: u32,
    school_mask: u32,
) -> bool {
    recovery_time.max(category_recovery_ms) > 0 && (1u32 << school) & school_mask != 0
}

/// Whether a creature would aggro a target on sight, from the three facts that decide it: the target
/// is `noticeable` (alive and not feigning death — the on-sight guards), is `attackable` (faction +
/// flags), and is an `enemy`. The pure core of [`ScriptCtx::can_attack_on_sight`]. upstream:
/// `Unit::CanAttackOnSight` (the feign-death / alive guards + `CanAttack(target) && IsEnemy(target)`).
pub(crate) fn can_attack_on_sight_decision(
    noticeable: bool,
    attackable: bool,
    enemy: bool,
) -> bool {
    noticeable && attackable && enemy
}

/// Whether one player-controlled unit may open an attack on another, from the three facts that
/// admit it: they share a `duel`, the target is PvP-`flagged`, or `both_ffa` carry the
/// free-for-all flag (Gurubashi arena). Hostile factions alone never admit player-vs-player
/// combat — an unflagged enemy player is untouchable, which is exactly what makes a Normal (PvE)
/// realm PvE. The pure core of the player-vs-player arms of `can_attack` (spells),
/// `can_player_attack` (melee), and the `units_near_los` hostile scan. upstream: `Unit::CanAttack`
/// (`Relations.cpp`) — the duel-team / `unitPlayer->IsPvP()` / `IsPvPFreeForAll` admits left once
/// `IsFriend` rejected.
pub(crate) fn pvp_attack_admits(duel: bool, flagged: bool, both_ffa: bool) -> bool {
    duel || flagged || both_ffa
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `urand((uint32)min, (uint32)max)`: both ends truncate, the roll is a whole number in the
    /// truncated band, and a zero top end rolls up to 5.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateDamage` (:2794-2801)
    #[test]
    fn the_damage_roll_truncates_both_ends_of_the_band() {
        let mut rng = rand::rng();
        for _ in 0..200 {
            let roll = calculate_damage_roll(10.9, 20.9, &mut rng);
            assert!(
                (10..=20).contains(&roll),
                "10.9..20.9 rolls 10..=20, got {roll}"
            );
        }
        assert_eq!(calculate_damage_roll(10.6, 10.6, &mut rng), 10);
        assert_eq!(
            calculate_damage_roll(7.9, 7.2, &mut rng),
            7,
            "the band is put in order"
        );
        for _ in 0..50 {
            assert!(
                calculate_damage_roll(0.0, 0.0, &mut rng) <= 5,
                "max 0 becomes 5"
            );
        }
    }

    #[test]
    fn split_damage_divides_evenly_across_targets() {
        // Arrange / Act: Meteor's 1000 rolled damage struck four targets.
        let share = split_damage_share(1000, 4);

        // Assert: each target takes a quarter (integer division, like the upstream `damage /= count`).
        assert_eq!(share, 250);
    }

    #[test]
    fn split_damage_leaves_a_single_target_whole() {
        // Arrange / Act: a non-split cast (or a one-target Meteor) keeps the full amount.
        let one = split_damage_share(1000, 1);
        let none = split_damage_share(1000, 0);

        // Assert: a count of 1 (and the degenerate 0) is a no-op.
        assert_eq!(one, 1000);
        assert_eq!(none, 1000);
    }

    #[test]
    fn aggro_on_sight_needs_a_noticeable_attackable_enemy() {
        // Act / Assert: a noticeable (alive, un-feigning), attackable enemy aggros on sight.
        assert!(can_attack_on_sight_decision(true, true, true));
        // Any one fact failing denies it.
        assert!(!can_attack_on_sight_decision(false, true, true)); // dead or feigning
        assert!(!can_attack_on_sight_decision(true, false, true)); // not attackable
        assert!(!can_attack_on_sight_decision(true, true, false)); // not an enemy
    }

    #[test]
    fn unflagged_enemy_faction_player_is_not_a_pvp_target() {
        // Act / Assert: hostile factions alone admit nothing — the graveyard res loop's driver
        // was exactly this case reading as attackable.
        assert!(!pvp_attack_admits(false, false, false));
    }

    #[test]
    fn duel_flag_or_mutual_ffa_each_admit_a_pvp_attack() {
        // Act / Assert: any one admit suffices — a duel partner, a PvP-flagged target, or two
        // free-for-all players.
        assert!(pvp_attack_admits(true, false, false));
        assert!(pvp_attack_admits(false, true, false));
        assert!(pvp_attack_admits(false, false, true));
    }

    #[test]
    fn threat_percent_factor_reduces_and_amplifies_threat() {
        // Arrange / Act / Assert: a -50% drop halves, a +50% boost multiplies by 1.5.
        assert!((threat_percent_factor(-50) - 0.5).abs() < f32::EPSILON);
        assert!((threat_percent_factor(50) - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn threat_percent_factor_wipes_to_zero_at_minus_hundred() {
        // Arrange / Act
        let factor = threat_percent_factor(-100);
        // Assert: -100% (the DoResetThreat / Gahz'ranka reset) zeroes the list.
        assert!(factor.abs() < f32::EPSILON);
    }

    #[test]
    fn threat_percent_factor_floors_at_zero_below_minus_hundred() {
        // Arrange / Act: an over-reduction cannot invert threat into a negative factor.
        let factor = threat_percent_factor(-250);
        // Assert
        assert!(factor.abs() < f32::EPSILON);
    }

    /// The victim-side "resilience-like" auras: `SPELL_AURA_MOD_ATTACKER_MELEE_CRIT_CHANCE` (187)
    /// and its ranged twin (188) shift the attacker's crit chance, while
    /// `SPELL_AURA_MOD_ATTACKER_MELEE_HIT_CHANCE` (184) and `_RANGED_` (185) shift the attacker's
    /// hit chance (upstream subtracts them from the miss chance, so a negative amount makes the
    /// attacker miss MORE). The 1.12 carriers are Sleight of Hand (30892/30893, `−1`/`−2` crit
    /// taken from melee and ranged alike) and Heightened Senses (30894/30895, `−2`/`−4` ranged hit
    /// taken). The melee and ranged sets never mix: a shot reads 188/185, a swing 187/184.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCritTakenChance` +
    /// `Unit::CalculateEffectiveMissChance` (the `chance -= victim->GetTotalAuraModifier(...)` line).
    #[test]
    fn victim_auras_shift_the_attackers_crit_and_hit() {
        const ATTACKER_MELEE_HIT: u32 = 184;
        const ATTACKER_RANGED_HIT: u32 = 185;
        const ATTACKER_MELEE_CRIT: u32 = 187;
        const ATTACKER_RANGED_CRIT: u32 = 188;
        let aura = |kind: u32, amount: i32| auras::ActiveAura {
            effect_mask: crate::spells::ALL_EFFECTS,
            spell: 30892,
            caster: shared::ObjectGuid::from_high_counter(shared::HighGuid::Player, 1),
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
        };

        // Sleight of Hand rank 2: −2 crit taken from both melee and ranged.
        let sleight = [
            aura(ATTACKER_MELEE_CRIT, -2),
            aura(ATTACKER_RANGED_CRIT, -2),
        ];
        assert_eq!(attacker_chance_riders(&sleight, false), (-2, 0));
        assert_eq!(attacker_chance_riders(&sleight, true), (-2, 0));

        // Heightened Senses rank 2: −4 to an incoming RANGED attacker's hit chance only.
        let senses = [aura(ATTACKER_RANGED_HIT, -4)];
        assert_eq!(attacker_chance_riders(&senses, true), (0, -4));
        assert_eq!(
            attacker_chance_riders(&senses, false),
            (0, 0),
            "a ranged-only aura must not touch a melee swing"
        );

        // The melee hit twin, and a victim with no such auras at all.
        let melee_hit = [aura(ATTACKER_MELEE_HIT, 5)];
        assert_eq!(attacker_chance_riders(&melee_hit, false), (0, 5));
        assert_eq!(attacker_chance_riders(&[], false), (0, 0));
    }

    #[test]
    fn only_bows_guns_and_crossbows_draw_ammo() {
        const BOW: u8 = 2;
        const GUN: u8 = 3;
        const THROWN: u8 = 16;
        const CROSSBOW: u8 = 18;
        const WAND: u8 = 19;
        assert!(ranged_weapon_draws_ammo(BOW));
        assert!(ranged_weapon_draws_ammo(GUN));
        assert!(ranged_weapon_draws_ammo(CROSSBOW));
        // A thrown weapon spends itself and a wand spends nothing, so neither consults the
        // selected ammo — a bot carrying one must never be blocked from shooting for want of it.
        assert!(!ranged_weapon_draws_ammo(THROWN));
        assert!(!ranged_weapon_draws_ammo(WAND));
    }

    #[test]
    fn ammo_matches_only_its_weapon_family() {
        const PROJECTILE: u8 = 6;
        const ARROW: u8 = 2;
        const BULLET: u8 = 3;
        const BOW: u8 = 2;
        const GUN: u8 = 3;
        const CROSSBOW: u8 = 18;
        const WAND: u8 = 19;
        // Arrows feed bows and crossbows; bullets feed guns.
        assert!(ammo_compatible(BOW, PROJECTILE, ARROW));
        assert!(ammo_compatible(CROSSBOW, PROJECTILE, ARROW));
        assert!(ammo_compatible(GUN, PROJECTILE, BULLET));
        // Cross-family ammo never matches.
        assert!(
            !ammo_compatible(GUN, PROJECTILE, ARROW),
            "a gun cannot fire arrows"
        );
        assert!(
            !ammo_compatible(BOW, PROJECTILE, BULLET),
            "a bow cannot fire bullets"
        );
        // A wand takes no ammo, and a non-projectile item is never ammo.
        assert!(!ammo_compatible(WAND, PROJECTILE, ARROW));
        assert!(
            !ammo_compatible(BOW, 2, ARROW),
            "a non-projectile class is not ammo"
        );
    }

    #[test]
    fn spellmod_cooldown_mods_recovery_and_category_independently() {
        // upstream: Player::AddCooldown (Player.cpp:20258-20269) — two separate `if`s, so a spell
        // with both a recovery and a category recovery has BOTH trimmed by SPELLMOD_COOLDOWN.
        assert_eq!(
            cooldown_mod_targets(30_000, 7, 12_000),
            CooldownModTargets {
                recovery: true,
                category: true,
            }
        );
    }

    #[test]
    fn spellmod_cooldown_targets_only_what_is_set() {
        // Only a spell cooldown: the mod trims the recovery.
        assert_eq!(
            cooldown_mod_targets(30_000, 0, 12_000),
            CooldownModTargets {
                recovery: true,
                category: false,
            }
        );
        // No spell cooldown but a real category cooldown: the mod trims the category time.
        assert_eq!(
            cooldown_mod_targets(0, 7, 12_000),
            CooldownModTargets {
                recovery: false,
                category: true,
            }
        );
        // No spell cooldown and no usable category: nothing to mod.
        let neither = CooldownModTargets {
            recovery: false,
            category: false,
        };
        assert_eq!(cooldown_mod_targets(0, 0, 12_000), neither);
        assert_eq!(cooldown_mod_targets(0, 7, 0), neither);
    }

    #[test]
    fn gcd_haste_clamp_shortens_within_bounds_and_floors_at_1000() {
        // A 20% cast-speed haste (mult 0.8) trims 1500 to 1200, inside the [1000, 1500] band.
        assert_eq!(gcd_haste_clamp(1500, 0.8), 1200);
        // Heavy haste never drops the GCD below 1000.
        assert_eq!(gcd_haste_clamp(1500, 0.5), 1000);
        // A slow never lifts it above 1500.
        assert_eq!(gcd_haste_clamp(1500, 1.5), 1500);
        // No haste leaves the standard GCD untouched.
        assert_eq!(gcd_haste_clamp(1500, 1.0), 1500);
        // The scale truncates toward zero (the oracle's int32 cast), it does not round:
        // ⌊1500 · 0.7677⌋ = ⌊1151.55⌋ = 1151 (rounding would give 1152).
        assert_eq!(gcd_haste_clamp(1500, 0.7677), 1151);
    }

    #[test]
    fn only_the_standard_1500_category_133_gcd_is_haste_scaled() {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.start_recovery_category = 133;
        // A 1500ms instant nuke (no melee/ranged/ability flags) is the standard haste GCD.
        assert!(is_standard_haste_gcd(&spell, 1500));
        // A melee ability's GCD is never haste-scaled.
        spell.dmg_class = 2;
        assert!(!is_standard_haste_gcd(&spell, 1500));
        // A non-1500 or non-133 GCD is never haste-scaled either.
        spell.dmg_class = 0;
        assert!(!is_standard_haste_gcd(&spell, 1000));
        spell.start_recovery_category = 0;
        assert!(!is_standard_haste_gcd(&spell, 1500));
    }

    #[test]
    fn taunt_sets_the_taunter_to_the_current_top_threat_not_above_it() {
        // Arrange: a threat list where the tank holds 1000 and another foe 600.
        let list = [1000.0_f32, 600.0];

        // Act: the value the taunter is set to.
        let value = highest_threat(list);

        // Assert: exactly the top — never 1% above, never floored to 1.0.
        assert!((value - 1000.0).abs() < f32::EPSILON);
    }

    #[test]
    fn taunt_on_an_empty_threat_list_leaves_the_taunter_at_zero() {
        // upstream: GetHighestThreat() = 0 on an empty list, so addedThreat = 0.
        let value = highest_threat(std::iter::empty());

        assert!(value.abs() < f32::EPSILON, "no 1.0 floor on an empty list");
    }

    #[test]
    fn attack_power_aura_raises_white_swing_range() {
        // Arrange: a 50 base attack power, a 2.6s main-hand, and a Battle-Shout-style +232 AP aura
        // (the total melee AP rider folds MOD_ATTACK_POWER into the base, as the paperdoll does).
        let speed = 2.6_f32;
        let unbuffed = attack_power_rider(50.0, speed);
        let battle_shout = 232.0;

        // Act: the buffed rider rides the higher total attack power.
        let buffed = attack_power_rider(50.0 + battle_shout, speed);

        // Assert: +232 AP at 2.6s adds 232/14×2.6 ≈ +43.1 to both ends of the swing range.
        assert!(
            buffed > unbuffed,
            "a +AP aura must raise the white-swing AP rider"
        );
        assert!((buffed - unbuffed - 232.0 / 14.0 * speed).abs() < 1e-4);
    }

    #[test]
    fn attack_power_rider_clamps_negative_to_zero() {
        // Arrange/Act: a level-1 caster with str 9 yields AP −1; the rider must not shave the roll.
        // upstream: GetTotalAttackPowerValue `if (ap < 0) return 0`.
        let rider = attack_power_rider(-1.0, 2.0);

        // Assert
        assert!(
            rider.abs() < 1e-9,
            "a negative attack power feeds a 0 rider, never negative"
        );
    }

    #[test]
    fn stacked_haste_auras_multiply_onto_the_swing_timer() {
        // Arrange: two +30% melee haste auras on a 1000 ms base swing.
        let amounts = [30, 30];

        // Act: each aura divides the timer independently (100/130 ×100/130 ≈ 0.592).
        let mult = attack_haste_mult(amounts);

        // Assert: ≈0.592·base, NOT the 0.625·base an additive sum (100/160) would give.
        assert!(
            (mult - 0.5917).abs() < 1e-3,
            "two +30% haste auras compound (got {mult})"
        );
        assert_eq!(scaled_swing_ms(1000, mult), 591);
        assert_ne!(scaled_swing_ms(1000, mult), 625);
    }

    #[test]
    fn single_haste_aura_matches_the_additive_magnitude() {
        // Arrange: one +30% haste aura, and a single +30% slow (negative).
        // Act/Assert: a single positive aura is identical to the old `base*100/(v+100)`.
        let haste = attack_haste_mult([30]);
        assert!(
            (haste - 100.0 / 130.0).abs() < 1e-9,
            "single haste unchanged"
        );
        assert_eq!(scaled_swing_ms(1000, haste), 769);

        // A single slow aura lengthens the swing: (100 - (-20))/100 = 1.2.
        let slow = attack_haste_mult([-20]);
        assert!((slow - 1.2).abs() < 1e-9, "single slow lengthens the swing");
        assert_eq!(scaled_swing_ms(1000, slow), 1200);

        // The empty set is the identity.
        assert!((attack_haste_mult(std::iter::empty()) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn rage_from_damage_scales_with_role_and_level() {
        // Level 60, 100 damage: conversion ≈ 230.6, dealt 7.5× → ⌊100/230.6·75⌋ = 32 raw rage.
        assert_eq!(rage_from_damage(60, 100, true, false), 32);
        // Taking the same hit gives a third of that (2.5×) → 10.
        assert_eq!(rage_from_damage(60, 100, false, false), 10);
        // Berserker Rage boosts the taken case by 30% → ⌊10.84·1.3⌋ = 14.
        assert_eq!(rage_from_damage(60, 100, false, true), 14);
        // A landed hit always yields some rage.
        assert!(rage_from_damage(10, 50, true, false) > 0);
    }

    #[test]
    fn fall_damage_floors_then_scales_with_height() {
        // Below the 14.57-yard gate there is no damage — even at 14.5, where the curve itself is
        // still positive (0.018·14.5 − 0.2426 = 0.0184; it only crosses zero at ≈13.48).
        assert_eq!(fall_damage(14.0, 0, 1000, 1.0), 0);
        assert_eq!(fall_damage(14.5, 0, 1000, 1.0), 0);
        // 30-yard drop: ⌊(0.018·30 − 0.2426)·1000·1.0⌋ = ⌊297.4⌋ = 297.
        assert_eq!(fall_damage(30.0, 0, 1000, 1.0), 297);
        // A huge drop is clamped to max health.
        assert_eq!(fall_damage(1000.0, 0, 1000, 1.0), 1000);
    }

    #[test]
    fn fall_damage_folds_the_rate_into_a_single_truncation() {
        // The rate is part of the truncated product: ⌊(0.018·30 − 0.2426)·1000·2.0⌋ = ⌊594.8⌋ = 594.
        assert_eq!(fall_damage(30.0, 0, 1000, 2.0), 594);
        // The clamp is applied AFTER the rate, so an above-1.0 rate can never exceed maxHealth. The
        // old path clamped the pre-rate value to maxHealth and only then multiplied, which could
        // overshoot — a near-lethal fall × 10.0 would have reported far above maxHealth.
        assert_eq!(fall_damage(30.0, 0, 1000, 10.0), 1000);
    }

    /// The 14.57 entry gate reads the RAW drop while the curve reads the REDUCED one — two
    /// different arguments in `Player::HandleFall` (:19745 vs :19752). The band between them is the
    /// whole test: a 31.5 yd drop with 17 yd of Safe Fall clears the gate on 31.5 and then runs the
    /// curve on 14.5, which is BELOW 14.57 and still positive.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::HandleFall`
    #[test]
    fn safe_fall_shortens_the_curve_without_lowering_the_entry_gate() {
        // ⌊(0.018·(31.5−17) − 0.2426)·4000⌋ = ⌊73.6⌋ = 73 — not the unreduced 1297, and not 0.
        assert_eq!(fall_damage(31.5, 17, 4000, 1.0), 73);
        assert_eq!(fall_damage(31.5, 0, 4000, 1.0), 1297);
        // A reduction big enough to take the curve negative deals nothing.
        assert_eq!(fall_damage(31.5, 34, 4000, 1.0), 0);
        // The curve's own root is 0.2426 / 0.018 ≈ 13.48, not the gate's 14.57: a reduced height
        // of 13.5 is just above it (⌊0.0004·4000⌋ = 1), 13.4 is just below it.
        assert_eq!(fall_damage(31.5, 18, 4000, 1.0), 1);
        assert_eq!(fall_damage(31.4, 18, 4000, 1.0), 0);
        // The gate is still the raw drop: 14.0 raw is no fall at all, even with a NEGATIVE
        // reduction that would otherwise push the curve positive.
        assert_eq!(fall_damage(14.0, -100, 4000, 1.0), 0);
    }

    #[test]
    fn combat_range_widens_the_max_bound_by_the_bounding_radii() {
        // upstream IsInRange(..., combat=true): max is `maxRange + sizefactor`, strict `<`.
        let sizefactor = 1.0_f32; // boundingRadius(self) + boundingRadius(victim)
        // 5.5 yd apart with max=5: bare 2D would reject, but the +1 sizefactor admits it.
        let inside = 5.5_f32 * 5.5;
        assert!(in_combat_range(inside, 0.0, 5.0, sizefactor));
        // Exactly on the widened max (6.0) is rejected — the comparison is strict.
        let on_edge = 6.0_f32 * 6.0;
        assert!(!in_combat_range(on_edge, 0.0, 5.0, sizefactor));
    }

    #[test]
    fn combat_range_enforces_the_min_bound_only_when_positive() {
        let sizefactor = 0.5_f32;
        // min=3 (widened to 3.5): a 2-yard gap is too close.
        let too_close = 2.0_f32 * 2.0;
        assert!(!in_combat_range(too_close, 3.0, 10.0, sizefactor));
        // min=0 disables the near check, so the same gap passes.
        assert!(in_combat_range(too_close, 0.0, 10.0, sizefactor));
    }

    #[test]
    fn uninteractible_and_spawning_markers_never_initiate_attack() {
        // A "World Trigger" (UNIT_FLAG_UNINTERACTIBLE 0x02000000, here unitflags 0x2000300) and a
        // UNIT_FLAG_SPAWNING (0x02) creature do not aggro; a normal mob does.
        assert!(!can_initiate_attack(0x0200_0300), "UNINTERACTIBLE marker");
        assert!(
            !can_initiate_attack(0x0000_0002),
            "SPAWNING / not-attackable"
        );
        assert!(can_initiate_attack(0x0000_0000), "ordinary creature");
        assert!(
            can_initiate_attack(0x0000_0008),
            "an unrelated flag does not block aggro"
        );
    }

    #[test]
    fn immune_to_player_stops_the_carrier_attacking_players_too() {
        // BYTE VALUES, not variant names: IMMUNE_TO_PLAYER 0x100, IMMUNE_TO_NPC 0x200,
        // PLAYER_CONTROLLED 0x8, TAXI_FLIGHT 0x100000. upstream: Unit.h.
        const IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
        const IMMUNE_TO_NPC: u32 = 0x0000_0200;
        const PLAYER_CONTROLLED: u32 = 0x0000_0008;
        const TAXI_FLIGHT: u32 = 0x0010_0000;

        // Arrange: the UBRS arena announcer's live flags — his template's 33088 (0x8140 =
        // PLUS_MOB 0x40 | IMMUNE_TO_PLAYER 0x100 | USE_SWIM_ANIMATION 0x8000), measured against
        // the live `vanilla.creature_template` row for entry 10162.
        let nefarius: u32 = 33_088;
        assert_eq!(nefarius & IMMUNE_TO_PLAYER, IMMUNE_TO_PLAYER);

        // Act / Assert: neither direction is admitted between him and a player.
        assert!(
            !attack_flags_admit(nefarius, false, PLAYER_CONTROLLED, true),
            "an IMMUNE_TO_PLAYER creature must not attack a player"
        );
        assert!(
            !attack_flags_admit(PLAYER_CONTROLLED, true, nefarius, false),
            "a player must not attack an IMMUNE_TO_PLAYER creature"
        );
        // The same creature may still fight other NPCs — the bit is player-scoped.
        assert!(attack_flags_admit(nefarius, false, 0, false));
        // IMMUNE_TO_NPC is the NPC-scoped twin: it stops NPC-vs-NPC, not player-vs-NPC.
        assert!(!attack_flags_admit(IMMUNE_TO_NPC, false, 0, false));
        assert!(attack_flags_admit(
            IMMUNE_TO_NPC,
            false,
            PLAYER_CONTROLLED,
            true
        ));
        // An ordinary hostile mob and an ordinary player are admitted both ways.
        assert!(attack_flags_admit(0, false, PLAYER_CONTROLLED, true));
        assert!(attack_flags_admit(PLAYER_CONTROLLED, true, 0, false));
        // A target on a taxi is in the no-attack mask.
        assert!(!attack_flags_admit(
            0,
            false,
            PLAYER_CONTROLLED | TAXI_FLIGHT,
            true
        ));
    }

    #[test]
    fn cold_snap_clears_frost_cooldowns_with_recovery() {
        // Arrange: SPELL_SCHOOL_FROST = index 4, so its mask bit is 1 << 4 = 0x10.
        const FROST: u8 = 4;
        const FROST_MASK: u32 = 1 << FROST;

        // Act / Assert: a frost spell with a real cooldown is cleared.
        assert!(cooldown_matches_school(FROST, 30_000, 0, FROST_MASK));
    }

    // Frost Nova (122) carries NO spell recovery — its 25 s wait is the category-35 recovery — and
    // upstream's `GetSpellRecoveryTime` is `max(RecoveryTime, CategoryRecoveryTime)`, so Cold Snap
    // must still take it.
    #[test]
    fn cold_snap_clears_a_category_only_frost_cooldown() {
        // Arrange
        const FROST: u8 = 4;
        const FROST_MASK: u32 = 1 << FROST;

        // Act / Assert
        assert!(cooldown_matches_school(FROST, 0, 25_000, FROST_MASK));
    }

    #[test]
    fn cold_snap_spares_a_frost_spell_with_no_cooldown() {
        // Arrange
        const FROST: u8 = 4;
        const FROST_MASK: u32 = 1 << FROST;

        // Act / Assert: neither recovery set means no cooldown to clear.
        assert!(!cooldown_matches_school(FROST, 0, 0, FROST_MASK));
    }

    #[test]
    fn cold_snap_spares_a_non_frost_cooldown() {
        // Arrange: SPELL_SCHOOL_FIRE = index 2; the frost mask must not match it.
        const FIRE: u8 = 2;
        const FROST_MASK: u32 = 1 << 4;

        // Act / Assert
        assert!(!cooldown_matches_school(FIRE, 30_000, 0, FROST_MASK));
    }

    // #67 — MELEE_LEEWAY (8/3 yd) is added only when BOTH combatants are running (moving and not
    // walking); a static pairing swings at the base reach only.
    #[test]
    fn melee_leeway_applies_only_when_both_run() {
        let base = 5.0_f32;
        let leeway = 8.0_f32 / 3.0;

        assert!(
            (melee_reach_with_leeway(base, true, true) - (base + leeway)).abs() < f32::EPSILON,
            "both running: base + leeway"
        );
        assert!(
            (melee_reach_with_leeway(base, true, false) - base).abs() < f32::EPSILON,
            "only attacker running: base"
        );
        assert!(
            (melee_reach_with_leeway(base, false, true) - base).abs() < f32::EPSILON,
            "only target running: base"
        );
        assert!(
            (melee_reach_with_leeway(base, false, false) - base).abs() < f32::EPSILON,
            "neither running: base"
        );
    }
}
