//! The melee hit table and weapon-skill plumbing.
//!
//! upstream: classic/src/game/Entities/Unit.cpp (`RollMeleeOutcomeAgainst` and the
//! `CalculateEffective*Chance` family) and Player.cpp (`UpdateCombatSkills`).
//!
//! Chances are evaluated in the reference's order on a single roll: miss, dodge, parry, block,
//! glancing, crit, crushing, then a normal hit. Facing rules: parry and block need the attacker
//! in the victim's front arc, and player victims cannot dodge attacks from behind. A sitting
//! player victim turns any non-miss into a crit.

use rand::Rng;

/// How a melee swing landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeleeOutcome {
    /// Whiffed entirely.
    Miss,
    /// The victim dodged.
    Dodge,
    /// The victim parried.
    Parry,
    /// The victim blocked part of the damage with a shield (flat reduction by block value).
    Block,
    /// A glancing blow (reduced damage; player attacking a higher-skill creature).
    Glance,
    /// A critical hit (double damage).
    Crit,
    /// A crushing blow (1.5× damage; high-level creature attacking a player).
    Crush,
    /// A normal hit.
    Hit,
    /// The victim is inside its evade window: the swing lands nothing at all and the client is
    /// told `VICTIMSTATE_EVADES`. upstream: `MELEE_HIT_EVADE`.
    Evade,
    /// The victim is immune to every school the swing deals: no die is thrown, nothing lands, and
    /// the client is told `VICTIMSTATE_IS_IMMUNE`. upstream: the physical-immune arm of
    /// `Unit::CalculateMeleeDamage` (:1934-1944), which returns before `RollMeleeOutcomeAgainst`.
    Immune,
}

impl MeleeOutcome {
    /// The damage multiplier this outcome applies to the rolled damage.
    #[must_use]
    pub fn damage_factor(self) -> f32 {
        match self {
            Self::Miss | Self::Dodge | Self::Parry | Self::Evade | Self::Immune => 0.0,
            // Glancing is resolved by `glance_amount` (a skill-dependent random band) in the swing
            // path; this fallback factor is only used where that context is unavailable.
            Self::Glance => 0.7,
            Self::Crit => 2.0,
            Self::Crush => 1.5,
            // A block lands full damage minus the flat block value (applied by the caller).
            Self::Block | Self::Hit => 1.0,
        }
    }
}

/// One side's inputs to the hit table.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent hit-table predicates mirroring the reference's per-check gates"
)]
pub struct MeleeSide {
    /// Attacker's weapon skill value (players: tracked skill; creatures: level × 5).
    pub attacker_skill: u32,
    /// Victim's defense skill value.
    pub victim_defense: u32,
    /// Whether the attacker IS a player (`TYPEID_PLAYER`) — only the wand-user glancing-chance arm
    /// reads it. Whether it may glance at all is [`Self::attacker_can_glance`].
    pub attacker_is_player: bool,
    /// Whether the victim is player-controlled (`UNIT_FLAG_PLAYER_CONTROLLED`: a player, a player's
    /// pet, totem, guardian or charmed creature) — the `isPlayerOrPet` / `vsPlayerOrPet` of every
    /// skill-difference factor, the crit skill, and the glance and crush gates.
    /// upstream: classic/src/game/Entities/Unit.cpp `CalculateEffectiveDodge/Parry/BlockChance`
    /// (:3241/:3268/:3297), `CalculateEffectiveCritChance` (:3757), `CalculateEffectiveMissChance`
    /// (:3797), `CanCrushInCombat`/`CanGlanceInCombat` (:3128-3136).
    pub victim_is_player: bool,
    /// Whether the victim IS a player (`TYPEID_PLAYER`): only a player cannot dodge from behind and
    /// only a sitting player is auto-crit. upstream: `Unit::CanDodgeInCombat(attacker)` and
    /// `RollMeleeOutcomeAgainst`'s `pVictim->GetTypeId() == TYPEID_PLAYER && !IsStandState()`.
    pub victim_is_player_unit: bool,
    /// The attacker may land glancing blows: a player or player-controlled unit not charmed by a
    /// creature. upstream: classic/src/game/Entities/Unit.cpp `Unit::CanGlance` (:3005).
    pub attacker_can_glance: bool,
    /// The attacker may land crushing blows: an NPC whose master is not a player, or a
    /// player-controlled unit charmed by a creature. upstream: `Unit::CanCrush` (:2997).
    pub attacker_can_crush: bool,
    /// The attacker's OWN crit chance in percent (players: agility-derived; creatures: 5) — never
    /// the victim's crit-taken contribution, which rides [`Self::crit_taken`]. `Unit::CanCrit`
    /// (`GetCritChance(attType) >= 0.005f`) and `CalculateEffectiveCritChance`'s
    /// "own chance … unmeaningful" bail both read this value alone.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::CanCrit` +
    /// classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance`'s
    /// `chance += GetCritChance(attType)` prologue.
    pub crit_chance: f32,
    /// The victim's crit-TAKEN percent (`SPELL_AURA_MOD_ATTACKER_MELEE/RANGED_CRIT_CHANCE`, 187/188
    /// — Sleight of Hand's `−1`/`−2`). It is summed in only AFTER the `CanCrit` gate and after the
    /// `chance < 0.005f` bail, so it can never open nor close either gate: an attacker incapable of
    /// critting stays incapable however much crit-taken the victim carries, and a victim debuffed
    /// below zero cannot revoke a sitting player's auto-crit.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance`'s
    /// `chance += victim->GetCritTakenChance(...)`, written after the bail (Unit.cpp:3774).
    pub crit_taken: f32,
    /// Victim's base dodge chance in percent before the skill difference (players: per-class base +
    /// agility; creatures: 5). upstream: `Player::UpdateDodgePercentage`'s base + agility terms.
    pub base_dodge: f32,
    /// Victim's base block chance in percent; 0 when it cannot block (no shield/passive).
    pub block_chance: f32,
    /// The attacker stands behind the victim: no parry, no block, and players cannot dodge.
    /// upstream: `IsFacingTargetsFront` gates in `CanParryInCombat`/`CanBlockInCombat`/
    /// `CanDodgeInCombat`.
    pub behind: bool,
    /// The victim is a sitting player: any attack that does not miss crits.
    /// upstream: the `!IsStandState()` branch of `RollMeleeOutcomeAgainst`.
    pub victim_sitting: bool,
    /// The attacker swings with two weapons: +19% miss on auto-attacks.
    /// upstream: the dual-wield penalty in `CalculateEffectiveMissChance`.
    pub dual_wield_penalty: bool,
    /// Extra victim dodge percent from auras (`SPELL_AURA_MOD_DODGE_PERCENT`, e.g. Evasion).
    pub bonus_dodge: f32,
    /// Extra victim parry percent from auras (`SPELL_AURA_MOD_PARRY_PERCENT`, 47): the warrior /
    /// paladin / hunter Deflection talent ranks (`+1`…`+5`), Deterrence (19263, `+25`), the
    /// Sword/Axe/Mace Specialization "Finesse" passives, and the creature-side Nimble Reflexes
    /// (3238, `+50`). It rides on top of the 5% base for a player and a creature alike — upstream
    /// `GetParryChance()` is `(creature ? 5 : 0) + m_modParryChance`, and a player's
    /// `m_modParryChance` is `5 + GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT)`.
    /// upstream: `Aura::HandleAuraModParryPercent` → `Player::UpdateParryPercentage` /
    /// `Unit::m_modParryChance`, read by `Unit::CalculateEffectiveParryChance`.
    pub bonus_parry: f32,
    /// Extra victim miss percent from auras applied only when the incoming ability is an
    /// area-of-effect spell (`SPELL_AURA_MOD_AOE_AVOIDANCE`, e.g. the pet passive Avoidance). The
    /// caller supplies this already gated on `IsAreaOfEffectSpell`; it is `0.0` for single-target
    /// abilities. upstream: the `IsAreaOfEffectSpell` branch of `Unit::GetMissChance`.
    pub bonus_miss: f32,
    /// The attacker's physical `+hit%` (`SPELL_AURA_MOD_HIT_CHANCE`, aura 54) for this weapon —
    /// the vanilla "hit cap" stat granted by gear (Lionheart Helm, Truestrike Shoulders, Felstriker…),
    /// talents (Precision), and enchants. Subtracted from the miss chance for both white swings and
    /// weapon-skill abilities (Sinister Strike, Mortal Strike, Aimed Shot). The caller supplies the
    /// weapon-fit-filtered sum (`Player::UpdateWeaponHitChances`); it is `0.0` for creatures (whose
    /// `m_modWeaponHitChance` is never populated). upstream: the final
    /// `chance -= GetHitChance(attType)` of `Unit::CalculateEffectiveMissChance`.
    pub attacker_hit: f32,
    /// The victim cannot react: crowd-controlled (stunned, confused or fleeing), evading home, or
    /// casting anything but a melee swing — so no dodge, parry, or block.
    /// upstream: `Unit::CanReactInCombat` (Unit.h:1502) and the `IsNonMeleeSpellCasted(false)` term
    /// of `CanDodge/Parry/BlockInCombat` (Unit.cpp:3058-3100).
    pub victim_cannot_react: bool,
    /// The victim's level: glancing blows only land against a victim above level 10.
    /// upstream: the `GetLevelForTarget(this) > 10` gate in `CanGlanceInCombat`.
    pub victim_level: u8,
    /// The ATTACKER's level (`GetLevelForTarget(victim)`): a wand user's glancing *chance* is its
    /// own level rather than the martial flat 10, capped at 30 from level 30 up.
    /// upstream: the `level` term of `Unit::CalculateEffectiveGlanceChance`.
    pub attacker_level: u8,
    /// The attacker's class is one of the three `CLASSMASK_WAND_USERS` — priest (5), mage (8),
    /// warlock (9) (`SharedDefines.h:96`, `(1<<(CLASS_PRIEST-1))|(1<<(CLASS_MAGE-1))|
    /// (1<<(CLASS_WARLOCK-1))`). It drives BOTH halves of the glancing blow: the narrower damage
    /// band of [`glance_amount`] (which upstream tests on the class mask alone, for any unit) and
    /// the level-based glancing *chance* (which upstream additionally gates on `TYPEID_PLAYER`, so
    /// the chance arm pairs it with [`Self::attacker_is_player`]).
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveGlanceChance` (:3348)
    /// and `Unit::CalculateGlanceAmount` (:3384).
    pub attacker_is_wand_user: bool,
    /// The swing is a ranged attack (Auto Shot, wand Shoot). The only hit-table difference
    /// from a melee swing is that the victim cannot parry — `CalculateEffectiveParryChance`
    /// returns 0 for `RANGED_ATTACK`. Dodge, block, glancing, crit, and crushing all still
    /// apply, evaluated on the attacker's *ranged* weapon skill (which the caller supplies in
    /// [`attacker_skill`]). upstream: the `attType == RANGED_ATTACK` guard in
    /// `CalculateEffectiveParryChance`.
    pub ranged: bool,
    /// The victim's effective magic mitigation percent against the ATTACKER'S MELEE DAMAGE SCHOOL
    /// (`GetMeleeDamageSchoolMask(attType == BASE_ATTACK, true)`) — `0.0` for every physical
    /// attacker, which is every player and every creature whose `creature_template.damageschool`
    /// is `SPELL_SCHOOL_NORMAL`. On a white swing only, the 100%-resist column of the partial-resist
    /// table at this percent is added to the miss chance ("original research on combat logs"): a
    /// fire-school elemental literally whiffs more against a fire-resistant victim. Abilities and
    /// ranged swings never take the term — upstream gates it on `!ranged && !ability`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance`'s
    /// elemental arm (:3823-3835) reading `Unit::CalculateEffectiveMagicResistancePercent`.
    pub melee_school_resist_percent: f32,
    /// Whether the victim is capable of parrying at all — `Unit::CanParry()`, i.e. `m_canParry`.
    ///
    /// A CREATURE has it by default (`Unit::Unit` sets `m_canParry = true`; `Creature::Update…`
    /// clears it only for `CREATURE_EXTRA_FLAG_NO_PARRY`, and a Totem clears it outright), which is
    /// why `GetParryChance()` gives a creature the flat `5`. A PLAYER does NOT: `Player::Player`
    /// sets `m_canParry = false` (Player.cpp:583) and only `Spell::EffectParry` — effect 22, the
    /// three passive "Parry" rows 3124 / 3127 / 18848 — turns it on. Until then
    /// `Player::UpdateParryPercentage` leaves `m_modParryChance` at `0`, so a player who has not
    /// learned parry gets NO band at all, not even the 5% base, and no
    /// `SPELL_AURA_MOD_PARRY_PERCENT` bonus on top of it either.
    ///
    /// The caller also folds in the player-only weapon requirement (`CanParryInCombat` needs a
    /// usable main- or off-hand melee weapon), which upstream checks beside `CanParry()`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetParryChance`
    /// (`if (GetTypeId() == TYPEID_UNIT) chance += 5.0f; chance += m_modParryChance;`) +
    /// `Unit::CanParryInCombat` + classic/src/game/Entities/StatSystem.cpp
    /// `Player::UpdateParryPercentage` (the whole body is inside `if (CanParry())`).
    pub can_parry: bool,
}

/// Melee crit percent a player of `class`/`level` derives from `agility`.
///
/// The per-point conversion rate is a linear interpolation between the class's level-1 and
/// level-60 coefficients; the chance is `agility / rate`. Non-player classes return 0.
///
/// upstream: `Player::GetMeleeCritFromAgility` (Player.cpp).
#[must_use]
pub fn crit_from_agility(class: u8, level: u8, agility: f32) -> f32 {
    let (level1, level60) = match class {
        1 => (3.9, 20.0),          // warrior
        2 | 7 | 11 => (4.6, 20.0), // paladin / shaman / druid
        3 => (3.5, 53.0),          // hunter
        4 => (2.2, 29.0),          // rogue
        5 => (11.0, 20.0),         // priest
        8 => (12.9, 20.0),         // mage
        9 => (8.4, 20.0),          // warlock
        _ => return 0.0,
    };
    agility_chance(level1, level60, level, agility)
}

/// Dodge percent a player of `class`/`level` derives from `agility` (before the static class base
/// from [`base_dodge_percent`]). Same level-interpolated `agility / rate` shape as the crit term,
/// with the rogue/hunter coefficients differing. Non-player classes return 0.
///
/// upstream: `Player::GetDodgeFromAgility` (Player.cpp).
#[must_use]
pub fn dodge_from_agility(class: u8, level: u8, agility: f32) -> f32 {
    let (level1, level60) = match class {
        1 => (3.9, 20.0),          // warrior
        2 | 7 | 11 => (4.6, 20.0), // paladin / shaman / druid
        3 => (1.8, 26.5),          // hunter
        4 => (1.1, 14.5),          // rogue
        5 => (11.0, 20.0),         // priest
        8 => (12.9, 20.0),         // mage
        9 => (8.4, 20.0),          // warlock
        _ => return 0.0,
    };
    agility_chance(level1, level60, level, agility)
}

