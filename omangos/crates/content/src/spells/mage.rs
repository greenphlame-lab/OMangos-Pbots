//! Mage class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Mage.cpp

use shared::ObjectGuid;
use world_core::scripts::{AuraScript, ScriptLocation, ScriptRegistry, SpellScript};
use world_core::spells::SPELLFAMILY_MAGE;
use world_core::world::ScriptCtx;

// ───────────────────────────── Cold Snap ─────────────────────────────

/// The frost school mask (`SPELL_SCHOOL_MASK_FROST`, `1 << SPELL_SCHOOL_FROST` = `1 << 4`). upstream:
/// SharedDefines.h.
const SPELL_SCHOOL_MASK_FROST: u32 = 0x10;

/// 12472 - Cold Snap. Immediately readies the mage's frost-school cooldowns. upstream:
/// `Spell::EffectDummy` `case 12472` — `RemoveSomeCooldown` with the
/// `SpellFamilyName == SPELLFAMILY_MAGE && GetSpellSchoolMask & SPELL_SCHOOL_MASK_FROST && recovery > 0`
/// predicate (the family gate keeps it from readying a non-mage frost cooldown the mage might hold).
pub struct ColdSnap;

impl SpellScript for ColdSnap {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.reset_cooldowns_by_school(caster, SPELLFAMILY_MAGE, SPELL_SCHOOL_MASK_FROST);
    }
}

// Arcane Concentration carries NO script. Upstream removed `ArcaneConcentration::OnCheckProc` in
// 20cbeb408 ("Mage: Remove now redundant arcane concentration impl"): the generic proc engine's
// `SPELL_ATTR_EX3_NOT_A_PROC` gate plus the talent's 1 s `spell_proc_event` cooldown already give
// the talent its behaviour, and the veto had become a second, weaker copy of them.
// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Mage.cpp (the arm deleted in
// 20cbeb408) + the `spell_proc_event` row for 11213 (`cooldown` 1000)

// ───────────────────────────── Shatter ─────────────────────────────

/// upstream: `ShatterMage` (aura 11170 + ranks) — adds crit chance to the mage's spells against a
/// frozen target, the bonus keyed by the talent rank carried in the aura's effect-0 misc value.
/// Registered at the [`CritChance`](ScriptLocation::CritChance) location so the crit roll consults
/// it for the caster.
pub struct Shatter;

/// The crit bonus (in percent) a Shatter rank `misc` grants — the C++ switch over the override-class
/// -scripts misc tag. Unknown tags contribute nothing. upstream: `ShatterMage::OnCritChanceCalculate`.
fn shatter_crit_bonus(misc: i32) -> f32 {
    match misc {
        849 => 10.0,
        910 => 20.0,
        911 => 30.0,
        912 => 40.0,
        913 => 50.0,
        _ => 0.0,
    }
}

impl AuraScript for Shatter {
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[ScriptLocation::CritChance]
    }

    fn calc_crit_chance(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        target: ObjectGuid,
        _spell_id: u32,
        chance: &mut f32,
    ) {
        if !ctx.unit_is_frozen(target) {
            return;
        }
        // The rank is the override-class-scripts misc value of the Shatter aura the caster holds;
        // every Shatter rank stores it in effect slot 0 (aura 112). upstream:
        // `aura->GetModifier()->m_miscvalue`.
        for &rank in SHATTER_RANKS {
            if ctx.unit_has_aura(caster, rank)
                && let Some(misc) = ctx.spell_effect_misc_value(rank, 0)
            {
                *chance += shatter_crit_bonus(misc);
                return;
            }
        }
    }
}

/// Every Shatter rank, highest first (only one is ever talented). upstream: the `spell_shatter_mage`
/// bindings.
const SHATTER_RANKS: &[u32] = &[12_985, 12_984, 12_983, 12_982, 11_170];

// ───────────────────────────── Fire Ward / Frost Ward ─────────────────────────────

/// upstream: `FireWardMage` (aura 543 + ranks) — Molten Shields (13043 / 11094) adds its effect-0
/// value to the ward's absorb amount. The talent is a learned passive, so the C++ `HasSpell` gate
/// maps to [`unit_knows_spell`](ScriptCtx::unit_knows_spell).
pub struct FireWard;

impl AuraScript for FireWard {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _aura_spell: u32,
        _eff_index: usize,
        _cast_item: Option<ObjectGuid>,
        amount: &mut i32,
    ) {
        // Molten Shields rank 2 (13043) is preferred over rank 1 (11094); each adds its own effect-0
        // value. upstream: `FireWardMage::OnAuraValueCalculate`.
        if ctx.unit_knows_spell(caster, 13_043) {
            *amount += ctx.spell_base_value(13_043, 0, caster);
        } else if ctx.unit_knows_spell(caster, 11_094) {
            *amount += ctx.spell_base_value(11_094, 0, caster);
        }
    }
}

/// upstream: `FrostWardMage` (aura 6143 + ranks) — Frost Warding (11189 / 28332) adds its effect-1
/// value to the ward's absorb amount. The talent is an active aura, so the C++ `HasAura` gate maps
/// to [`unit_has_aura`](ScriptCtx::unit_has_aura).
pub struct FrostWard;

