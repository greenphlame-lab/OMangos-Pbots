//! Shaman class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Shaman.cpp

use shared::ObjectGuid;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, ScriptLocation, ScriptRegistry, SpellScript,
};
use world_core::world::ScriptCtx;

/// 29203 - Healing Way. Each stack scales an incoming Healing Wave by `(amount + 100)%`, where
/// `amount` is the aura's (stack-scaled) effect amount. Registered at the
/// [`SpellHealingTaken`](ScriptLocation::SpellHealingTaken) location. upstream: `HealingWay`
/// (`OnApply` registration + `OnDamageCalculate` scaling `totalMod`).
pub struct HealingWay;

/// The aura's effect kind whose amount carries the heal-scaling percent (`SPELL_AURA_DUMMY`).
/// upstream: Healing Way's single aura effect.
const HEALING_WAY_EFFECT_KIND: u32 = 4;

impl AuraScript for HealingWay {
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[ScriptLocation::SpellHealingTaken]
    }

    fn calc_damage(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        target: ObjectGuid,
        aura_spell: u32,
        _heal_spell: u32,
        _eff_index: usize,
        _advertised_benefit: &mut i32,
        total_mod: &mut f64,
    ) {
        // The stored (stack-scaled) amount of the Healing Way aura on the heal target — up to
        // three stacks (29203's `stackamount`). upstream: `aura->GetModifier()->m_amount`.
        let amount = ctx
            .unit_aura_modifier_amount(target, aura_spell, HEALING_WAY_EFFECT_KIND)
            .unwrap_or(0);
        *total_mod *= (f64::from(amount) + 100.0) / 100.0;
    }
}

// ───────────────────────────── Windfury Totem ─────────────────────────────

/// 8516 - Windfury Totem (+ ranks). The aura value folds in the cast weapon's enchantment modifier:
/// `value += value * castItem->GetEnchantmentModifier() / 100`. The modifier is the
/// Improved-Weapon-Totems (29192/29193) talent amount `EffectEnchantHeldItem` stamps on the weapon
/// when the totem enchants it, and the cast item is the enchanted weapon the equip-spell aura was
/// cast from. upstream: `WindfuryTotemAura::OnAuraValueCalculate`.
pub struct WindfuryTotem;

impl AuraScript for WindfuryTotem {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _aura_spell: u32,
        _eff_index: usize,
        cast_item: Option<ObjectGuid>,
        amount: &mut i32,
    ) {
        if let Some(item) = cast_item {
            let modifier = i32::try_from(ctx.item_enchantment_modifier(item)).unwrap_or(0);
            *amount += *amount * modifier / 100;
        }
    }
}

// ───────────────────────────── Rockbiter Weapon ─────────────────────────────

/// One Rockbiter rank's four weapon-buff outcomes, by Elemental Weapons talent rank: `[no talent,
/// Elemental Weapons rank 1 (16266), rank 2 (29079), rank 3 (29080)]`. upstream: a `case` block of
/// `RockbiterWeaponSelector::OnEffectExecute`.
struct RockbiterRow {
    /// The spell id this Rockbiter rank casts; index 0 = no Elemental Weapons, 1/2/3 = its ranks.
    /// upstream: the four `spell_id =` branches of the rank's `case`.
    by_talent: [u32; 4],
}