/// Spell and healing critical-strike percent from a player's class, level, and effective
/// Intellect. Classes without a mana spell-crit table entry return zero.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetSpellCritFromIntellect`.
#[must_use]
pub fn spell_crit_from_intellect(class: u8, level: u8, intellect: f32) -> f32 {
    // These classes have a zero base and the fallback table ratio `10 * level`; it is small but
    // not absent. upstream: classic/src/game/Entities/Player.cpp `Player::GetSpellCritFromIntellect`.
    if matches!(class, 1 | 3 | 4) {
        let ratio = 10.0 * f32::from(level);
        return if ratio > 0.0 { intellect / ratio } else { 0.0 };
    }
    let (base, rate0, rate1) = match class {
        2 | 8 => (3.70, 14.77, 0.65), // paladin / mage
        5 => (2.97, 10.03, 0.82),     // priest
        7 => (3.54, 11.51, 0.80),     // shaman
        9 => (3.18, 11.30, 0.82),     // warlock
        11 => (3.33, 12.41, 0.79),    // druid
        _ => return 0.0,
    };
    base + intellect / (rate0 + rate1 * f32::from(level))
}

/// `agility / classrate`, where `classrate` is the level-1→60 linear interpolation of the
/// per-point coefficients. Guards a non-positive rate (impossible for the real tables) to 0.
fn agility_chance(level1: f32, level60: f32, level: u8, agility: f32) -> f32 {
    let level = f32::from(level);
    let classrate = level1 * (60.0 - level) / 59.0 + level60 * (level - 1.0) / 59.0;
    if classrate <= 0.0 {
        return 0.0;
    }
    agility / classrate
}

/// The static per-class base dodge percent, added on top of the agility contribution.
///
/// upstream: the `PLAYER_BASE_DODGE` table (StatSystem.cpp).
#[must_use]
pub fn base_dodge_percent(class: u8) -> f32 {
    match class {
        2 | 11 => 0.75, // paladin / druid
        3 => 0.64,      // hunter
        5 => 3.00,      // priest
        7 => 1.75,      // shaman
        8 => 3.25,      // mage
        9 => 2.00,      // warlock
        _ => 0.0,       // warrior, rogue, unused slots
    }
}

/// The five combat percentages the character sheet displays (clamped to `0..=100`).
///
/// These are the *UI display* values: each folds the `(skill - level*5) * 0.04` adjustment against a
/// same-level target on top of the base, agility and percent-aura terms ([`PaperdollAuras`]).
/// upstream: `Player::UpdateDodge/Parry/Block/CritPercentage`.
#[derive(Debug, Clone, Copy)]
pub struct CombatPercentages {
    /// Melee crit chance (`PLAYER_CRIT_PERCENTAGE`).
    pub melee_crit: f32,
    /// Ranged crit chance (`PLAYER_RANGED_CRIT_PERCENTAGE`).
    pub ranged_crit: f32,
    /// Dodge chance (`PLAYER_DODGE_PERCENTAGE`).
    pub dodge: f32,
    /// Parry chance (`PLAYER_PARRY_PERCENTAGE`).
    pub parry: f32,
    /// Block chance (`PLAYER_BLOCK_PERCENTAGE`).
    pub block: f32,
}

/// The percent-aura terms the character sheet folds in: the `SPELL_AURA_MOD_CRIT_PERCENT` (52)
/// total that reaches each crit group (weapon-neutral auras, plus the item-restricted ones whose
/// requirement that hand's weapon meets), and the `MOD_DODGE_PERCENT` (49), `MOD_PARRY_PERCENT`
/// (47) and `MOD_BLOCK_PERCENT` (51) totals.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModCritPercent`
/// (`HandleBaseModValue(CRIT_PERCENTAGE…)`) and the `GetTotalAuraModifier(SPELL_AURA_MOD_*_PERCENT)`
/// reads in classic/src/game/Entities/StatSystem.cpp
#[derive(Debug, Clone, Copy, Default)]
pub struct PaperdollAuras {
    /// The `CRIT_PERCENTAGE` group's aura total (main hand).
    pub melee_crit: f32,
    /// The `RANGED_CRIT_PERCENTAGE` group's aura total.
    pub ranged_crit: f32,
    /// `GetTotalAuraModifier(SPELL_AURA_MOD_DODGE_PERCENT)`.
    pub dodge: f32,
    /// `GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT)`.
    pub parry: f32,
    /// `GetTotalAuraModifier(SPELL_AURA_MOD_BLOCK_PERCENT)`.
    pub block: f32,
}

/// Computes the displayed combat percentages from gear-effective inputs. `defense_skill` and the
/// `*_weapon_skill` values are the player's current skill ranks; `can_parry`/`can_block` gate the
/// 5% base (a martial class wielding a weapon / a shield-blocker), and with it the parry/block
/// auras. upstream: the `Player::Update*Percentage` family.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a distinct term of the upstream percentage formulas; grouping them \
              into a struct would obscure the one-to-one correspondence"
)]
pub fn paperdoll_percentages(
    class: u8,
    level: u8,
    agility: f32,
    defense_skill: u32,
    main_weapon_skill: u32,
    ranged_weapon_skill: u32,
    can_parry: bool,
    can_block: bool,
    auras: PaperdollAuras,
) -> CombatPercentages {
    // The UI shows the chance against a same-level target, whose defence/weapon skill is the cap of
    // 5 per level; a skill below that cap costs 0.04% per point. upstream: the
    // `(GetSkillValue() - GetSkillMaxForLevel()) * 0.04f` term in every `Update*Percentage`.
    let max_skill = f32::from(level) * 5.0;
    let skill_adj = |skill: u32| (skill_as_f32(skill) - max_skill) * 0.04;
    let crit_base = crit_from_agility(class, level, agility);
    CombatPercentages {
        melee_crit: clamp_percent(crit_base + auras.melee_crit + skill_adj(main_weapon_skill)),
        ranged_crit: clamp_percent(crit_base + auras.ranged_crit + skill_adj(ranged_weapon_skill)),
        dodge: clamp_percent(
            base_dodge_percent(class)
                + dodge_from_agility(class, level, agility)
                + auras.dodge
                + skill_adj(defense_skill),
        ),
        parry: if can_parry {
            clamp_percent(5.0 + auras.parry + skill_adj(defense_skill))
        } else {
            0.0
        },
        block: if can_block {
            clamp_percent(5.0 + auras.block + skill_adj(defense_skill))
        } else {
            0.0
        },
    }
}

fn clamp_percent(value: f32) -> f32 {
    value.clamp(0.0, 100.0)
}

// Skill ranks are at most a few hundred, exact in f32.
#[expect(clippy::cast_precision_loss)]
fn skill_as_f32(skill: u32) -> f32 {
    skill as f32
}

/// The threshold below which a percent chance counts as "zero / below zero / unmeaningful
/// (debuffs?)" and the whole band is closed *before* the skill-difference term is applied — a
/// positive skill difference must never resurrect a chance the victim no longer has. The same
/// constant is the attacker-side `CanCrit` cutoff.
///
/// upstream: classic/src/game/Entities/Unit.cpp — the `if (chance < 0.005f) return 0.0f;` guard
/// shared by `CalculateEffectiveMissChance` / `CalculateEffectiveDodgeChance` /
/// `CalculateEffectiveParryChance` / `CalculateEffectiveBlockChance`, and
/// classic/src/game/Entities/Unit.h `Unit::CanCrit` (`GetCritChance(attType) >= 0.005f`).
const CHANCE_EPSILON: f32 = 0.005;

/// The avoidance bands one attack rolls against (percent chances).
struct Avoidance {
    miss: f32,
    dodge: f32,
    parry: f32,
    block: f32,
}

/// The avoidance bands an ABILITY rolls against: the same table as a white swing, minus the
/// elemental full-resist→miss conversion, which upstream gates on `!ability`. Zeroing the input
/// rather than branching keeps the two paths a single arithmetic body.
///
/// upstream: the `!ranged && !ability` gate of
/// classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance` (:3823), as reached
/// from `Unit::MeleeSpellHitResult` (which always passes a `SpellEntry`).
/// The MISS band an ability rolls against — the die side `Unit::MeleeSpellHitResult` sets from
/// `CalculateSpellMissChance` (before `SPELL_ATTR_EX3_ALWAYS_HIT` zeroes it).
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::MeleeSpellHitResult` (:2833)
#[must_use]
pub fn ability_miss_chance(side: &MeleeSide) -> f32 {
    ability_avoidance(side).miss
}

fn ability_avoidance(side: &MeleeSide) -> Avoidance {
    avoidance(&MeleeSide {
        melee_school_resist_percent: 0.0,
        ..*side
    })
}

/// The miss chance an elemental melee auto-attack picks up from the victim's magic resistance:
/// the 100%-resist column of the partial-resist table at the victim's effective mitigation
/// percent, divided by 100 as a float, so a column of `550` adds `5.5`.
///
/// Upstream divides the `uint32` column inside the `float(...)` cast and so truncates (`5.0`), up
/// to 0.99 points lost; its other reader of the same column, `Unit::CalculateSpellResistChance`
/// (Unit.cpp:4022), keeps the fraction with `float(...) * 0.01f`. Fixed here, see `UPSTREAM_BUGS.md`
/// (An elemental swing's resist-to-miss conversion drops the fraction). The `percent > 0` and
/// non-zero-index gates are upstream's; at index 0 the column is 0 anyway, so they only shape the
/// intent.
///
/// Ranged swings are excluded here; abilities are excluded by [`ability_avoidance`] zeroing the
/// input.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance` (:3823-3835)
fn elemental_miss_conversion(side: &MeleeSide) -> f32 {
    /// `SPELL_PARTIAL_RESIST_PCT_100` — the fully-resisted column of a partial-resist row.
    /// upstream: classic/src/game/Entities/Unit.h `SpellPartialResist`.
    const SPELL_PARTIAL_RESIST_PCT_100: usize = 4;
    let percent = side.melee_school_resist_percent;
    if side.ranged || percent <= 0.0 {
        return 0.0;
    }
    // `uint32(percent * 100)` — a mitigation under one hundredth of a percent indexes row 0.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let index = (percent * 100.0) as u32;
    if index == 0 {
        return 0.0;
    }
    let chances = partial_resist_chances(percent);
    to_f32(
        chances
            .get(SPELL_PARTIAL_RESIST_PCT_100)
            .copied()
            .unwrap_or(0),
    ) * 0.01
}

/// The miss/dodge/parry/block chances both the white-swing table and the melee-ability die
/// share. upstream: `CalculateEffectiveMissChance` / `CalculateEffectiveDodge/Parry/BlockChance`.
fn avoidance(side: &MeleeSide) -> Avoidance {
    let diff = to_f32(side.victim_defense) - to_f32(side.attacker_skill);

    // Miss: base 5%, +0.1%/point up to 10, then +1% and +0.6%/point beyond (vs creatures) — the
    // beyond-10 slope is 3%/level (0.6 × 5 skill/level), the sum of the reference's 0.2 and 0.4
    // terms. Dual-wielded auto-attacks add a flat 19%.
    // upstream: CalculateEffectiveMissChance (Unit.cpp:3806-3820).
    let mut miss = 5.0;
    // The reference mutates `difference` in place: the NPC beyond-10 arm CONSUMES the first ten
    // points (`difference -= 10`) before the closing 1% floor reads it, so the floor needs a raw
    // difference above 20 against a creature but only above 10 against a player-controlled victim.
    // upstream: CalculateEffectiveMissChance (Unit.cpp:3806-3838).
    let mut miss_difference = diff;
    if !side.victim_is_player && diff > 0.0 {
        if diff > 10.0 {
            miss += 1.0 + (diff - 10.0) * 0.6;
            miss_difference = diff - 10.0;
        } else {
            miss += diff * 0.1;
        }
    } else {
        miss += diff * 0.04;
    }
    if side.dual_wield_penalty {
        miss += 19.0;
    }
    // AoE avoidance: a flat addition to the victim's miss chance against area spells (the caller
    // gates this on IsAreaOfEffectSpell). upstream: the AOE_AVOIDANCE term in Unit::GetMissChance.
    miss += side.bonus_miss.max(0.0);
    // Elemental melee auto-attacks: the victim's FULL-resist outcome against the attacker's
    // weapon damage school becomes extra miss chance. upstream: the `!ranged && !ability` arm of
    // CalculateEffectiveMissChance (Unit.cpp:3823-3835).
    miss += elemental_miss_conversion(side);
    // The attacker's physical +hit% (aura 54) reduces the miss chance for white swings and weapon
    // abilities alike — the vanilla "9% hit cap" gear stat. upstream: the closing
    // `chance -= GetHitChance(attType)` of CalculateEffectiveMissChance (Unit.cpp:3837).
    miss -= side.attacker_hit;
    // Pre-WotLK: once the (already-decremented) skill difference is beyond 10 the swing carries an
    // unavoidable 1% miss chance no amount of `+hit%` can buy off. upstream: the closing
    // `float minimum = … || difference > 10 ? 1.f : 0;` and `max(minimum, min(chance, 100.0f))` of
    // CalculateEffectiveMissChance (Unit.cpp:3838-3839).
    let miss_floor = if miss_difference > 10.0 { 1.0 } else { 0.0 };
    // Dodge/parry/block: base 5%, scaled by the skill difference. The base factor is 0.04;
    // NPCs gain more from a positive difference (dodge 0.1; parry 0.1, 0.6 beyond 10 points;
    // block gains nothing). upstream: CalculateEffectiveDodge/Parry/BlockChance.
    let npc_bonus = !side.victim_is_player && diff > 0.0;
    let dodge_factor = if npc_bonus { 0.1 } else { 0.04 };
    let parry_factor = if npc_bonus {
        if diff > 10.0 { 0.6 } else { 0.1 }
    } else {
        0.04
    };
    let block_factor = if npc_bonus { 0.0 } else { 0.04 };
    // Each band first sums the victim's OWN chance (base + the matching `*_PERCENT` auras) and
    // bails at `< 0.005` BEFORE the skill-difference term — a victim debuffed out of a band stays
    // out of it however far the attacker's skill trails its defense. upstream: the shared
    // `chance += Get*Chance(); if (chance < 0.005f) return 0.0f;` prologue of
    // CalculateEffectiveDodge/Parry/BlockChance.
    let own_dodge = side.base_dodge + side.bonus_dodge;
    // Players cannot dodge attacks from behind; nobody parries or blocks them.
    let dodge = if side.victim_cannot_react
        || (side.behind && side.victim_is_player_unit)
        || own_dodge < CHANCE_EPSILON
    {
        0.0
    } else {
        (own_dodge + diff * dodge_factor).max(0.0)
    };
    let (parry, block) = if side.behind || side.victim_cannot_react {
        (0.0, 0.0)
    } else {
        (
            // A ranged attack is never parried (the reference zeroes the parry chance for
            // RANGED_ATTACK); block, dodge, and glancing still apply. A victim that cannot parry
            // at all — every player who has not learned one of the passive Parry rows, and a
            // NO_PARRY creature or totem — opens no band whatever: upstream's `GetParryChance()`
            // returns 0 for it, `CalculateEffectiveParryChance` bails on `chance < 0.005f` BEFORE
            // the skill-difference term, and `CanParryInCombat` refuses outright. It must not fall
            // through to the 5% base or to the MOD_PARRY_PERCENT bonus.
            // The 5% base plus the victim's SPELL_AURA_MOD_PARRY_PERCENT (47) auras is the own
            // chance the `< 0.005` prologue tests; only then does the skill-difference term apply.
            // upstream: CalculateEffectiveParryChance's `chance += GetParryChance()`, the
            // `chance < 0.005f` bail, then `chance += (difference * factor)`.
            if side.ranged || !side.can_parry || 5.0 + side.bonus_parry < CHANCE_EPSILON {
                0.0
            } else {
                (5.0 + side.bonus_parry + diff * parry_factor).max(0.0)
            },
            if side.block_chance < CHANCE_EPSILON {
                0.0
            } else {
                (side.block_chance + diff * block_factor).max(0.0)
            },
        )
    };
    Avoidance {
        miss: miss.min(100.0).max(miss_floor),
        dodge,
        parry,
        block,
    }
}

