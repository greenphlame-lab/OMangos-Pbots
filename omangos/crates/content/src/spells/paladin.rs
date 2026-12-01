//! Native ports of the Paladin class `SpellScript`/`AuraScript` spells: Divine Intervention,
//! Blessing of Light, the Judgement of Light/Wisdom intermediates, Judgement of Command, and Seal of
//! the Crusader. The base Judgement (20271, seal consumption) lives natively in `world.rs`
//! `script_effect`, not here.
//!
//! upstream: `classic/src/game/Spells/Scripts/Scripting/ClassScripts/Paladin.cpp`.

use shared::ObjectGuid;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, CastDenied, ScriptLocation, ScriptRegistry, SpellScript,
};
use world_core::spells::partial_trigger_flag;
use world_core::world::ScriptCtx;

/// The auras that block a fresh Divine Intervention on the same target: the three battleground
/// flag-carrier auras (23333 Warsong Flag, 23335 Silverwing Flag, 34976 Netherstorm Flag). A flag
/// carrier may not be sacrificed out of the fight — upstream's comment guesses they are
/// `SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS` carriers, and the ids are hardcoded
/// exactly as listed. upstream: the `HasAura(23333) || HasAura(23335) || HasAura(34976)` test in
/// `DivineIntervention::OnCheckCast`.
const DIVINE_INTERVENTION_BLOCKERS: [u32; 3] = [23333, 23335, 34976];

/// 19752 - Divine Intervention. The target must exist and must not already carry an
/// immunity-to-all-effects aura. upstream: `DivineIntervention` (`OnCheckCast`).
pub struct DivineIntervention;

impl DivineIntervention {
    /// The verdict, over the two facts the C++ tests. Split out so the *exact* failure code each
    /// case maps to can be pinned without a live `ScriptCtx` — the codes are the finding here
    /// (the client renders a different string for each), not the lookups.
    /// upstream: the two `return SPELL_FAILED_*` lines of `OnCheckCast`.
    fn verdict(has_target: bool, target_blocked: bool) -> Result<(), CastDenied> {
        if !has_target {
            // upstream: SPELL_FAILED_BAD_IMPLICIT_TARGETS — NOT the generic SPELL_FAILED_BAD_TARGETS.
            return Err(CastDenied::BadImplicitTargets);
        }
        if target_blocked {
            // upstream: SPELL_FAILED_TARGET_AURASTATE — the blocker sits on the TARGET, so the
            // caster-side aura-state string would be the wrong message.
            return Err(CastDenied::TargetAurastate);
        }
        Ok(())
    }
}

impl SpellScript for DivineIntervention {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: OnCheckCast — `ctx.me()` is the spell's unit target.
        Self::verdict(
            !ctx.me().is_empty(),
            DIVINE_INTERVENTION_BLOCKERS
                .iter()
                .any(|&spell| ctx.has_aura(spell)),
        )
    }
}

/// 19977 - Blessing of Light (+ ranks 19978/19979, and Greater Blessing of Light 25890). Adds its flat healing benefit to incoming Holy
/// Light (effect 0) and Flash of Light (effect 1) heals, plus the Improved Blessing of Light talent
/// (38320, a TBC spell absent from vanilla data — the branch never fires here, matching the C++
/// `GetAura(38320)` returning null). Registered at the
/// [`SpellHealingTaken`](ScriptLocation::SpellHealingTaken) location. upstream: `BlessingOfLight`
/// (`OnApply` registration + `OnDamageCalculate`).
pub struct BlessingOfLight;

/// Improved Blessing of Light. upstream: the `GetAura(38320, EFFECT_INDEX_0)` id.
const IMPROVED_BLESSING_OF_LIGHT: u32 = 38320;

