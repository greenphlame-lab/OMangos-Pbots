//! Druid class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Druid.cpp

use shared::ObjectGuid;
use world_core::scripts::{AuraScript, CastDenied, ScriptRegistry, SpellScript};
use world_core::world::ScriptCtx;

// ───────────────────────────── Swiftmend ─────────────────────────────

/// `SPELLFAMILY_DRUID`. upstream: `SpellFamilyNames` `SPELLFAMILY_DRUID`.
const SPELLFAMILY_DRUID: u32 = 7;
/// `SPELL_AURA_PERIODIC_HEAL`. upstream: SpellAuraDefines.h.
const AURA_PERIODIC_HEAL: u32 = 8;
/// The Rejuvenation + Regrowth family-flag mask Swiftmend consumes. upstream: the
/// `GetAura(SPELL_AURA_PERIODIC_HEAL, SPELLFAMILY_DRUID, uint64(0x50))` mask.
const SWIFTMEND_FAMILY_MASK: u64 = 0x50;

/// 18562 - Swiftmend. Refuses the cast unless the target carries a `SPELLFAMILY_DRUID`
/// periodic-heal aura (Rejuvenation or Regrowth, family mask `0x50`); on hit it consumes the
/// shortest-remaining such aura and adds that aura's per-tick heal times its **full** tick count
/// (`GetSpellDuration / EffectAmplitude` — the listed duration, never the ticks still to come, which
/// is what the C++ computes). The refusal is upstream's own `SPELL_FAILED_TARGET_AURASTATE` (0x67),
/// not the caster-side aura-state byte. upstream: `Swiftmend::OnCheckCast`
/// (→ `SPELL_FAILED_TARGET_AURASTATE`) plus the `Id == 18562` consume-and-bonus arm of
/// `Spell::EffectHeal`.
pub struct Swiftmend;

impl SpellScript for Swiftmend {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        let target = ctx.me();
        if !target.is_empty()
            && ctx.target_has_aura_in_family(
                target,
                SPELLFAMILY_DRUID,
                SWIFTMEND_FAMILY_MASK,
                AURA_PERIODIC_HEAL,
            )
        {
            Ok(())
        } else {
            Err(CastDenied::TargetAurastate)
        }
    }

    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _school_damage: &mut u32,
        heal: &mut u32,
    ) {
        // The consumed Rejuv/Regrowth's full remaining heal folds into the base heal before the
        // spell-power/percent chain — matching the C++ `addhealth += tickheal * tickcount` ordering.
        // The aura itself is removed in `on_hit` (the read here must not mutate). upstream:
        // `Spell::EffectHeal`'s `Id == 18562` arm.
        if let Some((_, _, bonus)) = ctx.swiftmend_consumed_aura(ctx.me()) {
            *heal = heal.saturating_add(bonus);
        }
    }

    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // Consume the same shortest-remaining Rejuv/Regrowth the heal bonus was read from — nothing
        // mutates the holder between `calc_amount` and here, so the choice is stable. upstream:
        // `unitTarget->RemoveAurasByCasterSpell(targetAura->GetId(), targetAura->GetCasterGuid())`.
        let target = ctx.me();
        if let Some((spell, holder_caster, _)) = ctx.swiftmend_consumed_aura(target) {
            ctx.remove_unit_aura_by_caster(target, spell, holder_caster);
        }
    }
}

// ───────────────────────────── Regrowth ─────────────────────────────

/// Improved Regrowth's Idol of the Claw override-class-script id. upstream: `HasOverrideScript(4537)`.
const IDOL_OF_THE_CLAW_SCRIPT: u32 = 4537;
/// Blessing of the Claw — the bonus heal the Idol grants per Regrowth tick. upstream:
/// `SPELL_BLESSING_OF_THE_CLAW = 28750`.
const SPELL_BLESSING_OF_THE_CLAW: u32 = 28_750;

/// 8936 - Regrowth (+ ranks). With the Idol of the Claw equipped (override-class-script 4537), each
/// Regrowth tick casts Blessing of the Claw on the heal target, from the casting druid. upstream:
/// `Regrowth::OnPeriodicTickEnd`.
pub struct Regrowth;

impl AuraScript for Regrowth {
    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `caster` is the casting druid (`aura->GetCaster()`); `ctx.me()` is the heal target
        // (`aura->GetTarget()`). The bonus heal is owned by the druid.
        if caster.is_empty() {
            return;
        }
        if ctx.has_override_script(caster, IDOL_OF_THE_CLAW_SCRIPT) {
            // upstream: `caster->CastSpell(aura->GetTarget(), …)` — a self-Regrowth names the druid.
            let target = ctx.me();
            if target == caster {
                ctx.creature_cast_triggered_at_self(caster, SPELL_BLESSING_OF_THE_CLAW);
            } else {
                ctx.creature_cast_triggered(caster, target, SPELL_BLESSING_OF_THE_CLAW);
            }
        }
    }
}