/// The glancing-blow chance, for a swing whose die slot is already open (`CanGlanceInCombat`).
///
/// The base is a flat 10 for the martial classes and every non-player attacker, but a PLAYER of one
/// of the three `CLASSMASK_WAND_USERS` classes glances on its own LEVEL instead — flat 30 from level
/// 30 up. Both arms then add 2 per point by which the victim's defense outstrips the attacker's
/// weapon skill.
///
/// The attacker's weapon skill is CAPPED at its own level's maximum here (`std::min(
/// GetWeaponSkillValue(...), GetSkillMaxForLevel())`), so +weapon-skill gear cannot buy glancing
/// blows away past the cap — unlike [`glance_amount`], which upstream leaves uncapped
/// ("Pre-2.0.1: uncapped skill value").
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveGlanceChance`
fn effective_glance_chance(side: &MeleeSide) -> f32 {
    let diff = to_f32(side.victim_defense) - to_f32(skill_capped_for_level(side));
    // The wand arm is gated on `GetTypeId() == TYPEID_PLAYER` as well as the class mask: a
    // player-controlled PET of a wand-user owner still takes the martial flat 10.
    let base = if side.attacker_is_player && side.attacker_is_wand_user {
        if side.attacker_level < 30 {
            f32::from(side.attacker_level)
        } else {
            30.0
        }
    } else {
        10.0
    };
    (base + diff * 2.0).clamp(0.0, 100.0)
}

/// The chance one landed melee blow DAZES its victim — the 1604 debuff an NPC hangs on a player it
/// hits in the back.
///
/// The base is 20% from level 30 up and is tapered down for a lower-level victim (`0.65 × level +
/// 0.5`, so a level-1 victim is dazed on 1.15% of the blows that reach its back and a level-29 one
/// on 19.35%). On top of that rides the same skill-difference term the miss band uses, but
/// **premultiplied by 4** because the base is 20% rather than 5% — 0.16 per point by which the
/// attacker's weapon skill beats the victim's defense, and the same downwards when it does not.
/// The whole thing is capped at 40%, which an even-level fight never approaches: a mob needs
/// +125 skill over the victim's defense (25 levels) to reach the cap.
///
/// Note the polarity: this is the ONE band that reads (attacker skill − victim defense), so a
/// well-defended victim is dazed *less*, while every avoidance band in [`avoidance`] reads the
/// negation. It is also measured on the hand that swung — [`MeleeSide::attacker_skill`] carries
/// `GetWeaponSkillValue(attType, victim)`, so an off-hand blow is judged on the off-hand line.
///
/// Whether the blow is *eligible* to daze at all (an NPC attacker, a player victim, and the
/// attacker facing that victim's back) is the caller's `CanDazeInCombat` gate, not this function's.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveDazeChance` (:3341)
#[must_use]
pub fn effective_daze_chance(side: &MeleeSide) -> f32 {
    // `const uint32 level = victim->GetLevelForTarget(this);` — the VICTIM's level, not the
    // attacker's, so a level-60 mob dazes a level-10 player on the level-10 base.
    let level = f32::from(side.victim_level);
    let mut chance = if side.victim_level < 30 {
        0.65f32.mul_add(level, 0.5)
    } else {
        20.0
    };
    // "Same mechanics as miss chance, but premultiplied by 4 (20% base instead of 5% base)."
    let difference = to_f32_i(
        i32::try_from(side.attacker_skill).unwrap_or(i32::MAX)
            - i32::try_from(side.victim_defense).unwrap_or(i32::MAX),
    );
    chance += difference * 0.04 * 4.0;
    chance.clamp(0.0, 40.0)
}

/// The critical-hit chance of one swing: the attacker's own chance, the skill-difference term, and
/// only then the victim's crit-taken auras.
///
/// The order is load-bearing. Upstream bails at `chance < 0.005f` on the attacker's OWN chance
/// *before* either the difference term or `GetCritTakenChance` is folded in, so neither can
/// resurrect a band the attacker no longer has, and a crit-taken debuff cannot close one it does.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance`
fn effective_crit_chance(side: &MeleeSide) -> f32 {
    let mut chance = side.crit_chance;
    // "Own chance appears to be zero / below zero / unmeaningful for some reason (debuffs?)".
    if chance < CHANCE_EPSILON {
        return 0.0;
    }
    // `difference` is skill − defense upstream; this crate's `diff` is its negation.
    let diff = to_f32(side.victim_defense) - to_f32(crit_skill(side));
    // Crit suppression against NPCs of higher level: 0.2 per point, versus 0.04 vs players.
    let factor = if side.victim_is_player { 0.04 } else { 0.2 };
    chance -= diff * factor;
    chance += side.crit_taken;
    chance.clamp(0.0, 100.0)
}

/// The attacker's weapon skill, capped at the maximum for its own level — `GetSkillMaxForLevel()`
/// is `level × 5`, so +weapon-skill gear beyond the cap does not count.
/// upstream: the `std::min(GetWeaponSkillValue(attType, victim), cap)` of
/// `Unit::CalculateEffectiveGlanceChance`.
fn skill_capped_for_level(side: &MeleeSide) -> u32 {
    side.attacker_skill
        .min(skill_max_for_level(side.attacker_level))
}

/// `GetSkillMaxForLevel(target)` — the attacker's level-for-target × 5.
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetSkillMaxForLevel`.
pub(crate) const fn skill_max_for_level(level: u8) -> u32 {
    (level as u32) * 5
}

/// The skill value the CRIT band's difference term is measured with. Weapon skill counts only
/// against a victim that is NOT player-controlled; against a player or a player's pet upstream
/// substitutes the attacker's level cap, so an untrained weapon costs no crit in PvP.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance` —
/// `const uint32 skill = (weapon && !vsPlayerOrPet ? GetWeaponSkillValue(attType, victim)
/// : GetSkillMaxForLevel(victim));` (Unit.cpp:3764)
pub(crate) fn crit_skill(side: &MeleeSide) -> u32 {
    if side.victim_is_player {
        skill_max_for_level(side.attacker_level)
    } else {
        side.attacker_skill
    }
}

/// Rolls the melee hit table.
///
/// upstream: `Unit::RollMeleeOutcomeAgainst` — each chance carves a band out of one 0–100 roll.
pub fn roll_melee(side: &MeleeSide, rng: &mut impl Rng) -> MeleeOutcome {
    let bands = avoidance(side);
    let (miss, dodge, parry, block) = (bands.miss, bands.dodge, bands.parry, bands.block);
    // A sitting player victim cannot react: everything that connects is a critical hit — but only
    // if the ATTACKER can crit at all. `CanCrit(attType)` is `GetCritChance(attType) >= 0.005f` —
    // the attacker's OWN chance, with no crit-taken term — so an attacker whose crit chance has been
    // debuffed away takes the ORDINARY die instead (it does not merely lose the crit band — dodge,
    // parry, block, glancing and crushing all come back).
    // upstream: `Unit::RollMeleeOutcomeAgainst`'s
    // `pVictim->GetTypeId() == TYPEID_PLAYER && !pVictim->IsStandState() && CanCrit(attType)` +
    // `Unit::CanCrit(WeaponAttackType)` (Unit.h).
    if side.victim_is_player_unit && side.victim_sitting && side.crit_chance >= CHANCE_EPSILON {
        let roll = rng.random_range(0.0..100.0);
        return if roll < miss {
            MeleeOutcome::Miss
        } else {
            MeleeOutcome::Crit
        };
    }
    // Glancing: players vs creatures above level 10 only — the base is class-dependent
    // ([`effective_glance_chance`]) plus 2%/point of skill deficit.
    // upstream: CanGlanceInCombat (player-vs-creature AND victim level > 10).
    let glance = if side.attacker_can_glance && !side.victim_is_player && side.victim_level > 10 {
        effective_glance_chance(side)
    } else {
        0.0
    };
    // Crit: the attacker's own chance ±0.2%/point of skill difference vs creatures (0.04 vs
    // players), with the victim's crit-taken auras folded in last.
    let crit = effective_crit_chance(side);
    // Crushing: creatures vs players, only once the attacker's skill exceeds the victim's defense
    // by ≥15 points, then 2%/point − 15%. The gate matters: a 7.5–15 deficit would otherwise leak
    // crush the reference withholds.
    //
    // This is the ONE band that measures against a CAPPED victim defense: `min(defense, victim's
    // level × 5)`. Every other band reads the uncapped value, so +defense-skill bonuses (62 vanilla
    // `SPELL_AURA_MOD_SKILL` rows and 22 `MOD_SKILL_TALENT` rows name skill 95) buy avoidance
    // everywhere else but cannot buy a crushing blow away.
    // upstream: CalculateEffectiveCrushChance (deficit >= 15) — `const uint32 cap =
    // victim->GetSkillMaxForLevel(); const uint32 defense = std::min(
    // victim->GetDefenseSkillValue(this), cap);`
    let crush_defense = side
        .victim_defense
        .min(skill_max_for_level(side.victim_level));
    let deficit = to_f32(side.attacker_skill) - to_f32(crush_defense);
    let crush = if side.attacker_can_crush && side.victim_is_player && deficit >= 15.0 {
        deficit * 2.0 - 15.0
    } else {
        0.0
    };

    let roll = rng.random_range(0.0..100.0);
    let mut threshold = miss.max(0.0);
    if roll < threshold {
        return MeleeOutcome::Miss;
    }
    threshold += dodge;
    if roll < threshold {
        return MeleeOutcome::Dodge;
    }
    threshold += parry;
    if roll < threshold {
        return MeleeOutcome::Parry;
    }
    threshold += block;
    if roll < threshold {
        return MeleeOutcome::Block;
    }
    threshold += glance;
    if roll < threshold {
        return MeleeOutcome::Glance;
    }
    threshold += crit;
    if roll < threshold {
        return MeleeOutcome::Crit;
    }
    threshold += crush;
    if roll < threshold {
        return MeleeOutcome::Crush;
    }
    MeleeOutcome::Hit
}

/// How an ability or spell resolved against its hit die — the avoidance outcomes only;
/// crits are rolled separately by the damage path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellAvoid {
    /// The spell connects (effects apply).
    Hit,
    /// Whiffed (melee/ranged abilities only).
    Miss,
    /// Fully resisted (pre-WotLK folds magic misses into this side).
    Resist,
    /// The victim dodged.
    Dodge,
    /// The victim parried.
    Parry,
    /// The victim blocked.
    Block,
}

/// Rolls the melee/ranged-ability hit die: miss, resist, dodge, parry, block — abilities
/// never glance and crit separately. `resist_chance` carries the dispel/mechanic-resistance
/// aura sum (physical school resists nothing on its own).
///
/// upstream: `Unit::MeleeSpellHitResult`.
pub fn roll_ability_hit(
    side: &MeleeSide,
    resist_chance: f32,
    always_hit: bool,
    rng: &mut impl Rng,
) -> SpellAvoid {
    let bands = ability_avoidance(side);
    let roll = rng.random_range(0.0..100.0);
    // `SPELL_ATTR_EX3_ALWAYS_HIT`: `CalculateSpellMissChance` returns 0 before any floor.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateSpellMissChance` (:3857)
    let mut threshold = if always_hit { 0.0 } else { bands.miss };
    if roll < threshold {
        return SpellAvoid::Miss;
    }
    threshold += resist_chance.max(0.0);
    if roll < threshold {
        return SpellAvoid::Resist;
    }
    threshold += bands.dodge;
    if roll < threshold {
        return SpellAvoid::Dodge;
    }
    threshold += bands.parry;
    if roll < threshold {
        return SpellAvoid::Parry;
    }
    threshold += bands.block;
    if roll < threshold {
        return SpellAvoid::Block;
    }
    SpellAvoid::Hit
}

/// The chance a magic spell misses outright: the victim's 4% base, ±1%/level of difference
/// (a steeper 11%/level vs creatures, 7 vs player-controlled, beyond two levels), reduced by
/// the caster's +hit, floored at the unavoidable 1%.
///
/// upstream: `Unit::CalculateSpellMissChance` (the `SPELL_DAMAGE_CLASS_MAGIC` arm).
#[must_use]
pub fn spell_miss_chance(
    caster_level: u8,
    victim_level: u8,
    victim_player_controlled: bool,
    hit_bonus: f32,
) -> f32 {
    let mut chance = 4.0;
    let difference = i32::from(victim_level) - i32::from(caster_level);
    if difference > 2 {
        chance += 2.0;
        let factor = if victim_player_controlled { 7 } else { 11 };
        chance += to_f32_i((difference - 2) * factor);
    } else {
        chance += to_f32_i(difference);
    }
    chance -= hit_bonus;
    chance.clamp(1.0, 100.0)
}

/// Effective magic resistance as a mitigation percent: resistance over the attacker's
/// level-based skill (floored at 100), ×0.75 pre-3.0, with the NPC level bonus for non-binary
/// spells and the 75% cap. Negative resistance returns a vulnerability percent.
///
/// upstream: `Unit::CalculateEffectiveMagicResistancePercent`.
#[must_use]
pub fn magic_resistance_percent(
    resistance: i32,
    attacker_level: u8,
    victim_level: u8,
    victim_is_npc: bool,
    binary: bool,
) -> f32 {
    let attacker_skill = to_f32(u32::from(attacker_level) * 5).max(100.0);
    let victim_skill = to_f32(u32::from(victim_level) * 5).max(100.0);
    if resistance >= 0 {
        let mut percent = to_f32_i(resistance) / attacker_skill * 100.0 * 0.75;
        if !binary && victim_is_npc {
            percent += 0.4 * (victim_skill - attacker_skill).max(0.0);
        }
        percent.min(75.0)
    } else {
        to_f32_i(resistance) / victim_skill * 100.0
    }
}