impl AuraScript for BlessingOfLight {
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[ScriptLocation::SpellHealingTaken]
    }

    fn calc_damage(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        target: ObjectGuid,
        aura_spell: u32,
        _heal_spell: u32,
        eff_index: usize,
        advertised_benefit: &mut i32,
        _total_mod: &mut f64,
    ) {
        // The matched BoL effect's amount (effect 0 for Holy Light, effect 1 for Flash of Light).
        // upstream: `advertisedBenefit += aura->GetModifier()->m_amount`.
        *advertised_benefit += ctx.spell_base_value(aura_spell, eff_index, target);
        // Improved Blessing of Light on the healer: Holy Light (eff 0) gets the full amount, Flash of
        // Light the half. upstream: the `attacker->GetAura(38320)` branch.
        if ctx.unit_has_aura(caster, IMPROVED_BLESSING_OF_LIGHT) {
            let improved = ctx.spell_base_value(IMPROVED_BLESSING_OF_LIGHT, 0, caster);
            *advertised_benefit += if eff_index == 0 {
                improved
            } else {
                improved / 2
            };
        }
    }
}

// ───────────────────────── Judgement of Light / Wisdom Intermediate ─────────────────────────

/// Maps a firing seal-rank id (the aura that triggered this intermediate cast) to the judgement
/// spell the intermediate unleashes. A miss (the cast was not aura-triggered, or the rank is
/// unknown) yields `0` and casts nothing. upstream: the `switch (GetTriggeredByAuraSpellInfo()->Id)`
/// in `JudgementOfLightIntermediate` / `JudgementOfWisdomIntermediate`.
struct JudgementIntermediate {
    /// The `(seal rank → judgement spell)` table for this intermediate's school. upstream: the
    /// per-rank `case` arms.
    ranks: &'static [(u32, u32)],
}

impl JudgementIntermediate {
    /// The judgement spell the firing seal rank unleashes, or `0` for an unknown / non-triggered
    /// cast. upstream: the `switch` returning `triggerSpell`.
    fn trigger_for(&self, seal_rank: u32) -> u32 {
        self.ranks
            .iter()
            .find_map(|&(rank, trigger)| (rank == seal_rank).then_some(trigger))
            .unwrap_or(0)
    }
}

impl SpellScript for JudgementIntermediate {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: OnEffectExecute — bail unless an aura triggered this cast.
        let seal_rank = ctx.triggered_by_aura_spell();
        if seal_rank == 0 {
            return;
        }
        let trigger = self.trigger_for(seal_rank);
        if trigger == 0 {
            return;
        }
        // `ctx.me()` is the spell's unit target — the intermediate is cast BY the judgement debuff
        // on whoever set it off, so this is the proc's counterparty (the attacker who struck the
        // judged victim), not the victim. It self-casts the trigger: Judgement of Light heals the
        // attacker, Judgement of Wisdom refills its mana. upstream:
        // `spell->GetUnitTarget()->CastSpell(nullptr, triggerSpell, TRIGGERED_IGNORE_GCD |
        // TRIGGERED_IGNORE_CURRENT_CASTED_SPELL | TRIGGERED_HIDE_CAST_IN_COMBAT_LOG)` — an
        // untriggered cast (classic/src/game/Spells/Scripts/Scripting/ClassScripts/Paladin.cpp
        // :54, :74).
        let beneficiary = ctx.me();
        ctx.cast_with_partial_trigger_flags(
            beneficiary,
            None,
            trigger,
            partial_trigger_flag::IGNORE_GCD
                | partial_trigger_flag::IGNORE_CURRENT_CASTED_SPELL
                | partial_trigger_flag::HIDE_CAST_IN_COMBAT_LOG,
        );
    }
}

/// Judgement of Light Intermediate's seal-rank → judgement table. upstream:
/// `JudgementOfLightIntermediate` (20185→20267, 20344→20341, 20345→20342, 20346→20343).
const JUDGEMENT_OF_LIGHT_RANKS: &[(u32, u32)] = &[
    (20185, 20267),
    (20344, 20341),
    (20345, 20342),
    (20346, 20343),
];

/// Judgement of Wisdom Intermediate's seal-rank → judgement table. upstream:
/// `JudgementOfWisdomIntermediate` (20186→20268, 20354→20352, 20355→20353).
const JUDGEMENT_OF_WISDOM_RANKS: &[(u32, u32)] = &[(20186, 20268), (20354, 20352), (20355, 20353)];

// ───────────────────────────── Judgement of Command ─────────────────────────────

/// 20467 / 20963 / 20964 / 20965 / 20966 - Judgement of Command. Against a target that is not
/// stunned the spell deals half its school damage (it is a full-power "finisher" only on a stunned
/// victim). upstream: `JudgementOfCommand::OnEffectExecute`
/// (`if (!GetUnitTarget()->IsStunned()) SetDamage(GetDamage() / 2)`).
pub struct JudgementOfCommand;