/// `SPELL_AURA_MOD_ATTACK_POWER` — the effect kind Predatory Strikes scales. upstream:
/// SpellAuraDefines.h.
const MOD_ATTACK_POWER: u32 = 99;

/// The Predatory Strikes talent ranks, highest first, with the percent of the druid's level each
/// adds to attack power while shifted. upstream: the `GetAura(16975/16974/16972, EFFECT_INDEX_0)`
/// chain (rank 3 / 2 / 1).
const PREDATORY_STRIKES_RANKS: [u32; 3] = [16_975, 16_974, 16_972];

/// `FormScalingAttackPowerAuras` — bound to the shapeshift auras whose attack-power effect should
/// fold in the druid's Predatory Strikes talent (Cat 768/Bear 5487/Dire Bear 9634… via the
/// `spell_script_names` rows 1178/3025/9635/24905). When such an aura's `MOD_ATTACK_POWER` effect
/// rolls its value, Predatory Strikes adds `level * amount / 100`. upstream:
/// `FormScalingAttackPowerAuras::OnAuraValueCalculate`.
pub struct FormScalingAttackPower;

impl FormScalingAttackPower {
    /// The Predatory Strikes bonus to add to a `level`-level druid's form attack power, reading the
    /// best learned rank's amount via `lookup`. `0` when the druid has no rank of the talent.
    /// upstream: `value += target->GetLevel() * predatoryStrikes->GetAmount() / 100`.
    fn bonus(level: i32, lookup: impl Fn(u32) -> Option<i32>) -> i32 {
        let Some(amount) = PREDATORY_STRIKES_RANKS
            .iter()
            .find_map(|&rank| lookup(rank))
        else {
            return 0;
        };
        level * amount / 100
    }
}

impl AuraScript for FormScalingAttackPower {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        aura_spell: u32,
        eff_index: usize,
        _cast_item: Option<ObjectGuid>,
        amount: &mut i32,
    ) {
        // Only the form aura's attack-power effect folds Predatory Strikes in (the form auras carry
        // several effects). upstream: the `EffectApplyAuraName[effIdx] == SPELL_AURA_MOD_ATTACK_POWER`
        // gate.
        if ctx.spell_effect_aura_kind(aura_spell, eff_index) != MOD_ATTACK_POWER {
            return;
        }
        // `data.target` is the shifting druid — for a self-cast form that is the applier (`caster`).
        let level = i32::from(ctx.unit_level(caster));
        *amount += Self::bonus(level, |rank| ctx.unit_aura_amount(caster, rank));
    }
}