/// The partial-resist outcome chances (×100) at an effective resistance percent, interpolated
/// between the per-percent anchors exactly like the reference's inflated table. Columns:
/// resist 0/25/50/75/100% of the damage.
#[must_use]
pub fn partial_resist_chances(percent: f32) -> [u32; 5] {
    // The index walks hundredths of a percent across 101 anchor rows.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let index = ((percent * 100.0).max(0.0) as usize).min(10000);
    let (row, fraction) = (index / 100, index % 100);
    let Some(&base) = PARTIAL_RESIST_ANCHORS.get(row) else {
        return [10000, 0, 0, 0, 0];
    };
    let Some(&ahead) = PARTIAL_RESIST_ANCHORS.get(row + 1).filter(|_| fraction > 0) else {
        return base;
    };
    let mut chances = [0_u32; 5];
    for (column, slot) in chances.iter_mut().enumerate() {
        let (low, high) = (
            f64::from(base.get(column).copied().unwrap_or(0)),
            f64::from(ahead.get(column).copied().unwrap_or(0)),
        );
        let interpolated =
            low + ((high - low) * f64::from(u8::try_from(fraction).unwrap_or(0)) / 100.0).round();
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            *slot = interpolated.max(0.0) as u32;
        }
    }
    chances
}

/// The glancing-blow damage multiplier: a skill-difference-dependent uniform roll, not a constant.
/// `caster_class` is true for the wand-user classes (priest/mage/warlock), whose band is narrower.
/// At equal skill a melee class glances for ~0.91–0.99; the band slides toward zero as the victim's
/// defense outstrips the attacker's weapon skill. A negative difference means full damage (1.0).
///
/// upstream: `Unit::CalculateGlanceAmount`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the band ends are 0.01..0.99; ×100 truncation mirrors the C++ uint32 cast"
)]
pub fn glance_amount(
    attacker_skill: u32,
    victim_defense: u32,
    caster_class: bool,
    rng: &mut impl Rng,
) -> f32 {
    let difference = to_f32(victim_defense) - to_f32(attacker_skill);
    if difference < 0.0 {
        return 1.0;
    }
    let (base_high, base_low, max_low): (f32, f32, f32) = if caster_class {
        (0.9, 0.6, 0.6)
    } else {
        (1.2, 1.3, 0.91)
    };
    let high = (base_high - 0.03 * difference).clamp(0.2, 0.99);
    let low = (base_low - 0.05 * difference).clamp(0.01, max_low.min(high));
    // urand(low*100, high*100) * 0.01 — an integer-percent roll.
    let lo = (low * 100.0) as u32;
    let hi = (high * 100.0) as u32;
    to_f32(rng.random_range(lo..=hi)) * 0.01
}

/// The number of partial-resist bands: the roll outcome `0..4` is divided by this to get the
/// resisted fraction (0/20/40/60/80%). The full 100% band is the separate resist die, not here.
/// upstream: `NUM_SPELL_PARTIAL_RESISTS` (Unit.h).
pub const SPELL_PARTIAL_RESIST_BANDS: u32 = 5;

/// Rolls the partial-resist outcome (`0..4`) of a magic hit; the resisted fraction is
/// `outcome / SPELL_PARTIAL_RESIST_BANDS` (so 0/20/40/60/80%). `npc_cutoff` applies the pre-3.0
/// rounding-error arm: above 54% mitigation a "full damage" roll is bumped one band for NPC
/// non-binary spells and elemental attacks.
///
/// upstream: `Unit::RollMagicResistanceMultiplierOutcomeAgainst`.
pub fn roll_partial_resist(percent: f32, npc_cutoff: bool, rng: &mut impl Rng) -> u32 {
    if percent <= 0.0 {
        return 0;
    }
    let chances = partial_resist_chances(percent);
    let roll = rng.random_range(1..=10000_u32);
    let mut threshold = 0;
    let mut portion = 4;
    for (column, &chance) in chances.iter().enumerate() {
        threshold += chance;
        if roll <= threshold {
            portion = u32::try_from(column).unwrap_or(4);
            break;
        }
    }
    if portion == 0 && percent > 54.0 && npc_cutoff {
        portion = 1;
    }
    portion
}

/// Physical damage after the victim's armor, attacker level deciding how much armor matters:
/// reduction = t / (1 + t) with t = 0.1·armor / (8.5·level + 40), capped at 75%, and a landed
/// hit never drops below 1 damage.
///
/// upstream: `Unit::CalcArmorReducedDamage`
#[must_use]
pub fn armor_reduced_damage(attacker_level: u8, victim_armor: u32, damage: f32) -> f32 {
    let armor = to_f32(victim_armor);
    let level = f32::from(attacker_level);
    let t = 0.1 * armor / (8.5 * level + 40.0);
    let reduction = (t / (1.0 + t)).clamp(0.0, 0.75);
    let reduced = damage - damage * reduction;
    if reduced > 1.0 { reduced } else { 1.0 }
}

/// A white swing's `CleanDamage` before any absorb comes off it — the amount a rage-using victim
/// is paid for ("only used for rage generation"), which is NOT what the victim takes.
///
/// `unscaled` is the swing's damage before the outcome scaled it, `damage` what the outcome left
/// (crit, glance, crush applied; blocked part already taken off), `blocked` the shield's bite.
/// Upstream seeds the value with the unscaled swing and then only ever adds to it: a crit sets it
/// to the crit amount, a glance adds back what the glance took off, a block adds the blocked
/// amount ON TOP, and a crushing blow leaves it at the unscaled swing. A dodge or parry adds the
/// swing again — those two pay no rage whatever this holds — and a miss, evade or immune swing
/// carries none.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateMeleeDamage` (:1956
/// `cleanDamage = totalDamage`, :2022 parry, :2034 dodge, :2081 block) +
/// `Unit::CalculateCritAmount(CalcDamageInfo*)` (`cleanDamage = clean`) +
/// `Unit::CalculateGlanceAmount` (:3384 `cleanDamage += totalDamage - result`)
#[must_use]
pub fn melee_clean_damage(outcome: MeleeOutcome, unscaled: u32, damage: u32, blocked: u32) -> u32 {
    match outcome {
        MeleeOutcome::Crit => damage,
        MeleeOutcome::Glance => unscaled.saturating_add(unscaled.saturating_sub(damage)),
        MeleeOutcome::Block => unscaled.saturating_add(blocked),
        MeleeOutcome::Dodge | MeleeOutcome::Parry => unscaled.saturating_mul(2),
        MeleeOutcome::Hit | MeleeOutcome::Crush => unscaled,
        MeleeOutcome::Miss | MeleeOutcome::Evade | MeleeOutcome::Immune => 0,
    }
}

/// The skill line a weapon item **trains** (`item_template` class 2 subclasses).
///
/// This is NOT a faithful `Item::GetSkill`: the reference's table holds a literal `0` at subclasses
/// 9, 11, 12 and 14 and `SKILL_FISHING` at 20, where this returns `SKILL_UNARMED`. That widening is
/// deliberate for the skill-up and character-create callers, which need "no line" to resolve to a
/// line every player owns. The equip gate ([`crate::inventory::required_skill`]) answers the
/// reference's table for those slots (no gate, Fishing). The **hit table** needs the reference's
/// answer too —
/// a Miscellaneous weapon really does leave its wielder with zero weapon skill — so it uses
/// `world::weapon_skill::item_combat_skill_line`, which ports the table verbatim.
///
/// upstream: Item.cpp `Item::GetSkill` (the weapon-subclass → skill-line table), widened as above.
#[must_use]
pub fn weapon_skill_id(item_class: u8, item_subclass: u8) -> u16 {
    const SKILL_UNARMED: u16 = 162;
    if item_class != 2 {
        return SKILL_UNARMED;
    }
    match item_subclass {
        0 => 44,   // one-handed axe
        1 => 172,  // two-handed axe
        2 => 45,   // bow
        3 => 46,   // gun
        4 => 54,   // one-handed mace
        5 => 160,  // two-handed mace
        6 => 229,  // polearm
        7 => 43,   // one-handed sword
        8 => 55,   // two-handed sword
        10 => 136, // staff
        15 => 173, // dagger
        16 => 176, // thrown
        17 => 253, // spear (SKILL_ASSASSINATION 253 in 1.12, not 297)
        18 => 226, // crossbow
        19 => 228, // wand
        // Fist weapons (subclass 13) use SKILL_UNARMED (162) in 1.12 — NOT the modern fist line
        // (473) — so they fall through to the unarmed default here, like the table's empty slots.
        _ => SKILL_UNARMED,
    }
}

/// Whether a combat skill gains a point this action.
///
/// A piecewise curve in the *room* left below the skill's own cap: while more than 7 points remain
/// the chance grows logarithmically (the catch-up arm, so a freshly-trained line climbs fast), and
/// inside the last 7 it decays quadratically to nothing at the cap. Weapon lines — not Defense —
/// add an intellect bonus worth at most 10 percentage points on top.
///
/// `LEVEL_CAP_SCALE` is upstream's literal `1`. It was `MaxPlayerLevel / 60` when the curve landed
/// and `478a5e388` replaced it with the constant, so on a classic realm (cap 60) the two spellings
/// agree — the constant is transcribed rather than the config read, because that is what the
/// reference now computes for every realm cap.
///
/// The bracket table reads `level`, not the realm's max level: `478a5e388` moved it off
/// `MaxPlayerLevel` so a low-level character on a raised-cap realm is scored by their own level.
/// The 70/80/255 arms are unreachable at a classic level cap and transcribed regardless.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateCombatSkills`
pub fn skill_up_rolls(
    skill: u16,
    skill_max: u16,
    level: u8,
    intellect: u32,
    defence: bool,
    rng: &mut impl Rng,
) -> bool {
    let chance = skill_up_chance(skill, skill_max, level, intellect, defence);
    // `roll_chance_f` never fires on a zero chance: `rand_chance()` is drawn from `[0, 100)`.
    chance > 0.0 && rng.random_range(0.0_f64..100.0) < chance
}

/// The percent chance [`skill_up_rolls`] rolls against, split out so it can be asserted exactly.
/// `0.0` means the gain is impossible, not merely unlikely.
///
/// upstream: the body of `Player::UpdateCombatSkills` up to its `roll_chance_f`.
#[must_use]
pub fn skill_up_chance(
    skill: u16,
    skill_max: u16,
    level: u8,
    intellect: u32,
    defence: bool,
) -> f64 {
    /// Upstream's `levelCapScale`, a literal since `478a5e388`.
    const LEVEL_CAP_SCALE: f64 = 1.0;
    /// The most the intellect arm can add, as a probability.
    const MAX_INTELLECT_BONUS: f64 = 0.10;

    // Skill already capped or invalid state: nothing to gain.
    if skill_max == 0 || level == 0 || skill >= skill_max {
        return 0.0;
    }
    let room = f64::from(skill_max - skill);
    let max = f64::from(skill_max);
    let level_f = f64::from(level);

    // `skillGapLogGrowth` controls the slope of the logarithmic catch-up portion.
    let skill_gap_log_growth = 0.22 * (1.0 + (12.0 / level_f));
    let base_chance = if room >= 7.0 {
        skill_gap_log_growth.mul_add(((room + 5.0) / 12.0).ln(), (7.0 / max) * LEVEL_CAP_SCALE)
    } else {
        (room * room) / (7.0 * max) * LEVEL_CAP_SCALE
    }
    .clamp(0.0, 1.0);

    // Weapon skills gain a small bonus from intellect.
    let intellect_bonus = if defence {
        0.0
    } else {
        let (level_bracket, intellect_max) = if level <= 60 {
            (60.0, 750.0)
        } else if level <= 70 {
            (70.0, 1500.0)
        } else if level <= 80 {
            (80.0, 3000.0)
        } else {
            (255.0, 6000.0)
        };
        (MAX_INTELLECT_BONUS * (f64::from(intellect) / intellect_max) * (level_bracket / level_f))
            .clamp(0.0, MAX_INTELLECT_BONUS)
    };

    (base_chance + intellect_bonus).clamp(0.0, 1.0) * 100.0
}

// Small bounded values, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
fn to_f32(value: u32) -> f32 {
    value as f32
}

#[expect(clippy::cast_precision_loss)]
fn to_f32_i(value: i32) -> f32 {
    value as f32
}

/// The level below which a mob is gray (no XP) to a player.
///
/// upstream: `MaNGOS::XP::GetGrayLevel`.
#[must_use]
pub fn gray_level(player_level: u8) -> u8 {
    let lvl = u32::from(player_level);
    let gray = match lvl {
        0..=5 => 0,
        6..=39 => lvl - 5 - lvl / 10,
        40..=59 => lvl - 1 - lvl / 5,
        _ => lvl - 9,
    };
    u8::try_from(gray).unwrap_or(0)
}

/// Whether `mob_level` is trivial (no XP) to a unit of `player_level` — the per-bracket
/// level-difference cutoff. This is the zero-XP gate (it differs from [`gray_level`] only at
/// level 60, where mobs 48–51 still pay XP). upstream: `MaNGOS::XP::IsTrivialLevelDifference`.
#[must_use]
pub fn is_trivial_level(player_level: u8, mob_level: u8) -> bool {
    if player_level <= mob_level {
        return false;
    }
    let diff = u32::from(player_level - mob_level);
    let cutoff = match player_level / 5 {
        0 | 1 => 4,
        2 | 3 => 5,
        4 | 5 => 6,
        6 | 7 => 7,
        8 => 8,
        9 => 9,
        10 => 10,
        11 => 11,
        _ => 12,
    };
    diff > cutoff
}

/// The "green" con range for `level` — the level band within which a kill/quest begins its
/// low-level reputation/XP taper. upstream: `MaNGOS::XP::GetQuestGreenRange`.
#[must_use]
pub fn green_range(level: u8) -> u8 {
    match level / 5 {
        0 | 1 => 4,
        2 | 3 => 5,
        4 | 5 => 6,
        6 | 7 => 7,
        8 => 8,
        9 => 9,
        10 => 10,
        11 => 11,
        _ => 12,
    }
}