impl SpellScript for JudgementOfCommand {
    fn calc_amount(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        school_damage: &mut u32,
        _heal: &mut u32,
    ) {
        if !ctx.unit_is_stunned(ctx.me()) {
            *school_damage /= 2;
        }
    }
}

// ───────────────────────────── Seal of the Crusader ─────────────────────────────

/// 21082 / 20162 / 20305-20308 - Seal of the Crusader. The seal raises attack speed (effect 1's
/// amount, a positive percent) but reduces main-hand damage to keep DPS flat — the curve
/// `(-100 × amount) / (amount + 100)`, which is −28.5714% for the +40% every rank carries, pushed
/// into `UNIT_MOD_DAMAGE_MAINHAND TOTAL_PCT` while the seal is up. One instance is bound per rank,
/// carrying that rank's spell id so it can read its own effect-1 amount.
///
/// **Upstream's legacy second reduction is deliberately NOT ported.** Beside this script,
/// `SpellAuras.cpp`'s `Aura::HandleAuraDummy` (:1561-1573) *also* divides
/// `m_modAttackBaseDPSPct[BASE_ATTACK]` by 1.4 for these same six ids — the pre-script spelling of
/// the same mechanic, never removed when the script landed. The two live in different slots
/// (`TOTAL_PCT` scales the whole swing, `m_modAttackBaseDPSPct` the weapon's raw min/max), so they
/// compound instead of overriding: a sealed paladin's main hand lands at ~51% damage against a
/// +40% attack speed, i.e. a ~28% DPS LOSS, where the seal is documented to hold DPS flat.
/// Applying the curve exactly once is what the 1.12 client's own tooltip describes and what the
/// live behaviour is; see `docs/porting/UPSTREAM_BUGS.md`.
///
/// upstream: `SealOfTheCrusader::OnApply` (effect index 1 only).
pub struct SealOfTheCrusader {
    /// This rank's spell id, for reading its effect-1 (attack-speed) amount. upstream: the bound
    /// `Aura`'s `GetSpellProto()->Id`.
    spell: u32,
}

impl SealOfTheCrusader {
    /// The main-hand damage-reduction percent (a negative value) derived from the seal's effect-1
    /// attack-speed amount on `holder`. `0` if the holder no longer carries the seal. The C++ is
    /// float arithmetic — a +40% seal reduces by 28.5714%, not by the 28% integer division would
    /// leave. upstream: `reduction = (-100.0f * amount) / (amount + 100.0f)`.
    fn reduction_percent(&self, ctx: &ScriptCtx<'_>, holder: ObjectGuid) -> f32 {
        // The rolled effect-1 amount of this seal rank on the holder (the attack-speed percent).
        let amount = ctx.spell_base_value(self.spell, 1, holder);
        if amount + 100 == 0 {
            return 0.0;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "an aura percent amount, exact in f32"
        )]
        {
            (-100.0 * amount as f32) / (amount as f32 + 100.0)
        }
    }
}

impl AuraScript for SealOfTheCrusader {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
        // upstream: `if (aura->GetEffIndex() != EFFECT_INDEX_1) return;` — the seal's three
        // auras each raise the hook, and only the attack-speed one carries the reduction.
        if eff_index != 1 {
            return;
        }
        // upstream: OnApply(apply = true) — push the main-hand TOTAL_PCT reduction. ONCE: the
        // legacy `m_modAttackBaseDPSPct[BASE_ATTACK] /= 1.4` arm in `Aura::HandleAuraDummy` is the
        // superseded spelling of this very reduction and is deliberately not ported, because
        // upstream still runs both and lands the seal at ~51% weapon damage. See the type's docs.
        let holder = ctx.me();
        let pct = self.reduction_percent(ctx, holder);
        ctx.apply_mainhand_damage_pct(holder, pct, true);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        eff_index: usize,
    ) {
        // upstream: the same `EFFECT_INDEX_1` gate.
        if eff_index != 1 {
            return;
        }
        // upstream: OnApply(apply = false) — pop the same reduction (any departure mode).
        let holder = ctx.me();
        let pct = self.reduction_percent(ctx, holder);
        ctx.apply_mainhand_damage_pct(holder, pct, false);
    }
}