impl AuraScript for FrostWard {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _aura_spell: u32,
        _eff_index: usize,
        _cast_item: Option<ObjectGuid>,
        amount: &mut i32,
    ) {
        // Frost Warding rank 2 (28332) is preferred over rank 1 (11189); each adds its own effect-1
        // value. upstream: `FrostWardMage::OnAuraValueCalculate`.
        if ctx.unit_has_aura(caster, 11_189) {
            *amount += ctx.spell_base_value(11_189, 1, caster);
        } else if ctx.unit_has_aura(caster, 28_332) {
            *amount += ctx.spell_base_value(28_332, 1, caster);
        }
    }
}

// ───────────────────────────── Blizzard / Improved Blizzard ─────────────────────────────

/// 10 - Blizzard (+ ranks). When the mage has the Improved Blizzard talent (override-class-script
/// 836/988/989 for ranks 1/2/3), each Blizzard tick casts the matching chill on every unit the
/// field struck. The highest learned rank wins (the C++ falls through, so the last matching
/// `HasOverrideScript` sets the spell). upstream: `Blizzard::OnPeriodicTickEnd`.
pub struct Blizzard;

/// The Improved Blizzard chill a mage casts per Blizzard tick, by the highest override-class-script
/// rank they carry, or `0` for no talent. The C++ tests 836→988→989 in order and lets the highest
/// match win. upstream: `Blizzard::OnPeriodicTickEnd`'s `HasOverrideScript` ladder.
fn improved_blizzard_chill(has_rank: impl Fn(u32) -> bool) -> u32 {
    let mut spell = 0;
    if has_rank(836) {
        spell = 12_484;
    }
    if has_rank(988) {
        spell = 12_485;
    }
    if has_rank(989) {
        spell = 12_486;
    }
    spell
}

impl AuraScript for Blizzard {
    /// Each tick of the `PersistentAreaAura` Blizzard holds on a unit standing in it (`ctx.me()`,
    /// `aura->GetTarget()`) casts the caster's chill on that unit.
    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        if caster.is_empty() {
            return;
        }
        let affected = ctx.me();
        let spell = improved_blizzard_chill(|rank| ctx.has_override_script(caster, rank));
        if spell != 0 {
            ctx.creature_cast_triggered(caster, affected, spell);
        }
    }
}

/// Registers this class's spell/aura scripts by spell id. upstream: the subset of `LoadMageScripts`
/// whose hooks exist: Shatter and the wards (`OnCritChanceCalculate` / `OnAuraValueCalculate` + the
/// scripted-location registry), and Blizzard (`OnPeriodicTickEnd` on the `PersistentAreaAura` each
/// unit in the field holds).
pub fn register(registry: &mut ScriptRegistry) {
    // Cold Snap — the only rank (12472): resets the mage's frost cooldowns. upstream: the
    // `case 12472` dummy.
    registry.bind_spell(12_472, Box::new(ColdSnap));
    for &rank in SHATTER_RANKS {
        registry.bind_aura(rank, Box::new(Shatter));
    }
    for &rank in &[543, 8457, 8458, 10_223, 10_225] {
        registry.bind_aura(rank, Box::new(FireWard));
    }
    for &rank in &[6143, 8461, 8462, 10_177] {
        registry.bind_aura(rank, Box::new(FrostWard));
    }
    // Blizzard — every rank carries the Improved Blizzard per-affected-unit slow. upstream:
    // `spell_blizzard`.
    for &rank in &[10, 6141, 8427, 10_185, 10_186, 10_187] {
        registry.bind_aura(rank, Box::new(Blizzard));
    }

    // The `RegisterSpellScript` half — the names upstream's `LoadMageScripts` still registers.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_aura_name("spell_shatter_mage", Box::new(Shatter));
    registry.bind_aura_name("spell_fire_ward_mage", Box::new(FireWard));
    registry.bind_aura_name("spell_frost_ward_mage", Box::new(FrostWard));
    registry.bind_aura_name("spell_blizzard", Box::new(Blizzard));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_snap_targets_the_frost_school_mask() {
        // SPELL_SCHOOL_MASK_FROST = 1 << SPELL_SCHOOL_FROST (school 4).
        assert_eq!(SPELL_SCHOOL_MASK_FROST, 1 << 4);
    }

    #[test]
    fn shatter_bonus_scales_by_rank_tag() {
        assert!((shatter_crit_bonus(849) - 10.0).abs() < f32::EPSILON);
        assert!((shatter_crit_bonus(913) - 50.0).abs() < f32::EPSILON);
    }

    #[test]
    fn shatter_ignores_an_unknown_rank_tag() {
        assert!(shatter_crit_bonus(0).abs() < f32::EPSILON);
        assert!(shatter_crit_bonus(42).abs() < f32::EPSILON);
    }

    #[test]
    fn shatter_registers_at_the_crit_chance_location() {
        assert_eq!(Shatter.scripted_locations(), &[ScriptLocation::CritChance]);
    }

    #[test]
    fn improved_blizzard_picks_the_chill_for_the_talented_rank() {
        assert_eq!(improved_blizzard_chill(|r| r == 836), 12_484);
        assert_eq!(improved_blizzard_chill(|r| r == 988), 12_485);
        assert_eq!(improved_blizzard_chill(|r| r == 989), 12_486);
    }

    #[test]
    fn improved_blizzard_lets_the_highest_rank_win() {
        // The C++ ladder falls through: holding all three override scripts yields rank 3's chill.
        assert_eq!(improved_blizzard_chill(|_| true), 12_486);
    }

    #[test]
    fn no_improved_blizzard_talent_casts_no_chill() {
        assert_eq!(improved_blizzard_chill(|_| false), 0);
    }
}