/// Experience for killing `mob_level` at `player_level` (0 for trivial kills). Elites give 2.5× in a
/// 5-man dungeon, 2.0× elsewhere; `experience_multiplier` is the creature's per-template scalar.
///
/// `damage_done_fraction` is the share of the victim's max health dealt by units outside the
/// tapper's group; the award scales down by it (a full-health share zeroes the XP). `kill_rate` is
/// `Rate.XP.Kill`, applied last, after the gain has been truncated to a whole number.
///
/// upstream: `MaNGOS::XP::BaseGain`/`Gain` (`GetZeroDifference` taper below the player's level, the
/// `IsNoRaid` 2.5× elite branch, `ExperienceMultiplier`, and `GetModifierXpBasedOnDamageReceived`).
// XP values are small bounded quantities, far inside f32 precision.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
#[must_use]
pub fn xp_gain(
    player_level: u8,
    mob_level: u8,
    elite: bool,
    in_5man_dungeon: bool,
    experience_multiplier: f32,
    damage_done_fraction: f32,
    kill_rate: f32,
) -> u32 {
    let base = f32::from(player_level) * 5.0 + 45.0;
    let xp = if mob_level >= player_level {
        let diff = f32::from((mob_level - player_level).min(4));
        base * (1.0 + 0.05 * diff)
    } else {
        if is_trivial_level(player_level, mob_level) {
            return 0;
        }
        let zd = match player_level {
            0..=7 => 5.0,
            8..=9 => 6.0,
            10..=11 => 7.0,
            12..=15 => 8.0,
            16..=19 => 9.0,
            20..=29 => 11.0,
            30..=39 => 12.0,
            40..=44 => 13.0,
            45..=49 => 14.0,
            50..=54 => 15.0,
            55..=59 => 16.0,
            _ => 17.0,
        };
        base * (1.0 - f32::from(player_level - mob_level) / zd)
    };
    let xp = if elite {
        xp * if in_5man_dungeon { 2.5 } else { 2.0 }
    } else {
        xp
    };
    let xp = xp * experience_multiplier;
    // `GetModifierXpBasedOnDamageReceived(uint32 xp)` takes the gain as a `uint32`, so the float
    // is truncated to a whole number on every kill, whether or not anyone else did damage.
    let mut xp = xp.max(0.0) as u32;
    // Non-tapper damage scales the award down (`xp *= (1.f - percentageHp)` on the `uint32`, which
    // truncates again); a full-health share zeroes it.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::GetModifierXpBasedOnDamageReceived`
    // (:12072-12084)
    if xp != 0 && damage_done_fraction > 0.0 {
        if damage_done_fraction >= 1.0 {
            return 0;
        }
        xp = (xp as f32 * (1.0 - damage_done_fraction)) as u32;
    }
    // Round to nearest, ties to even — `Gain`'s `nearbyint` under the default FP rounding mode.
    // (Plain `round` would round halves away from zero, off-by-one at exact `.5` over even ints.)
    // upstream: classic/src/game/Tools/Formulas.h `MaNGOS::XP::Gain` (:385-387 —
    // `nearbyint(xp_gain * sWorld.getConfig(CONFIG_FLOAT_RATE_XP_KILL))`)
    (xp as f32 * kill_rate).max(0.0).round_ties_even() as u32
}