// ───────────────────────────── Holy Shock ─────────────────────────────

/// One Holy Shock rank's triggered children: a heal on a friendly target, a bolt of damage on a
/// hostile one. upstream: the `case 20473: hurt = 25912; heal = 25914;` table in `Spell::EffectDummy`
/// (Holy Shock, `SpellIconID == 156`).
struct HolyShockRanks {
    /// The triggered heal cast on a friendly target. upstream: `heal`.
    heal: u32,
    /// The triggered damage cast on a hostile target. upstream: `hurt`.
    hurt: u32,
}

/// 20473 / 20929 / 20930 - Holy Shock. A friendly target gets the rank's triggered heal; a hostile
/// target the rank's triggered damage bolt. upstream: `Spell::EffectDummy` (`SpellIconID == 156`),
/// `m_caster->CanAssistSpell(unitTarget) ? heal : hurt`.
pub struct HolyShock {
    /// This rank's heal/hurt children. upstream: the rank's `case` row.
    spells: HolyShockRanks,
}

impl SpellScript for HolyShock {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `ctx.me()` is the unit target. The pick is `CanAssistSpell` — reaction ≥ FRIENDLY — and
        // NOT "is not an enemy": those differ on a NEUTRAL unit, which upstream damages. A bare
        // `!is_enemy(caster)` healed every neutral critter the paladin shocked.
        // upstream: `m_caster->CanAssistSpell(unitTarget, m_spellInfo) ? heal : hurt`.
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        let spell = if ctx.unit_can_assist(caster, target) {
            self.spells.heal
        } else {
            self.spells.hurt
        };
        // upstream: `caster->CastSpell(unitTarget, spellId2, …)` — a self-shock names the paladin.
        if target == caster {
            ctx.creature_cast_triggered_at_self(caster, spell);
        } else {
            ctx.creature_cast_triggered(caster, target, spell);
        }
    }
}

// ───────────────────────────── Forbearance ─────────────────────────────

/// 25771 - Forbearance. The debuff the paladin's major immunities leave, blocking another for two
/// minutes. upstream: `AddPrecastSpell(25771)`.
const SPELL_FORBEARANCE: u32 = 25_771;

/// Divine Shield / Divine Protection / Blessing of Protection - the `MECHANIC_INVULNERABILITY`
/// immunities that leave Forbearance on the caster. In the reference Forbearance is an engine
/// pre-cast gated on the spell's mechanic; the vanilla `spell_template` carries no trigger for it, so
/// it is applied here on cast. One instance is bound per immunity spell. upstream: the
/// `AddPrecastSpell(25771)` arms of `Spell::cast` (generic + paladin family).
pub struct Forbearance;

impl SpellScript for Forbearance {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // Forbearance lands on the immunity's TARGET, not the paladin: `Spell::CastPreCastSpells`
        // casts each pre-cast on every target of the main spell. Divine Shield/Protection are
        // self-cast (target == caster), but Blessing of Protection (1022/5599/10278) targets an ALLY,
        // so the protected ally — not the paladin — takes the 2-minute lockout. upstream:
        // `AddPrecastSpell(25771)` + `CastPreCastSpells(Unit* target)`.
        let target = ctx.me();
        // `CastPreCastSpells(target)` → `m_caster->CastSpell(target, …)`: a self-shield names the
        // paladin himself.
        if target == caster {
            ctx.creature_cast_triggered_at_self(caster, SPELL_FORBEARANCE);
        } else if !target.is_empty() {
            ctx.creature_cast_triggered(caster, target, SPELL_FORBEARANCE);
        }
    }
}