/// `RockbiterWeaponSelector`. One instance is bound per Rockbiter rank spell, carrying that rank's
/// weapon-buff row; on cast it picks the buff by the shaman's Elemental Weapons talent and casts it
/// on each fitting equipped weapon. upstream: `RockbiterWeaponSelector::OnEffectExecute`.
///
/// DORMANT ON THIS DATA — deliberately kept bound. The dummy at `EFFECT_INDEX_1` this fires from
/// and the 36494..36777 spells it casts exist in no shipped data: not in the reference's
/// `sql/base/dbc/original_data/Spell.sql` (the imbue ranks 8017..16316 carry only `Effect1 = 54`),
/// nor `cmangos_fixes/Spell.sql`, nor any `sql/updates/mangos/z*.sql` (including
/// `z2836_01_mangos_cls_rework.sql`), nor classic-db. Upstream HEAD ships the same dead script —
/// recorded as U30 in `docs/porting/UPSTREAM_BUGS.md`.
///
/// Live Rockbiter instead rides the 1.12 client data: the rank enchants (29/6/1/503/1663/683/1664)
/// carry a single `EQUIP_SPELL` slot naming the 10400-family passives, applied by the generic
/// equip-aura path. The vmangos-derived `ITEM_ENCHANTMENT_TYPE_TOTEM` rider is likewise dormant —
/// 1.12.1's `SpellItemEnchantment.dbc` has zero type-6 slots.
///
/// Consequence: the Elemental Weapons talent's Rockbiter arm (the ladder below) does nothing here,
/// on cmangos, or on vmangos. The talent still reaches live Rockbiter through its own data: its
/// `SPELLMOD_ATTACK_POWER` percent modifier scales the 10400-family passives' attack-power amount
/// when they are applied (the engine's aura-value spellmod fold). UNBLOCK: when upstream ships the 36xxx rows, import them as a
/// `crates/db/migrations/vanilla/` migration and this script goes live unchanged, talent fold
/// included. Tracked as `CLASS_shaman#F8` in `reports/parity/BURNDOWN.tsv`.
pub struct RockbiterWeaponSelector {
    /// The four weapon-buff outcomes for this Rockbiter rank.
    row: RockbiterRow,
}

/// The Elemental Weapons talent ranks, highest first, with the [`RockbiterRow::by_talent`] index
/// each selects. upstream: the `HasAura(29080)/HasAura(29079)/HasAura(16266)` ladder.
const ELEMENTAL_WEAPONS_RANKS: [(u32, usize); 3] = [(29_080, 3), (29_079, 2), (16_266, 1)];

impl RockbiterWeaponSelector {
    /// The weapon-buff spell this rank casts given the shaman's Elemental Weapons talent rank — the
    /// highest learned rank wins, falling back to the no-talent column. upstream: the rank's `case`
    /// `HasAura` ladder.
    fn buff_spell(&self, has_aura: impl Fn(u32) -> bool) -> u32 {
        let index = ELEMENTAL_WEAPONS_RANKS
            .iter()
            .find_map(|&(rank, idx)| has_aura(rank).then_some(idx))
            .unwrap_or(0);
        self.row.by_talent.get(index).copied().unwrap_or(0)
    }
}

impl SpellScript for RockbiterWeaponSelector {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let spell = self.buff_spell(|rank| ctx.unit_has_aura(caster, rank));
        if spell == 0 {
            return;
        }
        // Cast the chosen weapon buff on each fitting equipped weapon (main- and off-hand). A
        // non-player caster casts on nothing. upstream: the `GetWeaponForAttack` +
        // `IsFitToSpellRequirements` cast loop.
        ctx.cast_on_weapon(caster, spell);
    }
}

/// Registers this class's spell/aura scripts by spell id. upstream: the subset of `LoadShamanScripts`
/// whose hooks exist: Healing Way (Slice 3, `OnDamageCalculate` + the scripted-location registry),
/// Windfury Totem (Slice 3c, `OnAuraValueCalculate` with the cast item threaded through), and the
/// Rockbiter Weapon selector (Slice 3c, the per-weapon item-targeted cast), and Sentry Totem (the
/// camera/farsight subsystem — `SetView`/`ResetView` on the air-slot totem).
///
/// 6495 - Sentry Totem (Shaman): the air-slot totem the owner sees through. The owner's camera binds
/// to the totem on summon and resets on the aura's removal (expiry, or the totem dying/being
/// unsummoned — the engine strips the owner's aura for it). upstream: `SentryTotem` (`OnSummon` →
/// `SetView(summon)`, `OnApply(false)` → `ResetView`) + `SentryTotemAI::RemoveAura`.
pub struct SentryTotem;