/// Registers this class's spell/aura scripts by spell id.
///
/// Predatory Strikes is bound to the four form auras the upstream `spell_script_names` rows name —
/// 1178 (Bear), 3025 (Cat), 9635 (Dire Bear), 24905 (Moonkin) — so each form's attack-power effect
/// folds the talent in at apply. upstream: `LoadDruidScripts` (`FormScalingAttackPowerAuras`).
///
/// Swiftmend (`OnCheckCast` requiring a Rejuvenation/Regrowth aura on the target) and Regrowth's
/// `OnPeriodicTickEnd` Idol-of-the-Claw branch (gated on `HasOverrideScript(4537)`) bind here too.
/// upstream: `LoadDruidScripts`.
///
/// Enrage (5229) deliberately binds **nothing**, and must not gain a Bloodrage-style forced-combat
/// script. Its only Enrage-specific upstream arm is `Aura::HandleInterruptRegen`
/// (SpellAuras.cpp:5109-5118, id-gated to 5229/29131) → `Unit::SetInDummyCombatState(true)`
/// (Unit.cpp:8173-8182), which writes a field nothing in classic ever reads and calls
/// `SetInCombatState(false)`. For a player that arms no combat timer (`PvP` false and not a
/// creature, so `TriggerCombatTimer` is skipped) and no forced combat — `SetForcedCombat` has
/// exactly one caller, warrior `Bloodrage::OnApply` — while `OnCombatStart` preloads `m_combatTick`
/// to a full `COMBAT_MANAGER_TICK`. `CombatManager::Update`, reached later in the *same*
/// `Unit::Update` (Unit.cpp:535), therefore finds an empty hostile-ref list and runs
/// `HandleExitCombat` → `CombatStop` → `ClearInCombat` before `Map::SendObjectUpdates` builds the
/// tick's update block, so `UNIT_FLAG_IN_COMBAT` is set and cleared without ever reaching the wire.
/// The rage-decay hold the aura actually exists for is the separate `SPELL_AURA_INTERRUPT_REGEN`
/// (94) test in `Player::RegenerateAll`, which is ported in the engine. Holding the druid in combat
/// for the buff's 10s would be a divergence, not a fix.
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleInterruptRegen`
pub fn register(registry: &mut ScriptRegistry) {
    for &form in &[1178, 3025, 9635, 24_905] {
        registry.bind_aura(form, Box::new(FormScalingAttackPower));
    }
    // Swiftmend — the only vanilla rank (18562): the target-aura cast guard. upstream:
    // `spell_swiftmend`.
    registry.bind_spell(18_562, Box::new(Swiftmend));
    // Regrowth — every rank carries the Idol-of-the-Claw per-tick bonus. upstream: `spell_regrowth`.
    for &rank in &[8936, 8938, 8939, 8940, 8941, 9750, 9856, 9857, 9858] {
        registry.bind_aura(rank, Box::new(Regrowth));
    }

    // The `RegisterSpellScript` half: the names a `spell_scripts` row pairs to a spell id.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name("spell_swiftmend", Box::new(Swiftmend));
    registry.bind_aura_name("spell_regrowth", Box::new(Regrowth));
    registry.bind_aura_name(
        "spell_druid_form_scaling_ap_auras",
        Box::new(FormScalingAttackPower),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two druids' Rejuvenations on one target: Swiftmend consumes the shortest-remaining one —
    /// here the second druid's, since the first druid refreshed his — and removes THAT druid's
    /// holder, not whichever holder of the spell happens to come first.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectHeal` (`Id == 18562` —
    /// `RemoveAurasByCasterSpell(targetAura->GetId(), targetAura->GetCasterGuid())`)
    #[tokio::test]
    async fn swiftmend_consumes_the_holder_it_read_its_bonus_from() {
        use world_core::scripts::SpellScript as _;
        use world_core::world::testkit::ScriptHarness;
        /// `SPELL_EFFECT_APPLY_AURA`.
        const APPLY_AURA: i32 = 6;
        const REJUVENATION: u32 = 774;

        let mut rejuvenation = world_core::spells::SpellTemplate::test_zeroed();
        rejuvenation.id = REJUVENATION;
        rejuvenation.family_name = SPELLFAMILY_DRUID;
        rejuvenation.family_flags = 0x10;
        // Each druid keeps his own holder on the target (`SPELL_ATTR_EX3_DOT_STACKING_RULE`).
        rejuvenation.attributes_ex3 = world_core::spells::SPELL_ATTR_EX3_DOT_STACKING_RULE;
        rejuvenation.effect = [APPLY_AURA, 0, 0];
        rejuvenation.implicit_target_a = [21, 0, 0];
        rejuvenation.apply_aura = [AURA_PERIODIC_HEAL, 0, 0];
        rejuvenation.amplitude = [3_000, 0, 0];
        rejuvenation.base_points = [9, 0, 0];
        rejuvenation.base_dice = [1, 0, 0];
        let mut map = ScriptHarness::new().with_spells([rejuvenation]);
        let first = map.spawn_player();
        let second = map.spawn_player();
        let tank = map.spawn_creature(1, |_| {});
        map.apply_aura(first, tank, REJUVENATION);
        map.apply_aura(second, tank, REJUVENATION);
        // The first druid refreshes his: his holder keeps its place but now runs longest.
        map.apply_aura(first, tank, REJUVENATION);
        assert_eq!(map.aura_casters(tank, REJUVENATION), vec![first, second]);

        Swiftmend.on_hit(&mut map.ctx(tank), first);

        assert_eq!(map.aura_casters(tank, REJUVENATION), vec![first]);
    }

    #[test]
    fn predatory_strikes_adds_level_scaled_percent_of_the_best_rank() {
        // A level-60 druid with rank 3 (assume +20 amount) gains 60 * 20 / 100 = 12 AP.
        let bonus = FormScalingAttackPower::bonus(60, |rank| (rank == 16_975).then_some(20));
        assert_eq!(bonus, 12);
    }

    #[test]
    fn predatory_strikes_prefers_the_highest_learned_rank() {
        // Rank 3 absent, rank 2 present (+15): 40 * 15 / 100 = 6.
        let bonus = FormScalingAttackPower::bonus(40, |rank| (rank == 16_974).then_some(15));
        assert_eq!(bonus, 6);
    }

    #[test]
    fn no_predatory_strikes_talent_adds_nothing() {
        assert_eq!(FormScalingAttackPower::bonus(60, |_| None), 0);
    }

    #[test]
    fn enrage_carries_no_forced_combat_script() {
        // Regression guard for the refuted parity finding
        // `auras__SpellAuras_handlers#F3`: upstream binds no script row to 5229
        // (`sql/scriptdev2/spell.sql` names only 18562/8936-9858/1178/3025/9635/24905 for the
        // druid), and `Aura::HandleInterruptRegen`'s 5229 arm is reverted inside the same
        // `Unit::Update` by `CombatManager::Update` — see `register`'s note. A Bloodrage-style
        // `set_forced_combat(true)` on 5229 here would pin the druid in combat for the buff's full
        // duration, which upstream never does.
        let registry = crate::registry();
        assert!(
            registry.aura_script(5229).is_none(),
            "Enrage must not carry a forced-combat aura script"
        );
    }
}