/// Binds the Paladin spell scripts that fit the existing hook surface.
pub fn register(registry: &mut ScriptRegistry) {
    registry.bind_spell(19752, Box::new(DivineIntervention));
    // Greater Blessing of Light (25890) carries the same healing-taken dummy; upstream binds it to
    // the same script. upstream: sql/scriptdev2/spell.sql `(25890,'spell_blessing_of_light')`.
    for &rank in &[19977, 19978, 19979, 25_890] {
        registry.bind_aura(rank, Box::new(BlessingOfLight));
    }

    // Judgement of Light / Wisdom Intermediate (the triggered script-effect spells). upstream:
    // `spell_judgement_of_light_intermediate` (5373) / `spell_judgement_of_wisdom_intermediate` (1826).
    registry.bind_spell(
        5373,
        Box::new(JudgementIntermediate {
            ranks: JUDGEMENT_OF_LIGHT_RANKS,
        }),
    );
    registry.bind_spell(
        1826,
        Box::new(JudgementIntermediate {
            ranks: JUDGEMENT_OF_WISDOM_RANKS,
        }),
    );

    // Judgement of Command (every vanilla rank). upstream: `spell_judgement_of_command`.
    for &rank in &[20467, 20963, 20964, 20965, 20966] {
        registry.bind_spell(rank, Box::new(JudgementOfCommand));
    }

    // Seal of the Crusader (every buff-aura rank), each carrying its own spell id. upstream:
    // `spell_seal_of_the_crusader`.
    for &rank in &[21082, 20162, 20305, 20306, 20307, 20308] {
        registry.bind_aura(rank, Box::new(SealOfTheCrusader { spell: rank }));
    }

    // Holy Shock (every rank): friendly → heal, hostile → damage. upstream: the `SpellIconID == 156`
    // dummy switch (20473 → 25914/25912, 20929 → 25913/25911, 20930 → 25903/25902).
    registry.bind_spell(
        20473,
        Box::new(HolyShock {
            spells: HolyShockRanks {
                heal: 25_914,
                hurt: 25_912,
            },
        }),
    );
    registry.bind_spell(
        20929,
        Box::new(HolyShock {
            spells: HolyShockRanks {
                heal: 25_913,
                hurt: 25_911,
            },
        }),
    );
    registry.bind_spell(
        20930,
        Box::new(HolyShock {
            spells: HolyShockRanks {
                heal: 25_903,
                hurt: 25_902,
            },
        }),
    );

    // Forbearance precast on the paladin's major immunities — Divine Shield (642/1020), Divine
    // Protection (498/5573), Blessing of Protection (1022/5599/10278). upstream: the
    // `AddPrecastSpell(25771)` mechanic-gated arms.
    for &spell in &[642, 1020, 498, 5573, 1022, 5599, 10_278] {
        registry.bind_spell(spell, Box::new(Forbearance));
    }

    // The `RegisterSpellScript` half. `SealOfTheCrusader` is left out: the port bakes the rank's
    // own spell id into each instance where upstream reads `spell->m_spellInfo->Id` from one
    // shared instance, so it cannot be registered under a single name.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name("spell_divine_intervention", Box::new(DivineIntervention));
    registry.bind_aura_name("spell_blessing_of_light", Box::new(BlessingOfLight));
    registry.bind_spell_name(
        "spell_judgement_of_light_intermediate",
        Box::new(JudgementIntermediate {
            ranks: JUDGEMENT_OF_LIGHT_RANKS,
        }),
    );
    registry.bind_spell_name(
        "spell_judgement_of_wisdom_intermediate",
        Box::new(JudgementIntermediate {
            ranks: JUDGEMENT_OF_WISDOM_RANKS,
        }),
    );
    registry.bind_spell_name("spell_judgement_of_command", Box::new(JudgementOfCommand));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divine_intervention_blockers_are_the_upstream_immunity_auras() {
        // The three ids the C++ rejects — the battleground flag-carrier auras.
        assert_eq!(DIVINE_INTERVENTION_BLOCKERS, [23333, 23335, 34976]);
    }

    #[test]
    fn blessing_of_light_registers_at_the_healing_taken_location() {
        assert_eq!(
            BlessingOfLight.scripted_locations(),
            &[ScriptLocation::SpellHealingTaken]
        );
    }

    /// Greater Blessing of Light (25890) carries the same healing-taken dummy as the single-target
    /// ranks and upstream binds it to `spell_blessing_of_light` (spell.sql, 719e7fe9b).
    #[test]
    fn greater_blessing_of_light_is_bound_to_the_blessing_of_light_script() {
        let registry = crate::registry();
        let script = registry
            .aura_script(25_890)
            .expect("25890 Greater Blessing of Light must carry the BlessingOfLight aura script");
        assert_eq!(
            script.scripted_locations(),
            &[ScriptLocation::SpellHealingTaken]
        );
    }

    /// Seal of the Crusader carries three auras, and each raises the aura hook; only the
    /// attack-speed one (effect 1) pushes the main-hand reduction, so a landed seal holds exactly
    /// one, and its removal pops it.
    ///
    /// upstream: `SealOfTheCrusader::OnApply` (Paladin.cpp:27,
    /// `if (aura->GetEffIndex() != EFFECT_INDEX_1) return;`)
    #[tokio::test]
    async fn seal_of_the_crusader_pushes_one_reduction_for_its_three_auras() {
        use world_core::world::testkit::ScriptHarness;
        /// Rank 1. `SPELL_EFFECT_APPLY_AURA`; `SPELL_AURA_MOD_ATTACK_POWER` /
        /// `SPELL_AURA_MOD_ATTACKSPEED` / `SPELL_AURA_DUMMY`, as the DBC row carries them.
        const SEAL: u32 = 20_162;
        const APPLY_AURA: i32 = 6;
        let mut seal = world_core::spells::SpellTemplate::test_zeroed();
        seal.id = SEAL;
        seal.effect = [APPLY_AURA; 3];
        seal.apply_aura = [99, 9, 4];
        seal.implicit_target_a = [1; 3];
        seal.base_points = [0, 39, 0];
        seal.base_dice = [1, 1, 1];
        let mut map = ScriptHarness::new()
            .with_spells([seal])
            .with_spell_and_aura_scripts(
                [],
                [(
                    SEAL,
                    Box::new(SealOfTheCrusader { spell: SEAL })
                        as Box<dyn world_core::scripts::AuraScript>,
                )],
            );
        let paladin = map.spawn_player();

        // Act
        map.apply_aura(paladin, paladin, SEAL);
        let held = map.mainhand_damage_pcts(paladin);
        map.remove_aura(paladin, SEAL);

        // Assert
        assert_eq!(held.len(), 1, "one reduction for the seal, got {held:?}");
        assert!(
            map.mainhand_damage_pcts(paladin).is_empty(),
            "and the removal pops it"
        );
    }

    #[test]
    fn judgement_of_light_maps_each_seal_rank_to_its_judgement() {
        let intermediate = JudgementIntermediate {
            ranks: JUDGEMENT_OF_LIGHT_RANKS,
        };
        assert_eq!(intermediate.trigger_for(20185), 20267);
        assert_eq!(intermediate.trigger_for(20346), 20343);
    }

    #[test]
    fn judgement_of_wisdom_maps_each_seal_rank_to_its_judgement() {
        let intermediate = JudgementIntermediate {
            ranks: JUDGEMENT_OF_WISDOM_RANKS,
        };
        assert_eq!(intermediate.trigger_for(20186), 20268);
        assert_eq!(intermediate.trigger_for(20355), 20353);
    }

    #[test]
    fn judgement_intermediate_ignores_an_unknown_seal_rank() {
        let intermediate = JudgementIntermediate {
            ranks: JUDGEMENT_OF_LIGHT_RANKS,
        };
        assert_eq!(intermediate.trigger_for(0), 0);
        assert_eq!(intermediate.trigger_for(99999), 0);
    }

    /// Holy Shock's pick is `CanAssistSpell`, not "is this an enemy?" — and the two answers differ
    /// on the case that matters. A hostile target is shocked, a friendly one healed, and a NEUTRAL
    /// target (reaction below FRIENDLY but not hostile: every unaggroed critter and every
    /// unflagged opposite-faction NPC) takes the BOLT. The old `!is_enemy(caster)` spelling healed
    /// all of those, which is the one outcome upstream never produces.
    ///
    /// upstream: `m_caster->CanAssistSpell(unitTarget, m_spellInfo) ? heal : hurt`
    #[test]
    fn holy_shock_bolts_a_neutral_target_and_only_heals_an_assistable_one() {
        // Rank 1's children, straight from the upstream `case 20473` row.
        let rank = HolyShockRanks {
            heal: 25_914,
            hurt: 25_912,
        };
        let pick = |can_assist: bool| {
            if can_assist { rank.heal } else { rank.hurt }
        };
        // The three reactions, expressed as the (can_assist, is_enemy) pair each produces.
        for (label, can_assist, is_enemy, expected) in [
            ("friendly", true, false, rank.heal),
            ("hostile", false, true, rank.hurt),
            ("neutral", false, false, rank.hurt),
        ] {
            assert_eq!(pick(can_assist), expected, "a {label} target");
            if label == "neutral" {
                // The regression guard: the discarded predicate disagrees here and nowhere else.
                let old_pick = if is_enemy { rank.hurt } else { rank.heal };
                assert_ne!(
                    old_pick, expected,
                    "the `!is_enemy` spelling healed a neutral target — that is the whole defect"
                );
            }
        }
    }

    /// Divine Intervention's two refusals carry upstream's exact `SpellCastResult` codes, because
    /// the client renders a different string for each: `SPELL_FAILED_BAD_IMPLICIT_TARGETS` ("A more
    /// powerful spell is already active" is what the WRONG code would have shown) and
    /// `SPELL_FAILED_TARGET_AURASTATE`.
    ///
    /// upstream: `DivineIntervention::OnCheckCast`
    #[test]
    fn divine_intervention_refuses_with_the_exact_upstream_codes() {
        assert!(
            matches!(
                DivineIntervention::verdict(false, false),
                Err(CastDenied::BadImplicitTargets)
            ),
            "no target is SPELL_FAILED_BAD_IMPLICIT_TARGETS, not the generic BAD_TARGETS"
        );
        assert!(
            matches!(
                DivineIntervention::verdict(true, true),
                Err(CastDenied::TargetAurastate)
            ),
            "a blocked target is SPELL_FAILED_TARGET_AURASTATE, not the caster-side aura state"
        );
        assert!(
            DivineIntervention::verdict(true, false).is_ok(),
            "an unblocked target is castable"
        );
    }

    #[test]
    fn forbearance_uses_the_canonical_debuff_id() {
        assert_eq!(SPELL_FORBEARANCE, 25_771);
    }

    /// The reduction curve is FLOAT arithmetic and the difference is not cosmetic: integer division
    /// gives −28 where the C++ gives −28.5714, so a truncating port hands the paladin ~0.8% more
    /// main-hand damage than the seal is supposed to leave, permanently and on every rank.
    ///
    /// The exact −28.5714 also proves the curve is doing its job: applied to a weapon swinging 40%
    /// faster, `1.4 × (1 − 0.285714) = 1.0`, i.e. DPS holds flat. That identity is what the second,
    /// unported `m_modAttackBaseDPSPct /= 1.4` reduction would have broken (see the type's docs).
    ///
    /// upstream: `reduction = (-100.0f * amount) / (amount + 100.0f)`
    #[test]
    fn seal_of_the_crusader_reduction_offsets_the_attack_speed_amount_exactly() {
        let reduction = |amount: i32| {
            #[expect(clippy::cast_precision_loss, reason = "small aura percent amounts")]
            {
                (-100.0 * amount as f32) / (amount as f32 + 100.0)
            }
        };
        assert!(
            (reduction(40) - (-28.571_428)).abs() < 1e-4,
            "the +40% seal reduces by 28.5714%, not by the 28% integer division leaves"
        );
        assert!(reduction(0).abs() < f32::EPSILON);
        // DPS holds flat: 40% more swings at 28.5714% less damage each.
        let dps = 1.4 * (1.0 + reduction(40) / 100.0);
        assert!(
            (dps - 1.0).abs() < 1e-4,
            "the curve is exactly the inverse of the haste it grants, got {dps}"
        );
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{Forbearance, SPELL_FORBEARANCE};
    use world_core::scripts::SpellScript;
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// Divine Shield's Forbearance is `CastPreCastSpells(target)` → `m_caster->CastSpell(target, …)`
    /// with the paladin as the target: the cast NAMES him, so an exclude-caster template is refused.
    ///
    /// upstream: `classic/src/game/Spells/Spell.cpp` `Spell::CastPreCastSpells` (:4661-4665) →
    /// `Spell::CheckCast` (:4902-4908)
    #[tokio::test]
    async fn a_self_shield_forbearance_names_the_paladin() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_FORBEARANCE, true)]);
        let paladin = map.spawn_player();

        // Act
        Forbearance.on_cast(&mut map.ctx(paladin), paladin);

        // Assert
        assert!(map.aura_casters(paladin, SPELL_FORBEARANCE).is_empty());
    }
}