impl SpellScript for SentryTotem {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, summon: ObjectGuid) {
        // The caster (the shaman) is the totem's owner; bind its camera to the freshly-placed totem.
        // upstream: `SentryTotem::OnSummon` — `player->GetCamera().SetView(summon)`.
        if caster.is_player() {
            ctx.set_view(caster, summon);
        }
    }

    fn on_radius_calculate(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
        _base_radius: f32,
    ) -> Option<f32> {
        // Effect 0's summon radius is forced to 2 yd — 6495's `effectradiusindex1` of 12 would
        // otherwise place the totem 100 yd out. (Upstream's `!targetB` guard has no counterpart:
        // this hook resolves the effect's one radius, which is the A-side one.)
        // upstream: `SentryTotem::OnRadiusCalculate` — `if (!targetB && effIdx == EFFECT_INDEX_0)
        // radius = 2.f`.
        (eff_index == 0).then_some(2.0)
    }
}

impl AuraScript for SentryTotem {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // The aura holder is the owning player; resetting the view returns it to its own body. Fires
        // on any removal (expiry, or the engine stripping the aura when the totem dies/leaves).
        // upstream: `SentryTotem::OnApply(apply = false)` — `player->GetCamera().ResetView()`.
        let owner = ctx.me();
        if owner.is_player() {
            ctx.reset_view(owner);
        }
    }
}

/// Registers this class's spell/aura scripts by spell id.
pub fn register(registry: &mut ScriptRegistry) {
    registry.bind_aura(29_203, Box::new(HealingWay));
    // Sentry Totem: the owner sees through the air-slot totem (bind on summon / reset on removal).
    // upstream: `spell_sentry_totem` (SpellScript + AuraScript on the same id).
    registry.bind_spell(6495, Box::new(SentryTotem));
    registry.bind_aura(6495, Box::new(SentryTotem));
    // Windfury Totem (every rank). upstream: `spell_windfury_totem_aura`.
    for &rank in &[8516, 10_608, 10_610] {
        registry.bind_aura(rank, Box::new(WindfuryTotem));
    }
    // Rockbiter Weapon: one binding per rank, each carrying its four Elemental-Weapons outcomes.
    // upstream: `spell_rockbiter_weapon_selector`.
    for &(rank_spell, by_talent) in ROCKBITER_RANKS {
        registry.bind_spell(
            rank_spell,
            Box::new(RockbiterWeaponSelector {
                row: RockbiterRow { by_talent },
            }),
        );
    }

    // The `RegisterSpellScript` half. `RockbiterWeaponSelector` is left out: each instance carries
    // its own rank row, so one shared name cannot serve every rank.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_aura_name("spell_healing_way", Box::new(HealingWay));
    // One name, both halves — upstream registers a single type deriving both hooks.
    registry.bind_spell_name("spell_sentry_totem", Box::new(SentryTotem));
    registry.bind_aura_name("spell_sentry_totem", Box::new(SentryTotem));
    registry.bind_aura_name("spell_windfury_totem_aura", Box::new(WindfuryTotem));
}