/// The pre-3.0 partial-resist outcome distribution, anchored per whole percent of effective
/// magic resistance: chances ×100 for resisting 0/25/50/75/100% of the damage. Looked up by
/// interpolation, mirroring the reference's inflated 0.01%-step table.
///
/// upstream: Unit.cpp `SPELL_PARTIAL_RESIST_DISTRIBUTION` (`InitSpellPartialResistDistribution`).
const PARTIAL_RESIST_ANCHORS: [[u32; 5]; 101] = [
    [10000, 0, 0, 0, 0],
    [9700, 200, 100, 0, 0],
    [9400, 400, 200, 0, 0],
    [9000, 800, 200, 0, 0],
    [8700, 1000, 300, 0, 0],
    [8400, 1200, 400, 0, 0],
    [8200, 1300, 400, 100, 0],
    [7900, 1500, 500, 100, 0],
    [7600, 1700, 600, 100, 0],
    [7300, 1900, 700, 100, 0],
    [6900, 2300, 700, 100, 0],
    [6600, 2500, 800, 100, 0],
    [6300, 2700, 900, 100, 0],
    [6000, 2900, 1000, 100, 0],
    [5800, 3000, 1000, 200, 0],
    [5400, 3300, 1100, 200, 0],
    [5100, 3600, 1100, 200, 0],
    [4800, 3800, 1200, 200, 0],
    [4400, 4200, 1200, 200, 0],
    [4100, 4400, 1300, 200, 0],
    [3700, 4800, 1300, 200, 0],
    [3400, 5000, 1400, 200, 0],
    [3100, 5200, 1500, 200, 0],
    [3000, 5200, 1500, 200, 100],
    [2800, 5300, 1500, 300, 100],
    [2500, 5500, 1600, 300, 100],
    [2400, 5400, 1700, 400, 100],
    [2300, 5300, 1800, 500, 100],
    [2200, 5100, 2100, 500, 100],
    [2100, 5000, 2200, 600, 100],
    [2000, 4900, 2400, 600, 100],
    [1900, 4700, 2600, 700, 100],
    [1800, 4600, 2700, 800, 100],
    [1700, 4400, 3000, 800, 100],
    [1600, 4300, 3100, 900, 100],
    [1500, 4200, 3200, 1000, 100],
    [1400, 4100, 3300, 1100, 100],
    [1300, 3900, 3600, 1100, 100],
    [1300, 3600, 3800, 1200, 100],
    [1200, 3500, 3900, 1300, 100],
    [1100, 3400, 4000, 1400, 100],
    [1000, 3300, 4100, 1500, 100],
    [900, 3100, 4400, 1500, 100],
    [800, 3000, 4500, 1600, 100],
    [800, 2700, 4700, 1700, 100],
    [700, 2600, 4800, 1800, 100],
    [600, 2500, 4900, 1900, 100],
    [600, 2300, 5000, 1900, 200],
    [500, 2200, 5100, 2000, 200],
    [300, 2200, 5300, 2000, 200],
    [200, 2100, 5400, 2100, 200],
    [200, 2000, 5300, 2200, 300],
    [200, 2000, 5100, 2200, 500],
    [200, 1900, 5000, 2300, 600],
    [100, 1900, 4900, 2500, 600],
    [100, 1800, 4800, 2600, 700],
    [100, 1700, 4700, 2700, 800],
    [100, 1600, 4500, 3000, 800],
    [100, 1500, 4400, 3100, 900],
    [100, 1500, 4100, 3300, 1000],
    [100, 1400, 4000, 3400, 1100],
    [100, 1300, 3900, 3500, 1200],
    [100, 1200, 3800, 3600, 1300],
    [100, 1100, 3600, 3900, 1300],
    [100, 1100, 3300, 4100, 1400],
    [100, 1000, 3200, 4200, 1500],
    [100, 900, 3100, 4300, 1600],
    [100, 800, 3000, 4400, 1700],
    [100, 800, 2700, 4600, 1800],
    [100, 700, 2600, 4700, 1900],
    [100, 600, 2400, 4900, 2000],
    [100, 600, 2200, 5000, 2100],
    [100, 500, 2100, 5100, 2200],
    [100, 500, 1800, 5300, 2300],
    [100, 400, 1700, 5400, 2400],
    [100, 300, 1600, 5500, 2500],
    [100, 300, 1500, 5300, 2800],
    [100, 200, 1500, 5200, 3000],
    [0, 200, 1500, 5200, 3100],
    [0, 200, 1400, 5000, 3400],
    [0, 200, 1300, 4800, 3700],
    [0, 200, 1300, 4400, 4100],
    [0, 200, 1200, 4200, 4400],
    [0, 200, 1200, 3800, 4800],
    [0, 200, 1100, 3600, 5100],
    [0, 200, 1100, 3300, 5400],
    [0, 200, 1000, 3000, 5800],
    [0, 100, 1000, 2900, 6000],
    [0, 100, 900, 2700, 6300],
    [0, 100, 800, 2500, 6600],
    [0, 100, 700, 2300, 6900],
    [0, 100, 700, 1900, 7300],
    [0, 100, 600, 1700, 7600],
    [0, 100, 500, 1500, 7900],
    [0, 100, 400, 1300, 8200],
    [0, 0, 400, 1200, 8400],
    [0, 0, 300, 1000, 8700],
    [0, 0, 200, 800, 9000],
    [0, 0, 200, 400, 9400],
    [0, 0, 100, 200, 9700],
    [0, 0, 0, 0, 10000],
];

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    #[test]
    fn fist_and_spear_map_to_their_vanilla_skill_lines() {
        // The 1.12 values: fist → SKILL_UNARMED (162), spear → SKILL_ASSASSINATION (253),
        // not the modern fist-weapons line (473) or a non-existent 297.
        assert_eq!(weapon_skill_id(2, 13), 162, "fist weapon → unarmed");
        assert_eq!(weapon_skill_id(2, 17), 253, "spear → assassination");
        // A couple of unchanged anchors.
        assert_eq!(weapon_skill_id(2, 7), 43, "one-handed sword");
        assert_eq!(weapon_skill_id(2, 15), 173, "dagger");
    }

    /// An evenly matched player attacking a creature.
    fn base_side() -> MeleeSide {
        MeleeSide {
            attacker_skill: 300,
            victim_defense: 300,
            attacker_is_player: true,
            victim_is_player: false,
            victim_is_player_unit: false,
            attacker_can_glance: true,
            attacker_can_crush: false,
            crit_chance: 5.0,
            base_dodge: 5.0,
            block_chance: 0.0,
            behind: false,
            victim_sitting: false,
            dual_wield_penalty: false,
            bonus_dodge: 0.0,
            bonus_parry: 0.0,
            bonus_miss: 0.0,
            attacker_hit: 0.0,
            victim_cannot_react: false,
            victim_level: 60,
            attacker_level: 60,
            attacker_is_wand_user: false,
            crit_taken: 0.0,
            ranged: false,
            melee_school_resist_percent: 0.0,
            can_parry: true,
        }
    }

    // ── `Unit::CalculateEffectiveDazeChance` ────────────────────────────────────────────────────

    /// An even fight between a level-30-or-older victim and its attacker is a flat 20% daze — the
    /// base with no skill-difference term at all.
    #[test]
    fn an_even_fight_dazes_a_grown_victim_one_blow_in_five() {
        // Arrange: a level-60 victim at 300 defense against an attacker of 300 weapon skill.
        let side = MeleeSide {
            victim_level: 60,
            attacker_skill: 300,
            victim_defense: 300,
            ..base_side()
        };

        // Act + Assert
        assert!((effective_daze_chance(&side) - 20.0).abs() < 1e-4);
    }

    /// The base is tapered for a victim under level 30 — `0.65 × level + 0.5`, so a fresh level-1
    /// character is dazed on barely one blow in a hundred rather than one in five.
    #[test]
    fn a_victim_under_thirty_is_dazed_on_a_tapered_base() {
        // Arrange: three victims either side of the level-30 boundary, each evenly matched so only
        // the base survives.
        let at = |level: u8, skill: u32| {
            effective_daze_chance(&MeleeSide {
                victim_level: level,
                attacker_skill: skill,
                victim_defense: skill,
                ..base_side()
            })
        };

        // Act + Assert
        assert!((at(1, 5) - 1.15).abs() < 1e-4, "0.65 × 1 + 0.5");
        assert!((at(29, 145) - 19.35).abs() < 1e-4, "0.65 × 29 + 0.5");
        assert!(
            (at(30, 150) - 20.0).abs() < 1e-4,
            "30 is the first level on the flat 20"
        );
    }

    /// The skill term is the MISS term premultiplied by 4 (0.16/point, not 0.04) — because the base
    /// it rides on is 20% rather than 5% — and its polarity is the reverse of every avoidance band:
    /// the attacker's skill *minus* the victim's defense, so out-defending the attacker is what
    /// suppresses the daze.
    #[test]
    fn the_daze_skill_term_runs_four_times_the_miss_term_and_favours_the_defender() {
        // Arrange: a level-60 victim, once out-skilled by 25 points and once out-defending by 25.
        let with = |skill: u32, defense: u32| {
            effective_daze_chance(&MeleeSide {
                victim_level: 60,
                attacker_skill: skill,
                victim_defense: defense,
                ..base_side()
            })
        };

        // Act
        let out_skilled = with(325, 300);
        let out_defended = with(300, 325);

        // Assert: ±25 × 0.16 = ±4 points around the 20% base.
        assert!((out_skilled - 24.0).abs() < 1e-4);
        assert!((out_defended - 16.0).abs() < 1e-4);
    }

    /// The chance is capped at 40% however far the attacker out-skills the victim, and floored at 0
    /// however far it is out-defended — a level-60 mob needs +125 skill (25 levels) to reach the cap,
    /// which is why an ordinary fight never sees it.
    #[test]
    fn the_daze_chance_is_capped_at_forty_percent_and_floored_at_zero() {
        // Arrange
        let with = |skill: u32, defense: u32| {
            effective_daze_chance(&MeleeSide {
                victim_level: 60,
                attacker_skill: skill,
                victim_defense: defense,
                ..base_side()
            })
        };

        // Act + Assert: +125 is exactly the cap, +126 cannot exceed it, and −125 bottoms out.
        assert!((with(425, 300) - 40.0).abs() < 1e-4);
        assert!((with(1_000, 300) - 40.0).abs() < 1e-4);
        assert!(with(300, 500).abs() < 1e-4, "20 − 200 × 0.16 is negative");
    }

    /// A wand user's glancing CHANCE is its own level (flat 30 from level 30 up), not the martial
    /// classes' flat 10 — a 20-point band error on every swing of every level-30+ priest, mage or
    /// warlock, and the other way round below 30.
    ///
    /// Measured 2026-08-01 against the live `vanilla.characters`: 7,047 of 21,811 characters are
    /// wand users (priest 2,679 / mage 2,167 / warlock 2,201), 504 of them level 30+.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveGlanceChance` (:3348)
    #[test]
    fn a_wand_user_glances_on_its_own_level_not_the_martial_flat_ten() {
        // Arrange — a level-40 mage at its skill cap against an equal-skill creature (no
        // difference term).
        let mut side = base_side();
        side.attacker_is_wand_user = true;
        side.attacker_level = 40;
        side.attacker_skill = 200;
        side.victim_defense = 200;

        // Act / Assert — level 30 and up is the flat 30.
        assert!(
            (effective_glance_chance(&side) - 30.0).abs() < 1e-4,
            "a level-40 wand user glances at 30%, got {}",
            effective_glance_chance(&side)
        );

        // Below 30 the band IS the attacker's level.
        side.attacker_level = 5;
        side.attacker_skill = 25;
        side.victim_defense = 25;
        assert!(
            (effective_glance_chance(&side) - 5.0).abs() < 1e-4,
            "a level-5 wand user glances at 5%, got {}",
            effective_glance_chance(&side)
        );

        // The martial arm is untouched at any level.
        side.attacker_is_wand_user = false;
        side.attacker_level = 40;
        side.attacker_skill = 200;
        side.victim_defense = 200;
        assert!(
            (effective_glance_chance(&side) - 10.0).abs() < 1e-4,
            "a martial class keeps the flat 10, got {}",
            effective_glance_chance(&side)
        );

        // Both arms add 2 per point of defense over weapon skill.
        side.attacker_is_wand_user = true;
        side.attacker_skill = 185; // difference 15
        assert!(
            (effective_glance_chance(&side) - 60.0).abs() < 1e-4,
            "30 + 15 × 2, got {}",
            effective_glance_chance(&side)
        );

        // The wand arm carries a `TYPEID_PLAYER` gate: a player-controlled pet of a wand-user
        // class still glances on the flat 10.
        side.attacker_skill = 200;
        side.attacker_is_player = false;
        assert!(
            (effective_glance_chance(&side) - 10.0).abs() < 1e-4,
            "a non-player attacker never takes the wand arm, got {}",
            effective_glance_chance(&side)
        );
    }

    /// The crit band's skill-difference term is measured with the attacker's WEAPON skill only
    /// against a victim that is not player-controlled. Against a player (or a player's pet)
    /// upstream substitutes `GetSkillMaxForLevel(victim)` — the attacker's own `level × 5` — so an
    /// untrained weapon costs no crit in PvP, while the port charged `0.04` per missing point.
    ///
    /// Measured 2026-08-01 against the live `vanilla.character_skill`: 76,763 of 88,167 weapon-skill
    /// rows sit BELOW their owner's `level × 5`, across 21,802 of 21,811 characters.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance` (:3764)
    #[test]
    fn the_crit_skill_term_ignores_weapon_skill_against_a_player_victim() {
        // Arrange — a level-60 attacker with a 50-point weapon-skill deficit.
        let mut side = base_side();
        side.attacker_level = 60;
        side.attacker_skill = 250;
        side.victim_defense = 300;
        side.crit_chance = 5.0;

        // Act / Assert — against a creature the deficit bites at 0.2/point: 5 − 50 × 0.2 = 0.
        assert!(
            effective_crit_chance(&side).abs() < f32::EPSILON,
            "weapon skill counts vs a creature, got {}",
            effective_crit_chance(&side)
        );

        // Against a player the attacker's level cap (60 × 5 = 300) is substituted, so there is no
        // difference at all and the base chance survives whole.
        side.victim_is_player = true;
        assert!(
            (effective_crit_chance(&side) - 5.0).abs() < 1e-4,
            "an untrained weapon must cost no crit in PvP, got {}",
            effective_crit_chance(&side)
        );
    }

    /// The glancing CHANCE measures the attacker's weapon skill CAPPED at its own level maximum, so
    /// +weapon-skill gear cannot buy glancing blows away past the cap. (`glance_amount`, the damage
    /// band, is deliberately uncapped upstream — "Pre-2.0.1: uncapped skill value".)
    ///
    /// Measured 2026-08-01 against the live `vanilla.character_skill`: 73 weapon-skill rows across
    /// 11 characters already sit ABOVE their owner's `level × 5`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveGlanceChance`'s
    /// `const uint32 skill = std::min(GetWeaponSkillValue(attType, victim), cap);` (:3343-3344)
    #[test]
    fn the_glance_chance_caps_weapon_skill_at_the_level_maximum() {
        // Arrange — a level-60 warrior wearing +25 sword skill (325) against a 300-defense victim.
        let mut side = base_side();
        side.attacker_level = 60;
        side.attacker_skill = 325;
        side.victim_defense = 300;

        // Act / Assert — the cap (300) makes the difference 0, so the flat 10 stands. Uncapped it
        // would read 10 − 25 × 2 = −40, clamped to 0: no glancing blows at all.
        assert!(
            (effective_glance_chance(&side) - 10.0).abs() < 1e-4,
            "skill past the level cap must not reduce the glancing band, got {}",
            effective_glance_chance(&side)
        );
    }

    /// The victim's crit-TAKEN auras ride in AFTER the `CanCrit` gate and after the
    /// `chance < 0.005f` bail, so they can neither open nor close the band: an attacker with no crit
    /// of its own stays at zero, and a sitting player's auto-crit still turns on the attacker's own
    /// chance alone.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCritChance` (:3747) +
    /// classic/src/game/Entities/Unit.h `Unit::CanCrit` (:1558)
    #[test]
    fn crit_taken_is_folded_in_after_the_can_crit_gate() {
        // Arrange — an attacker debuffed out of critting, against a crit-taken-buffed victim.
        let mut side = base_side();
        side.crit_chance = 0.0;
        side.crit_taken = 10.0;

        // Act / Assert — the own-chance bail wins; crit-taken cannot resurrect the band.
        assert!(
            effective_crit_chance(&side).abs() < f32::EPSILON,
            "an attacker that cannot crit stays at 0, got {}",
            effective_crit_chance(&side)
        );

        // With an own chance the crit-taken term adds on top (after the difference term).
        side.crit_chance = 5.0;
        assert!(
            (effective_crit_chance(&side) - 15.0).abs() < 1e-4,
            "own 5 + taken 10 at equal skill, got {}",
            effective_crit_chance(&side)
        );

        // A NEGATIVE crit-taken (Sleight of Hand 30892/30893) trims the band but must not have
        // closed the `CanCrit` gate: the sitting-victim auto-crit reads the own chance only.
        let mut sitting = base_side();
        sitting.victim_is_player = true;
        sitting.victim_sitting = true;
        sitting.victim_is_player_unit = true;
        sitting.crit_chance = 1.0;
        sitting.crit_taken = -2.0;
        let mut rng = rand::rngs::StdRng::seed_from_u64(11);
        assert_eq!(
            roll_melee(&sitting, &mut rng),
            MeleeOutcome::Crit,
            "a sitting player victim is auto-crit on the attacker's own chance"
        );
    }

    /// A player who has not learned parry gets NO parry band — not the 5% base, and not a
    /// `SPELL_AURA_MOD_PARRY_PERCENT` bonus on top of it either.
    ///
    /// `Player::Player` sets `m_canParry = false` (Player.cpp:583) and only `Spell::EffectParry`
    /// (effect 22, the passive rows 3124 / 3127 / 18848) turns it on. `Player::UpdateParryPercentage`
    /// runs its whole body inside `if (CanParry())`, so `m_modParryChance` stays `0` and
    /// `GetParryChance()` — `(TYPEID_UNIT ? 5 : 0) + m_modParryChance` — returns `0` for such a
    /// player. `CalculateEffectiveParryChance` then bails at `chance < 0.005f`, before the
    /// skill-difference term, and `CanParryInCombat` refuses the die slot outright.
    ///
    /// Measured 2026-08-01 against the live `vanilla.character_spell`: 1,387 of 21,811 characters
    /// hold one of the three rows, so 20,424 were parrying with a 5% band they should not have had.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetParryChance` /
    /// `Unit::CanParryInCombat`
    #[test]
    fn a_victim_that_cannot_parry_opens_no_parry_band() {
        // Arrange — a player victim, evenly matched, carrying a Deflection-sized parry aura.
        let mut side = base_side();
        side.victim_is_player = true;
        side.bonus_parry = 5.0;

        // Act / Assert — with the passive learned it is the usual 5% base + aura.
        side.can_parry = true;
        assert!(
            (avoidance(&side).parry - 10.0).abs() < 1e-4,
            "a parry-capable victim keeps the 5% base + aura, got {}",
            avoidance(&side).parry
        );

        // Without it the band is closed entirely — the aura does not resurrect it.
        side.can_parry = false;
        assert!(
            avoidance(&side).parry.abs() < f32::EPSILON,
            "a victim that cannot parry must open no band, got {}",
            avoidance(&side).parry
        );

        // And a creature victim (which always can) is unaffected by the new gate.
        let mut creature = base_side();
        creature.victim_is_player = false;
        assert!((avoidance(&creature).parry - 5.0).abs() < 1e-4);
    }

    /// `SPELL_AURA_MOD_PARRY_PERCENT` (47) raises the victim's parry band on top of the 5% base,
    /// exactly as `SPELL_AURA_MOD_DODGE_PERCENT` raises dodge: hunter Deterrence (19263) is `+25`,
    /// the Deflection talent ranks `+1`…`+5`, Nimble Reflexes (3238) `+50` on a creature. It is
    /// still zeroed by everything that forbids a parry — a ranged swing, an attack from behind, a
    /// stunned victim. upstream: classic/src/game/Entities/Unit.cpp
    /// `Unit::CalculateEffectiveParryChance` (`chance += GetParryChance()`).
    #[test]
    fn parry_auras_raise_the_parry_band() {
        // Deflection rank 5 (13856, +5): 5% base + 5%, no skill difference.
        let mut side = base_side();
        side.bonus_parry = 5.0;
        assert!(
            (avoidance(&side).parry - 10.0).abs() < 1e-4,
            "aura 47 must add to the 5% parry base, got {}",
            avoidance(&side).parry
        );

        // Deterrence (19263, +25) against an attacker 15 skill points ahead: 5 + 25 − 15×0.04.
        let mut side = base_side();
        side.victim_is_player = true;
        side.attacker_is_player = false;
        side.attacker_skill = 315;
        side.bonus_parry = 25.0;
        assert!((avoidance(&side).parry - 29.4).abs() < 1e-4);

        // A ranged swing is never parried, however much +parry the victim carries.
        let mut side = base_side();
        side.bonus_parry = 25.0;
        side.ranged = true;
        assert!((avoidance(&side).parry).abs() < f32::EPSILON);

        // Nor is an attack from behind, or one on a stunned victim.
        let mut side = base_side();
        side.bonus_parry = 25.0;
        side.behind = true;
        assert!((avoidance(&side).parry).abs() < f32::EPSILON);
        let mut side = base_side();
        side.bonus_parry = 25.0;
        side.victim_cannot_react = true;
        assert!((avoidance(&side).parry).abs() < f32::EPSILON);

        // A −parry aura (Decreased Parry 1, 21352, −2) trims the band but never below zero.
        let mut side = base_side();
        side.bonus_parry = -50.0;
        assert!((avoidance(&side).parry).abs() < f32::EPSILON);
    }

    #[test]
    fn equal_skill_mostly_hits() {
        // Arrange: evenly matched player vs creature.
        let side = base_side();
        let mut rng = rand::rng();

        // Act
        let mut hits = 0;
        for _ in 0..1_000 {
            if matches!(
                roll_melee(&side, &mut rng),
                MeleeOutcome::Hit | MeleeOutcome::Crit
            ) {
                hits += 1;
            }
        }

        // Assert: miss 5 + dodge 5 + parry 5 + glance 10 ≈ 25% non-hits; allow wide slack.
        assert!(hits > 600, "mostly lands, got {hits}/1000");
    }

    #[test]
    fn spell_miss_grows_steeply_past_two_levels_over() {
        // Arrange / Act: equal levels, +2, and +3 against a creature.
        let equal = spell_miss_chance(10, 10, false, 0.0);
        let two_over = spell_miss_chance(10, 12, false, 0.0);
        let three_over = spell_miss_chance(10, 13, false, 0.0);

        // Assert: 4% base, +1%/level to +2, then 11%/level (the NPC factor).
        assert!((equal - 4.0).abs() < f32::EPSILON, "got {equal}");
        assert!((two_over - 6.0).abs() < f32::EPSILON, "got {two_over}");
        assert!((three_over - 17.0).abs() < f32::EPSILON, "got {three_over}");
    }

    #[test]
    fn spell_miss_never_drops_below_one_percent() {
        // Arrange / Act: a victim five levels below with +hit stacked on.
        let chance = spell_miss_chance(10, 5, false, 10.0);

        // Assert: pre-WotLK floor.
        assert!((chance - 1.0).abs() < f32::EPSILON, "got {chance}");
    }

    #[test]
    fn magic_resistance_converts_through_attacker_skill() {
        // Arrange / Act: 60 resistance against a level-20 caster (skill 100 floor).
        let percent = magic_resistance_percent(60, 20, 20, true, true);

        // Assert: 60/100 × 100 × 0.75 = 45%.
        assert!((percent - 45.0).abs() < 0.001, "got {percent}");
    }

    #[test]
    fn zero_resistance_never_partially_resists() {
        // Arrange
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act / Assert
        for _ in 0..100 {
            assert_eq!(roll_partial_resist(0.0, false, &mut rng), 0);
        }
    }

    #[test]
    fn partial_resist_chances_match_the_anchor_rows() {
        // Arrange / Act: whole percents hit the anchors exactly.
        let zero = partial_resist_chances(0.0);
        let one = partial_resist_chances(1.0);
        let full = partial_resist_chances(100.0);

        // Assert: the reference's precalculated rows.
        assert_eq!(zero, [10000, 0, 0, 0, 0]);
        assert_eq!(one, [9700, 200, 100, 0, 0]);
        assert_eq!(full, [0, 0, 0, 0, 10000]);
    }

    #[test]
    fn ability_die_lands_dodges_at_high_defense() {
        // Arrange: a victim with overwhelming defense advantage.
        let side = MeleeSide {
            victim_defense: 400,
            ..base_side()
        };
        let mut rng = rand::rngs::StdRng::seed_from_u64(11);

        // Act
        let dodges = (0..1_000)
            .filter(|_| roll_ability_hit(&side, 0.0, false, &mut rng) == SpellAvoid::Dodge)
            .count();

        // Assert: dodge 5% + 100×0.1 NPC bonus = 15%; allow wide slack.
        assert!((50..=300).contains(&dodges), "got {dodges}/1000 dodges");
    }

    /// The combat skill-up curve, transcribed from `Player::UpdateCombatSkills` and asserted
    /// against values computed from the C++ by hand.
    ///
    /// Mutation-checked: flipping the `room >= 7` seam, dropping the `+ 5.0` or the `/ 12.0` inside
    /// the log, squaring the wrong term in the near-cap arm, giving Defense the intellect bonus,
    /// widening `MAX_INTELLECT_BONUS`, or reading the realm cap instead of the character's level
    /// each fails this test.
    #[test]
    fn the_combat_skill_up_curve_follows_the_reference_piecewise() {
        // Capped, unknown or level-zero lines cannot gain at all — upstream's three early returns.
        for (skill, max, level) in [(300_u16, 300_u16, 60_u8), (5, 0, 60), (5, 300, 0)] {
            let chance = skill_up_chance(skill, max, level, 100, false);
            assert!(
                chance < f64::EPSILON,
                "{skill}/{max} at level {level} cannot gain: {chance}"
            );
        }

        // Near-cap arm (room < 7), Defense so no intellect rider: 295/300 leaves room 5, so the
        // chance is 5² / (7 × 300) = 0.011904…, i.e. 1.1904…%.
        let near_cap = skill_up_chance(295, 300, 60, 500, true);
        assert!(
            (near_cap - (25.0 / 2100.0) * 100.0).abs() < 1e-9,
            "near-cap arm is quadratic in the room left: {near_cap}"
        );
        assert!(skill_up_chance(299, 300, 60, 0, true) < near_cap);

        // The two arms meet exactly at room = 7 — 7²/(7·max) is 7/max, and ln((7+5)/12) is zero —
        // which is what "anchors the seam at room = 7" means. Both spellings of the comparison
        // therefore agree AT the seam, so moving `>=` to `>` is a behaviourally identical edit
        // rather than an unpinned one; this asserts the continuity that makes it so.
        let seam = skill_up_chance(293, 300, 60, 0, true);
        assert!(
            (seam - (7.0 / 300.0) * 100.0).abs() < 1e-9,
            "the piecewise arms meet at room = 7: {seam}"
        );
        assert!(seam > near_cap, "the curve rises with the room left");

        // Catch-up arm (room >= 7), Defense: 7/300 + 0.22·(1 + 12/60)·ln((100 + 5)/12).
        let catch_up = skill_up_chance(200, 300, 60, 0, true);
        let expected = (7.0 / 300.0 + 0.22 * (1.0 + 12.0 / 60.0) * (105.0_f64 / 12.0).ln()) * 100.0;
        assert!(
            (catch_up - expected.clamp(0.0, 100.0)).abs() < 1e-9,
            "catch-up arm is logarithmic in the room left: {catch_up} vs {expected}"
        );

        // Intellect rides weapon lines only, is worth at most 10 percentage points, and is scored
        // against the character's own level bracket: 0.10 × (375/750) × (60/60) = 5 points.
        let defence = skill_up_chance(295, 300, 60, 375, true);
        let weapon = skill_up_chance(295, 300, 60, 375, false);
        assert!(
            (weapon - defence - 5.0).abs() < 1e-9,
            "375 intellect at level 60 is worth 5 points: {weapon} vs {defence}"
        );
        // A level-30 character with the same intellect is scored 60/30 = 2× — and clamped at 10.
        let low_level = skill_up_chance(295, 300, 30, 375, false);
        let low_defence = skill_up_chance(295, 300, 30, 375, true);
        assert!(
            (low_level - low_defence - 10.0).abs() < 1e-9,
            "the intellect bonus clamps at ten points: {low_level} vs {low_defence}"
        );
        assert!(
            (skill_up_chance(295, 300, 60, 0, false) - defence).abs() < 1e-9,
            "zero intellect adds nothing"
        );
    }

    #[test]
    fn a_skill_at_its_cap_never_rolls_a_gain() {
        let mut rng = rand::rng();
        assert!(
            !(0..200).any(|_| skill_up_rolls(300, 300, 60, 1000, false, &mut rng)),
            "a capped line cannot gain"
        );
        // A line 100 points below its cap gains often — the catch-up arm is ~59.6% there.
        let ups = (0..1_000)
            .filter(|_| skill_up_rolls(200, 300, 60, 0, true, &mut rng))
            .count();
        assert!((520..=670).contains(&ups), "got {ups}/1000 gains");
    }

    #[test]
    fn dagger_subclass_maps_to_the_dagger_skill() {
        assert_eq!(weapon_skill_id(2, 15), 173);
        assert_eq!(weapon_skill_id(2, 7), 43);
        assert_eq!(weapon_skill_id(4, 0), 162, "non-weapons train unarmed");
    }

    #[test]
    fn crit_from_agility_interpolates_by_level() {
        // Warrior classrate is 20 at level 60, so 40 agility crits for 2%.
        assert!((crit_from_agility(1, 60, 40.0) - 2.0).abs() < 1e-4);
        // ...and 3.9 at level 1, so 39 agility crits for 10%.
        assert!((crit_from_agility(1, 1, 39.0) - 10.0).abs() < 1e-4);
        // Rogue keeps a steeper level-60 rate (29 per crit).
        assert!((crit_from_agility(4, 60, 290.0) - 10.0).abs() < 1e-4);
        // Non-player class ids contribute nothing.
        assert!(crit_from_agility(0, 60, 100.0).abs() < 1e-6);
    }

    #[test]
    fn dodge_from_agility_uses_the_dodge_coefficients() {
        // Warrior shares the crit shape: 20 per dodge at 60.
        assert!((dodge_from_agility(1, 60, 40.0) - 2.0).abs() < 1e-4);
        // Rogue dodges far more cheaply than it crits (14.5 vs 29 at 60).
        assert!((dodge_from_agility(4, 60, 145.0) - 10.0).abs() < 1e-4);
        assert!(dodge_from_agility(0, 60, 100.0).abs() < 1e-6);
    }

    #[test]
    fn spell_and_heal_crit_use_the_class_level_intellect_table() {
        // Level-60 mage: 3.70 base + 300 / (14.77 + 0.65*60).
        let mage = spell_crit_from_intellect(8, 60, 300.0);
        let expected = 3.70 + 300.0 / 53.77;

        assert!((mage - expected).abs() < 1.0e-5);
        for class in [1, 3, 4] {
            assert!((spell_crit_from_intellect(class, 60, 300.0) - 0.5).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn miss_beyond_ten_skill_deficit_is_three_percent_per_level() {
        // Skill 5 vs defense 50 (diff 45, creature victim): 5 base + 1 + (45-10)*0.6 = 27%.
        // upstream: CalculateEffectiveMissChance's beyond-10 slope (0.2 + 0.4 = 0.6/point).
        let side = MeleeSide {
            attacker_skill: 5,
            victim_defense: 50,
            ..base_side()
        };
        let miss = avoidance(&side).miss;
        assert!((miss - 27.0).abs() < 0.01, "got {miss}");
    }

    #[test]
    fn attacker_hit_chance_lowers_the_miss_band() {
        // Arrange: a deficit that leaves a comfortable miss band, with and without +6% hit.
        let without = MeleeSide {
            attacker_skill: 5,
            victim_defense: 50,
            ..base_side()
        };
        let with_hit = MeleeSide {
            attacker_skill: 5,
            victim_defense: 50,
            attacker_hit: 6.0,
            ..base_side()
        };

        // Act
        let removed = avoidance(&without).miss - avoidance(&with_hit).miss;

        // Assert: +6% hit removes exactly six percentage points of miss.
        assert!((removed - 6.0).abs() < 0.001, "expected 6pp, got {removed}");
    }

    /// A creature whose `creature_template.damageschool` is elemental converts the victim's
    /// FULL-resist outcome into extra miss chance on its white swings ("original research on
    /// combat logs"). The added amount is the 100%-resist column of the partial-resist table at
    /// the victim's effective mitigation percent, divided by 100 as a float, so a column of 550
    /// adds 5.5. Upstream divides the `uint32` column before the float cast and so truncates to
    /// 5.0 — fixed here, see `UPSTREAM_BUGS.md` (An elemental swing's resist-to-miss conversion
    /// drops the fraction).
    ///
    /// 52.5% mitigation is the pinning case: the table interpolates column 4 between row 52 (500)
    /// and row 53 (600) to exactly 550, where the truncation loses half a point.
    ///
    /// Reachability (measured 2026-08-01 against the live `vanilla.creature_template`): 100
    /// templates carry a non-physical `damageschool` over 566 live spawns — fire 41/220,
    /// nature 14/83, frost 25/126, shadow 13/48, arcane 7/89.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance`
    /// (:3823-3835) — `chance += float(chances.at(SPELL_PARTIAL_RESIST_PCT_100) / 100);`
    #[test]
    fn an_elemental_white_swing_converts_full_resists_into_extra_misses() {
        // Arrange — the same swing, physical then fire-school against a 52.5%-mitigating victim.
        let mut side = base_side();
        let physical = avoidance(&side).miss;
        side.melee_school_resist_percent = 52.5;

        // Act
        let elemental = avoidance(&side).miss;

        // Assert: table column 4 = 550 → 550/100 = 5.5 points of miss, fraction kept.
        let added = elemental - physical;
        assert!(
            (added - 5.5).abs() < 1e-4,
            "expected +5.5pp of miss (550/100, not truncated), got {added}"
        );
    }

    /// The conversion is gated on `!ranged && !ability`: an Auto Shot and a Sinister Strike alike
    /// take none of it, however elemental the attacker's melee school is.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance`'s
    /// `if (!ranged && !ability)` gate (:3823).
    #[test]
    fn the_elemental_miss_conversion_skips_ranged_swings_and_abilities() {
        // Arrange — the same elemental attacker, once ranged and once on the ability die.
        let mut ranged = base_side();
        ranged.melee_school_resist_percent = 52.5;
        ranged.ranged = true;
        let mut ability = base_side();
        ability.melee_school_resist_percent = 52.5;

        // Act — the ranged white swing's own band, and the band the ability die actually rolls.
        let ranged_miss = avoidance(&ranged).miss;
        let ability_miss = ability_avoidance(&ability).miss;

        // Assert: both stay at the physical baseline (a ranged swing has no parry band, which does
        // not touch miss).
        let baseline = avoidance(&base_side()).miss;
        assert!(
            (ranged_miss - baseline).abs() < 1e-4,
            "ranged took the conversion: {ranged_miss} vs {baseline}"
        );
        assert!(
            (ability_miss - baseline).abs() < 1e-4,
            "the ability die took the conversion: {ability_miss} vs {baseline}"
        );
    }

    /// Every avoidance band short-circuits on the victim's OWN chance before the skill-difference
    /// term: `chance += GetDodgeChance(); if (chance < 0.005f) return 0.0f;` (and the same three
    /// lines for parry and block). A victim debuffed to zero dodge therefore stays at zero even
    /// against an attacker whose skill is far below its defense — the `+0.1`/point NPC bonus must
    /// not resurrect a band the victim no longer has. This is the same shape as the learned-parry
    /// gate: the skill term is applied to a chance, never used to create one.
    ///
    /// Live carrier (measured 2026-08-01 against `vanilla.spell_template`): Black Rot (**16448**,
    /// `SPELL_AURA_MOD_DODGE_PERCENT` 49, base points −11 → −10 dodge), cast by Plagued Rat (10441)
    /// through one `creature_ai_scripts` row. Negative parry carriers exist too (Decreased Parry 1,
    /// **21352**, −1) but cannot reach below the 5% base on their own.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveDodgeChance` /
    /// `CalculateEffectiveParryChance` / `CalculateEffectiveBlockChance` (`Unit.cpp:3243-3320`).
    #[test]
    fn a_band_debuffed_below_the_epsilon_is_not_resurrected_by_skill_difference() {
        // Arrange — a level-40 player (skill 200) swinging at a level-60 creature (defense 300):
        // difference 100, so the NPC dodge factor 0.1 would add a full +10 points.
        let mut side = base_side();
        side.attacker_skill = 200;
        side.victim_defense = 300;

        // Undebuffed the band is the usual 5% base plus that +10.
        assert!(
            (avoidance(&side).dodge - 15.0).abs() < 1e-4,
            "baseline band, got {}",
            avoidance(&side).dodge
        );

        // Act / Assert — Black Rot (16448, −10) puts the victim's own chance at −5, below the
        // 0.005 cutoff: upstream returns 0 before the skill term, so no band at all.
        side.bonus_dodge = -10.0;
        assert!(
            avoidance(&side).dodge.abs() < f32::EPSILON,
            "a dodge-debuffed victim opens no band, got {}",
            avoidance(&side).dodge
        );

        // The parry twin: own chance 5 − 10 = −5, and the beyond-10 NPC parry factor (0.6) would
        // otherwise add +60 on this same skill gap.
        side.bonus_dodge = 0.0;
        side.bonus_parry = -10.0;
        assert!(
            avoidance(&side).parry.abs() < f32::EPSILON,
            "a parry-debuffed victim opens no band, got {}",
            avoidance(&side).parry
        );
    }

    /// Pre-WotLK a swing whose skill difference exceeds 10 can never be made unmissable, however
    /// much `+hit%` the attacker stacks: `CalculateEffectiveMissChance` closes with
    /// `float minimum = (ability && DmgClass == MAGIC) || difference > 10 ? 1.f : 0;` and returns
    /// `max(minimum, min(chance, 100.0f))`.
    ///
    /// The subtle part is WHICH `difference` that test reads: the NPC beyond-10 arm CONSUMES the
    /// first ten points (`difference -= 10`) before the closing check, so against a creature the
    /// floor needs a raw difference above **20**, while against a player-controlled victim (no
    /// decrement) a raw difference above **10** is enough. Replicated exactly, decrement included.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveMissChance`
    /// (`Unit.cpp:3838`).
    #[test]
    fn a_wide_skill_deficit_keeps_an_unavoidable_one_percent_miss() {
        // A player victim: no decrement, so a raw difference of 11 already floors the band.
        // 5 + 11×0.04 − 9 = −3.56 → floored to 1%.
        let player_victim = |victim_defense, attacker_hit| MeleeSide {
            attacker_skill: 300,
            victim_defense,
            victim_is_player: true,
            attacker_hit,
            ..base_side()
        };
        let floored = avoidance(&player_victim(311, 9.0)).miss;
        assert!(
            (floored - 1.0).abs() < 1e-4,
            "difference 11 floors the miss band at 1%, got {floored}"
        );
        // Exactly 10 is NOT beyond 10: the band collapses to zero as before.
        let unfloored = avoidance(&player_victim(310, 9.0)).miss;
        assert!(
            unfloored.abs() < f32::EPSILON,
            "difference 10 keeps no floor, got {unfloored}"
        );

        // A creature victim: the beyond-10 arm eats the first ten points, so a raw difference of
        // 15 leaves 5 (no floor) while 25 leaves 15 (floored).
        let creature_victim = |victim_defense| MeleeSide {
            attacker_skill: 300,
            victim_defense,
            attacker_hit: 30.0,
            ..base_side()
        };
        let no_floor = avoidance(&creature_victim(315)).miss;
        assert!(
            no_floor.abs() < f32::EPSILON,
            "raw difference 15 leaves 5 after the decrement — no floor, got {no_floor}"
        );
        let floored = avoidance(&creature_victim(325)).miss;
        assert!(
            (floored - 1.0).abs() < 1e-4,
            "raw difference 25 leaves 15 after the decrement — floored, got {floored}"
        );

        // A skill ADVANTAGE never floors: a fully hit-capped attacker still misses zero.
        let advantage = MeleeSide {
            attacker_skill: 300,
            victim_defense: 200,
            attacker_hit: 10.0,
            ..base_side()
        };
        assert!(avoidance(&advantage).miss.abs() < f32::EPSILON);
    }

    #[test]
    fn crush_requires_a_fifteen_point_skill_deficit() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let creature_vs_player = |attacker_skill, victim_defense| MeleeSide {
            attacker_skill,
            victim_defense,
            attacker_is_player: false,
            attacker_can_crush: true,
            victim_is_player: true,
            ..base_side()
        };
        // Deficit 10 (< 15): the reference withholds crush entirely.
        let near = creature_vs_player(300, 290);
        let crushes = (0..2_000)
            .filter(|_| roll_melee(&near, &mut rng) == MeleeOutcome::Crush)
            .count();
        assert_eq!(crushes, 0, "deficit 10 yields no crush");
        // Deficit 25 (>= 15): crush band is 2*25 - 15 = 35%.
        let far = creature_vs_player(315, 290);
        let crushes = (0..2_000)
            .filter(|_| roll_melee(&far, &mut rng) == MeleeOutcome::Crush)
            .count();
        assert!(crushes > 0, "deficit 25 yields crushes");
    }

    /// Crushing blows measure the deficit against the victim's defense CAPPED at their own level
    /// maximum, so +defense-skill bonuses past `level × 5` cannot buy a crushing blow away — while
    /// every other band reads the uncapped value and does profit from them.
    ///
    /// Measured live: 62 vanilla `spell_template` rows carry `SPELL_AURA_MOD_SKILL` on skill 95 and
    /// 22 carry `SPELL_AURA_MOD_SKILL_TALENT`, so the over-cap case is reachable, not theoretical.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CalculateEffectiveCrushChance` (:3309) —
    /// `std::min(victim->GetDefenseSkillValue(this), victim->GetSkillMaxForLevel())`
    #[test]
    fn crush_measures_against_a_level_capped_victim_defense() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(11);
        // Arrange: a level-63 creature (skill 315) against a level-60 player whose Defense has been
        // pushed 20 points past the 300 cap by skill bonuses. Uncapped the deficit would be −5 (no
        // crush); capped at 300 it is 15, exactly on the threshold.
        let over_capped = MeleeSide {
            attacker_skill: 315,
            victim_defense: 320,
            attacker_is_player: false,
            attacker_can_crush: true,
            victim_is_player: true,
            victim_level: 60,
            ..base_side()
        };

        // Act
        let crushes = (0..4_000)
            .filter(|_| roll_melee(&over_capped, &mut rng) == MeleeOutcome::Crush)
            .count();

        // Assert: the cap keeps the crush band open at its 15% floor.
        assert!(
            crushes > 0,
            "defense above the level cap must not close the crush band"
        );
    }

    #[test]
    fn glance_band_tracks_the_skill_difference() {
        let mut rng = rand::rng();
        // Equal skill (300/300): a melee class glances roughly in [0.90, 0.99] — the 0.91..0.99
        // band rolled as integer percents (the `uint32(end*100)` cast is faithful to
        // CalculateGlanceAmount; the exact endpoints follow the f32 truncation, matching C++).
        for _ in 0..500 {
            let m = glance_amount(300, 300, false, &mut rng);
            assert!(
                (0.90..=0.99).contains(&m),
                "equal-skill melee band, got {m}"
            );
        }
        // Attacker out-skills the victim: full damage.
        assert!((glance_amount(310, 300, false, &mut rng) - 1.0).abs() < 1e-6);
        // A bigger defense gap slides the band down (never above the equal-skill floor).
        for _ in 0..500 {
            let m = glance_amount(285, 300, false, &mut rng);
            assert!(
                (0.01..0.92).contains(&m),
                "wider gap lowers the band, got {m}"
            );
        }
    }

    #[test]
    fn glancing_is_suppressed_against_level_ten_and_below() {
        // upstream: CanGlanceInCombat requires the victim be above level 10.
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);
        let low = MeleeSide {
            attacker_skill: 5,
            victim_defense: 50,
            victim_level: 10,
            ..base_side()
        };
        let glances = (0..2_000)
            .filter(|_| roll_melee(&low, &mut rng) == MeleeOutcome::Glance)
            .count();
        assert_eq!(glances, 0, "a level-10 victim never glances");

        // One level higher, the same skill gap glances freely.
        let high = MeleeSide {
            victim_level: 11,
            ..low
        };
        let glances = (0..2_000)
            .filter(|_| roll_melee(&high, &mut rng) == MeleeOutcome::Glance)
            .count();
        assert!(glances > 0, "a level-11 victim can glance");
    }

    #[test]
    fn partial_resist_bands_never_fully_resist() {
        // The outcome is a 0..4 band and the resisted fraction is `outcome / 5`, so a partial
        // resist shaves at most 80% — full (100%) resist is the separate resist die, not this
        // wheel. Guards against a regression to the wrong divisor (which would zero the hit).
        let mut rng = rand::rng();
        for _ in 0..1_000 {
            let outcome = roll_partial_resist(90.0, true, &mut rng);
            assert!(outcome <= 4, "outcome stays within the five bands");
            assert!(
                100 * outcome / SPELL_PARTIAL_RESIST_BANDS <= 80,
                "a partial resist never removes the whole hit"
            );
        }
    }

    #[test]
    fn base_dodge_matches_the_class_table() {
        for (class, want) in [
            (1u8, 0.0f32),
            (2, 0.75),
            (3, 0.64),
            (5, 3.0),
            (8, 3.25),
            (11, 0.75),
        ] {
            assert!(
                (base_dodge_percent(class) - want).abs() < 1e-4,
                "class {class} base dodge"
            );
        }
    }

    #[test]
    fn gray_level_follows_the_reference_brackets() {
        assert_eq!(gray_level(5), 0, "no mob is gray before level 6");
        assert_eq!(gray_level(10), 4);
        assert_eq!(gray_level(40), 31);
        assert_eq!(gray_level(60), 51);
    }

    #[test]
    fn equal_level_kill_pays_the_base_gain() {
        // Arrange / Act: level 5 vs level 5 — base gain is 5×5+45.
        let xp = xp_gain(5, 5, false, false, 1.0, 0.0, 1.0);

        // Assert
        assert_eq!(xp, 70);
    }

    #[test]
    fn higher_mobs_pay_a_per_level_bonus_capped_at_four() {
        assert_eq!(
            xp_gain(5, 7, false, false, 1.0, 0.0, 1.0),
            77,
            "+5% per level above"
        );
        assert_eq!(
            xp_gain(5, 11, false, false, 1.0, 0.0, 1.0),
            xp_gain(5, 9, false, false, 1.0, 0.0, 1.0),
            "the bonus caps at four levels"
        );
    }

    #[test]
    fn lower_mobs_taper_and_gray_pays_nothing() {
        // Level 10's zero-difference is 7: 95 × (1 − 2/7) = 67.86, truncated to 67 by
        // `GetModifierXpBasedOnDamageReceived`'s `uint32` parameter before `nearbyint` sees it.
        assert_eq!(xp_gain(10, 8, false, false, 1.0, 0.0, 1.0), 67);
        assert_eq!(
            xp_gain(10, 4, false, false, 1.0, 0.0, 1.0),
            0,
            "gray kills award no experience"
        );
    }

    /// The base gain is truncated to a whole number before anything else touches it: the
    /// `uint32` parameter of `GetModifierXpBasedOnDamageReceived` cuts 67.86 to 67, the
    /// damage-share multiply on that `uint32` truncates again, and only then does `Rate.XP.Kill`
    /// scale it under `nearbyint`.
    ///
    /// upstream: classic/src/game/Tools/Formulas.h `MaNGOS::XP::Gain` (:385-387),
    /// classic/src/game/Entities/Unit.cpp `Unit::GetModifierXpBasedOnDamageReceived`
    /// (:12072-12084)
    #[test]
    fn the_kill_gain_is_truncated_before_the_share_and_the_rate() {
        // 67 × 0.75 = 50.25, truncated to 50 (not round(67.86 × 0.75) = 51).
        assert_eq!(xp_gain(10, 8, false, false, 1.0, 0.25, 1.0), 50);
        // 67 × 1.5 = 100.5, nearbyint (ties to even) gives 100 (not round(67.86 × 1.5) = 102).
        assert_eq!(xp_gain(10, 8, false, false, 1.0, 0.0, 1.5), 100);
    }

    #[test]
    fn a_level_sixty_still_earns_from_high_forties_mobs() {
        // The trivial cutoff at 60 is diff > 12, so mobs 48–51 still pay XP — where the gray-level
        // gate (gray = 51) wrongly zeroed them. upstream: IsTrivialLevelDifference.
        assert!(!is_trivial_level(60, 48), "a 48 mob is not trivial to a 60");
        assert!(
            xp_gain(60, 48, false, false, 1.0, 0.0, 1.0) > 0,
            "level-60 grinding 48s earns XP"
        );
        assert!(is_trivial_level(60, 47), "a 47 mob is trivial to a 60");
        assert_eq!(xp_gain(60, 47, false, false, 1.0, 0.0, 1.0), 0);
    }

    #[test]
    fn armor_follows_the_reference_curve() {
        // Arrange: level-10 attacker vs 500 armor -> t = 50/125 = 0.4 -> 28.57% reduction.
        let reduced = armor_reduced_damage(10, 500, 100.0);

        // Assert
        assert!((reduced - 71.428).abs() < 0.01, "got {reduced}");
        // The cap: absurd armor stops at 75%.
        assert!((armor_reduced_damage(1, 1_000_000, 100.0) - 25.0).abs() < 0.01);
        // A landed hit never drops below 1.
        assert!((armor_reduced_damage(60, 10_000, 1.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn shielded_victims_block_some_swings() {
        // Arrange: a saturated block band carved after miss/dodge/parry.
        let mut side = base_side();
        side.block_chance = 100.0;
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act
        let blocks = (0..200)
            .filter(|_| roll_melee(&side, &mut rng) == MeleeOutcome::Block)
            .count();

        // Assert: everything past miss/dodge/parry blocked.
        assert!(blocks > 120, "expected a dominant block band, got {blocks}");
    }

    #[test]
    fn attacks_from_behind_cannot_be_parried_or_blocked() {
        // Arrange
        let mut side = base_side();
        side.block_chance = 100.0;
        side.behind = true;
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act / Assert
        for _ in 0..200 {
            let outcome = roll_melee(&side, &mut rng);
            assert!(
                !matches!(outcome, MeleeOutcome::Parry | MeleeOutcome::Block),
                "behind the victim there is no parry or block"
            );
        }
    }

    #[test]
    fn ranged_attacks_cannot_be_parried_but_can_be_blocked() {
        // Arrange: a victim that would otherwise parry and block everything.
        let mut side = base_side();
        side.victim_is_player = true;
        side.block_chance = 100.0;
        side.ranged = true;
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act / Assert: no parry ever (RANGED_ATTACK zeroes it), but blocks still land — the
        // reference only removes parry for ranged, not block/dodge/glancing.
        let mut blocks = 0;
        for _ in 0..400 {
            let outcome = roll_melee(&side, &mut rng);
            assert_ne!(
                outcome,
                MeleeOutcome::Parry,
                "ranged attacks are never parried"
            );
            if outcome == MeleeOutcome::Block {
                blocks += 1;
            }
        }
        assert!(blocks > 0, "a shielded victim still blocks ranged shots");
    }

    #[test]
    fn sitting_players_eat_critical_hits() {
        // Arrange
        let mut side = base_side();
        side.victim_is_player = true;
        side.victim_sitting = true;
        side.victim_is_player_unit = true;
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act / Assert: every connecting swing crits.
        for _ in 0..200 {
            let outcome = roll_melee(&side, &mut rng);
            assert!(
                matches!(outcome, MeleeOutcome::Miss | MeleeOutcome::Crit),
                "a sitting player victim turns hits into crits, got {outcome:?}"
            );
        }
    }

    /// The sitting-player auto-crit is gated on the ATTACKER being able to crit at all:
    /// `RollMeleeOutcomeAgainst` takes the two-sided (miss/crit) die only
    /// `if (pVictim->GetTypeId() == TYPEID_PLAYER && !pVictim->IsStandState() && CanCrit(attType))`,
    /// and `Unit::CanCrit(WeaponAttackType)` is `GetCritChance(attType) >= 0.005f`. An attacker
    /// whose crit chance has been debuffed away falls through to the ORDINARY die — it does not
    /// simply lose the crit band, it regains dodge/parry/block/glance/crush.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RollMeleeOutcomeAgainst` (`Unit.cpp:2730`)
    /// + classic/src/game/Entities/Unit.h `Unit::CanCrit` (`Unit.h:1558`).
    #[test]
    fn a_crit_incapable_attacker_does_not_auto_crit_a_sitting_player() {
        // Arrange — a sitting player victim, attacker crit debuffed to nothing.
        let mut side = base_side();
        side.victim_is_player = true;
        side.victim_sitting = true;
        side.victim_is_player_unit = true;
        side.crit_chance = 0.0;
        let mut rng = rand::rngs::StdRng::seed_from_u64(5);

        // Act — 2000 swings on the ordinary die: miss 5 / dodge 5 / parry 5 / hit 85, crit 0.
        let mut crits = 0;
        let mut avoided = 0;
        for _ in 0..2_000 {
            match roll_melee(&side, &mut rng) {
                MeleeOutcome::Crit => crits += 1,
                MeleeOutcome::Dodge | MeleeOutcome::Parry => avoided += 1,
                _ => {}
            }
        }

        // Assert — no crit at all, and the dodge/parry bands the sitting die would have erased
        // are back, proving the fall-through went to the ordinary die rather than the two-sided one.
        assert_eq!(crits, 0, "an attacker that cannot crit never auto-crits");
        assert!(
            avoided > 0,
            "the ordinary die restores dodge/parry, got {avoided}"
        );

        // A crit-capable attacker still auto-crits every connecting swing.
        side.crit_chance = 5.0;
        for _ in 0..200 {
            let outcome = roll_melee(&side, &mut rng);
            assert!(
                matches!(outcome, MeleeOutcome::Miss | MeleeOutcome::Crit),
                "a capable attacker still auto-crits a sitting player, got {outcome:?}"
            );
        }
    }

    #[test]
    fn elite_kills_pay_double_in_the_open_world() {
        assert_eq!(xp_gain(5, 5, true, false, 1.0, 0.0, 1.0), 140);
    }

    #[test]
    fn five_man_dungeon_elites_pay_two_and_a_half() {
        // upstream: Gain — `IsNoRaid()` elites take ×2.5 instead of ×2.0.
        assert_eq!(xp_gain(5, 5, true, true, 1.0, 0.0, 1.0), 175);
    }

    #[test]
    fn experience_multiplier_scales_the_award() {
        // A 0.5× creature pays half; the base level-5 kill is 70.
        assert_eq!(xp_gain(5, 5, false, false, 0.5, 0.0, 1.0), 35);
    }

    #[test]
    fn damage_by_others_scales_the_award_down() {
        // A quarter of the kill done by non-group hands pays 75%; a full share pays nothing.
        // upstream: GetModifierXpBasedOnDamageReceived.
        // 70 × 0.75 = 52.5 → nearbyint ties to even → 52.
        assert_eq!(
            xp_gain(5, 5, false, false, 1.0, 0.25, 1.0),
            52,
            "ties round to even"
        );
        assert_eq!(
            xp_gain(5, 5, false, false, 1.0, 1.0, 1.0),
            0,
            "a full share zeroes it"
        );
    }
}