/// The Rockbiter rank spells paired with their four-outcome weapon-buff rows. upstream: the `case`
/// table of `RockbiterWeaponSelector::OnEffectExecute` (rank → `[none, 16266, 29079, 29080]`).
const ROCKBITER_RANKS: &[(u32, [u32; 4])] = &[
    (8017, [36_744, 36_494, 36_495, 36_496]),   // Rank 1
    (8018, [36_753, 36_750, 36_751, 36_752]),   // Rank 2
    (8019, [36_757, 36_754, 36_755, 36_756]),   // Rank 3
    (10_399, [36_761, 36_758, 36_759, 36_760]), // Rank 4
    (16_314, [36_765, 36_762, 36_763, 36_764]), // Rank 5
    (16_315, [36_769, 36_766, 36_767, 36_768]), // Rank 6
    (16_316, [36_771, 36_770, 36_771, 36_772]), // Rank 7 (no-talent and rank-2 both 36771, per C++)
    (25_479, [36_777, 36_774, 36_775, 36_776]), // Rank 8
    (25_485, [36_499, 36_497, 36_498, 36_499]), // Rank 9 (no-talent and rank-3 both 36499, per C++)
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healing_way_registers_at_the_healing_taken_location() {
        assert_eq!(
            HealingWay.scripted_locations(),
            &[ScriptLocation::SpellHealingTaken]
        );
    }

    #[test]
    fn healing_way_scales_the_incoming_heal_by_amount_plus_one_hundred_percent() {
        // The pure scaling math the hook applies: a +6% stack multiplies by 1.06.
        let scale = |amount: i32| (f64::from(amount) + 100.0) / 100.0;
        assert!((scale(6) - 1.06).abs() < 1e-9);
        assert!((scale(30) - 1.30).abs() < 1e-9);
        assert!((scale(0) - 1.0).abs() < 1e-9);
    }

    fn rockbiter(rank_spell: u32) -> RockbiterWeaponSelector {
        let &(_, by_talent) = ROCKBITER_RANKS
            .iter()
            .find(|&&(spell, _)| spell == rank_spell)
            .expect("rank present");
        RockbiterWeaponSelector {
            row: RockbiterRow { by_talent },
        }
    }

    #[test]
    fn rockbiter_without_elemental_weapons_uses_the_no_talent_column() {
        // Rank 1, no talent → 36744.
        assert_eq!(rockbiter(8017).buff_spell(|_| false), 36_744);
    }

    #[test]
    fn rockbiter_picks_the_highest_elemental_weapons_rank() {
        // Rank 1 with all three talent ranks held → rank-3 column (36496).
        assert_eq!(rockbiter(8017).buff_spell(|_| true), 36_496);
        // Only rank 2 (29079) held → rank-2 column (36495).
        assert_eq!(rockbiter(8017).buff_spell(|r| r == 29_079), 36_495);
    }

    #[test]
    fn rockbiter_rank_seven_shares_the_no_talent_and_rank_two_outcome() {
        // The C++ rank-7 case maps both no-talent and Elemental Weapons rank 2 to 36771.
        let r7 = rockbiter(16_316);
        assert_eq!(r7.buff_spell(|_| false), 36_771);
        assert_eq!(r7.buff_spell(|r| r == 29_079), 36_771);
        assert_eq!(r7.buff_spell(|r| r == 16_266), 36_770);
    }

    #[test]
    fn windfury_totem_value_folds_the_enchantment_modifier() {
        // The fold the hook applies: `value += value * modifier / 100`. With no cast item — or a
        // weapon carrying no Improved-Weapon-Totems stamp — the rolled value passes untouched;
        // rank 2 of the talent (+20% Windfury) scales a 122 roll to 146 (integer division).
        let scale = |amount: i32, modifier: i32| amount + amount * modifier / 100;
        assert_eq!(scale(120, 0), 120);
        assert_eq!(scale(122, 20), 146);
    }

    #[test]
    fn sentry_totem_is_bound_as_both_spell_and_aura_script() {
        // The radius override lives on the SpellScript half — if 6495 loses its spell binding the
        // 2 yd clamp (and the camera bind) silently vanish and the totem lands 100 yd out again.
        let mut registry = ScriptRegistry::new();
        register(&mut registry);
        assert!(
            registry.spell_script(6495).is_some(),
            "SentryTotem's SpellScript half (OnSummon + OnRadiusCalculate)"
        );
        assert!(
            registry.aura_script(6495).is_some(),
            "SentryTotem's AuraScript half (the camera reset on removal)"
        );
    }
}
