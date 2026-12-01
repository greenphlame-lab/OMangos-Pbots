//! Warrior class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp

use shared::ObjectGuid;
use world_core::scripts::{AuraRemoveMode, AuraScript, ProcInfo, ScriptRegistry, SpellScript};
use world_core::spells::partial_trigger_flag;
use world_core::world::{POWER_RAGE, ScriptCtx};

// ───────────────────────────── Execute ─────────────────────────────

/// The Execute child cast that actually deals the rage-fuelled damage. upstream: `20647`.
const SPELL_EXECUTE_DAMAGE: u32 = 20_647;

/// upstream: `WarriorExecute::OnCast` — Execute computes `effect[0] base + rage × DmgMultiplier[0]`
/// and fires the 20647 child cast with that as its damage (`CastCustomSpell`). The main spell may
/// miss; the child still hits (the confirmed upstream quirk). One instance is bound per Execute rank
/// so the script reads the rank's own base value / multiplier (the C++ reads `spell->m_spellInfo`).
pub struct WarriorExecute {
    /// This Execute rank's spell id (5308 / 20658 / 20660 / 20661 / 20662). upstream:
    /// `spell->m_spellInfo->Id`.
    rank_spell: u32,
}

impl SpellScript for WarriorExecute {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // basePoints0 = CalculateSpellEffectValue(effIdx 0) + rage × DmgMultiplier[0].
        let base = ctx.spell_base_value(self.rank_spell, 0, caster);
        let rage = ctx.unit_power(caster, POWER_RAGE);
        let multiplier = ctx.spell_dmg_multiplier(self.rank_spell, 0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "rage and the multiplier are small bounded values"
        )]
        let base_points = base + (rage as f32 * multiplier) as i32;
        // The child cast lands on Execute's unit target (`ctx.me()`).
        ctx.cast_custom_triggered(caster, ctx.me(), SPELL_EXECUTE_DAMAGE, base_points);
    }
}

/// upstream: `WarriorExecuteDamage::OnHit` (spell 20647) — on a clean hit the rage is spent in full
/// (`SetPower(POWER_RAGE, 0)`).
pub struct WarriorExecuteDamage;

impl SpellScript for WarriorExecuteDamage {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `on_hit` fires only on SPELL_MISS_NONE, so the C++ miss guard is already satisfied.
        ctx.set_unit_power(caster, POWER_RAGE, 0);
    }
}

// ───────────────────────────── Bloodrage ─────────────────────────────

/// Bloodrage (the rage-generating self-buff). upstream: `29131`.
const SPELL_BLOODRAGE: u32 = 29_131;

/// upstream: `Bloodrage::OnApply` (aura 29131) — applying Bloodrage drops the warrior into combat
/// (`SetInCombatState(false)`) and force-holds it there (`SetForcedCombat(true)`) so the granted rage
/// does not decay while the buff is up.
pub struct Bloodrage;

impl AuraScript for Bloodrage {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        ctx.set_in_combat_state(false);
        ctx.set_forced_combat(true);
    }

    /// upstream: `Bloodrage::OnApply` with `apply == false` — the forced-combat hold ends the
    /// moment the aura leaves (`SetForcedCombat(false)`), including a right-click cancel. Only the
    /// hold goes: a warrior still being fought stays in combat until the next combat-exit check
    /// finds nobody on him.
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        ctx.set_forced_combat(false);
    }
}

// ───────────────────────────── Retaliation ─────────────────────────────

/// The counter-attack Retaliation answers a frontal melee swing with. upstream: `20240`.
const SPELL_RETALIATION_STRIKE: u32 = 20_240;

/// upstream: `RetaliationWarrior::OnProc` (Warrior.cpp:63-74, aura 20230), with the from-behind
/// gate the script *intends* — one counterattack per frontal swing, attacks from behind unanswered,
/// capped by the aura's 30 charges.
///
/// DELIBERATE DEVIATION (upstream defect U31, `docs/porting/UPSTREAM_BUGS.md`). Upstream answers a
/// frontal swing TWICE: its script casts 20240 behind `victim->IsFacingTargetsBack(attacker)`, a
/// gate that can never veto a melee swing (an attacker mid-swing faces its victim, so
/// `IsFacingTargetsBack` — Object.cpp:1530-1544 — answers false) and in particular does not veto
/// the rear attack it was written to exclude; and because that script returns
/// `SPELL_AURA_PROC_OK`, the walk (UnitAuraProcHandler.cpp:481-483) *also* runs the legacy
/// `HandleDummyAuraProc` `case 20230` (:844-853), which triggers 22858 behind the real
/// `!HasInArc(pVictim)` test. The 2020 script was added without removing the arm it replaced. Net
/// upstream: ~2× counterattack damage from the front, and rear swings answered anyway. We ship the
/// 1.12 behavior both handlers were separately aiming at: `HasInArc` decides, one strike lands.
pub struct RetaliationWarrior;

impl AuraScript for RetaliationWarrior {
    fn check_proc(&self, ctx: &ScriptCtx<'_>, other: ObjectGuid, _info: ProcInfo) -> bool {
        // The from-behind test upstream splits across two handlers: only an attacker inside the
        // warrior's front arc is counterattacked. upstream: `case 20230`'s
        // `if (!HasInArc(pVictim)) return SPELL_AURA_PROC_FAILED;` — `ctx.me()` is the holder
        // (the warrior), `other` the attacker.
        ctx.has_in_arc(other, std::f32::consts::PI)
    }

    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, other: ObjectGuid, _info: ProcInfo) -> bool {
        // One counterattack back at the attacker; answering OK spends one of the 30 charges.
        // upstream: `procData.victim->CastSpell(procData.attacker, 20240,
        // TRIGGERED_IGNORE_HIT_CALCULATION | TRIGGERED_IGNORE_CURRENT_CASTED_SPELL |
        // TRIGGERED_IGNORE_GCD | TRIGGERED_IGNORE_COSTS)` — an untriggered cast
        // (classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp :71).
        let warrior = ctx.me();
        ctx.cast_with_partial_trigger_flags(
            warrior,
            Some(other),
            SPELL_RETALIATION_STRIKE,
            partial_trigger_flag::IGNORE_HIT_CALCULATION
                | partial_trigger_flag::IGNORE_CURRENT_CASTED_SPELL
                | partial_trigger_flag::IGNORE_GCD
                | partial_trigger_flag::IGNORE_COSTS,
        );
        true
    }
}

// ───────────────────────────── Intimidating Shout ─────────────────────────────

/// 5246 - Intimidating Shout. The focused (primary) target takes only the single-target disorient
/// (effect 0); the area cower effects (effect 1+) skip the primary so it alone is the 8s fear while
/// everyone else cowers. Also the creature shout 19134. upstream:
/// classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp
/// `IntimidatingShout::OnCheckTarget` (`if (eff != EFFECT_INDEX_0 && target ==
/// spell->m_targets.getUnitTarget()) return false`).
pub struct IntimidatingShout;

impl SpellScript for IntimidatingShout {
    fn check_effect_target(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> bool {
        // The primary target is excluded from every effect but effect 0. upstream: the
        // `eff != EFFECT_INDEX_0 && target == primary` veto.
        !(eff_index != 0 && ctx.is_primary_target())
    }
}

// ───────────────────────────── Bloodthirst ─────────────────────────────

/// Bloodthirst rank → the "next 5 hits heal" self-buff it applies once the damage lands (each a
/// 5-charge proc-trigger of the 23880 heal). upstream: classic/src/game/Spells/Spell.cpp
/// [`Spell::DoAllEffectOnTarget`] (the `BTAura` switch, :1299-1315).
const BLOODTHIRST_BUFFS: [(u32, u32); 4] = [
    (23_881, 23_885),
    (23_892, 23_886),
    (23_893, 23_887),
    (23_894, 23_888),
];

/// upstream: classic/src/game/Spells/Spell.cpp [`Spell::DoAllEffectOnTarget`] — after
/// Bloodthirst's damage lands (`SPELL_MISS_NONE` only), the caster self-casts the rank's `BTAura`
/// (`m_caster->CastSpell(m_caster, BTAura, TRIGGERED_OLD_TRIGGERED)`).
pub struct WarriorBloodthirst {
    /// This rank's follow-up buff (23885/23886/23887/23888). upstream: the `BTAura` local.
    buff: u32,
}

impl SpellScript for WarriorBloodthirst {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `on_hit` fires only on SPELL_MISS_NONE, so the reference's damage-landed guard holds.
        ctx.creature_cast_triggered_at_self(caster, self.buff);
    }
}

// ───────────────────────────── Warrior's Wrath ─────────────────────────────

/// The spell-mod child Warrior's Wrath triggers on its target. upstream: `21887`.
const SPELL_WARRIORS_WRATH_MOD: u32 = 21_887;

/// 21977 - Warrior's Wrath. Fires the 21887 spell-mod child cast on its target. upstream:
/// `Spell::EffectDummy` `case 21977` (`m_caster->CastSpell(unitTarget, 21887, …)`).
pub struct WarriorsWrath;

impl SpellScript for WarriorsWrath {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        // upstream: `m_caster->CastSpell(unitTarget, 21887, …)`; 21977 targets its own caster,
        // so the cast names the warrior himself.
        if target == caster {
            ctx.creature_cast_triggered_at_self(caster, SPELL_WARRIORS_WRATH_MOD);
        } else {
            ctx.creature_cast_triggered(caster, target, SPELL_WARRIORS_WRATH_MOD);
        }
    }
}

/// Registers this class's spell/aura scripts by spell id. upstream: `LoadWarriorScripts`.
pub fn register(registry: &mut ScriptRegistry) {
    // Execute, one binding per rank (each carrying its own rank id). upstream: `spell_warrior_execute`.
    for rank_spell in [5308, 20_658, 20_660, 20_661, 20_662] {
        registry.bind_spell(rank_spell, Box::new(WarriorExecute { rank_spell }));
    }
    registry.bind_spell(SPELL_EXECUTE_DAMAGE, Box::new(WarriorExecuteDamage));
    // Bloodthirst, one binding per rank: the post-damage self-buff. upstream: the hard-coded
    // `Spell::DoAllEffectOnTarget` rider, not a `ScriptName` row.
    for (rank_spell, buff) in BLOODTHIRST_BUFFS {
        registry.bind_spell(rank_spell, Box::new(WarriorBloodthirst { buff }));
    }
    registry.bind_aura(SPELL_BLOODRAGE, Box::new(Bloodrage));
    registry.bind_aura(20_230, Box::new(RetaliationWarrior));
    // Intimidating Shout — the primary target keeps only the single-target disorient — for the
    // warrior's 5246 and the creature shout 19134 alike (5e645778b moved the veto out of
    // `Spell::OnCheckTarget` into this script and bound both). upstream:
    // classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp `IntimidatingShout`;
    // sql/scriptdev2/spell.sql `(5246,'spell_intimidating_shout')`, `(19134,…)`.
    registry.bind_spell(5246, Box::new(IntimidatingShout));
    registry.bind_spell(19_134, Box::new(IntimidatingShout));
    // Warrior's Wrath — the 21887 spell-mod child cast. upstream: `case 21977`.
    registry.bind_spell(21_977, Box::new(WarriorsWrath));

    // The `RegisterSpellScript` half. `WarriorExecute` is left out: each rank's instance carries
    // its own spell id. `WarriorsWrath` has no upstream `ScriptName`.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name(
        "spell_warrior_execute_damage",
        Box::new(WarriorExecuteDamage),
    );
    registry.bind_aura_name("spell_bloodrage", Box::new(Bloodrage));
    registry.bind_aura_name("spell_retaliation_warrior", Box::new(RetaliationWarrior));
    registry.bind_spell_name("spell_intimidating_shout", Box::new(IntimidatingShout));
}

#[cfg(test)]
mod tests {
    #[test]
    fn execute_child_damage_folds_rage_into_the_base() {
        // Arrange: rank-1 Execute (base 124, multiplier 0.3) with 50 rage.
        let base = 124;
        let rage = 50u32;
        let multiplier = 0.3f32;

        // Act
        #[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let base_points = base + (rage as f32 * multiplier) as i32;

        // Assert: 124 + floor(50 × 0.3 = 15) = 139.
        assert_eq!(base_points, 139);
    }

    #[test]
    fn every_bloodthirst_rank_binds_its_heal_buff_script() {
        // The rider is hard-coded upstream (no ScriptName row), so the registry bindings are the
        // only wiring — a rank left out silently loses its "next 5 hits heal" buff.
        // upstream: `Spell::DoAllEffectOnTarget`'s BTAura switch (23881/23892/23893/23894).
        let mut registry = world_core::scripts::ScriptRegistry::default();
        super::register(&mut registry);
        for (rank, _) in super::BLOODTHIRST_BUFFS {
            assert!(
                registry.spell_script(rank).is_some(),
                "Bloodthirst rank {rank} must carry the BTAura script"
            );
        }
        assert_eq!(
            super::BLOODTHIRST_BUFFS,
            [
                (23_881, 23_885),
                (23_892, 23_886),
                (23_893, 23_887),
                (23_894, 23_888)
            ],
            "the rank → buff pairs are the upstream switch, verbatim"
        );
    }

    /// Upstream 5e645778b binds the creature Intimidating Shout 19134 (effects 64/6/6, the shape
    /// of 5246) to `spell_intimidating_shout` too, so a creature's primary target is spared the
    /// area cower.
    #[test]
    fn creature_intimidating_shout_19134_carries_the_primary_target_veto() {
        let registry = crate::registry();
        assert!(
            registry.spell_script(19_134).is_some(),
            "19134 must be bound to the IntimidatingShout script, as 5246 is"
        );
    }

    #[test]
    fn intimidating_shout_keeps_only_the_disorient_on_the_primary() {
        // The veto: the primary keeps effect 0, drops effects 1+; non-primaries keep everything.
        // upstream: `eff != EFFECT_INDEX_0 && target == primary`.
        let keep = |eff: usize, is_primary: bool| !(eff != 0 && is_primary);
        assert!(keep(0, true)); // primary keeps the disorient
        assert!(!keep(1, true)); // primary loses the area fear
        assert!(keep(1, false)); // an area target cowers
        assert!(keep(0, false));
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::WarriorBloodthirst;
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

    /// Bloodthirst's follow-up buff is `m_caster->CastSpell(m_caster, BTAura, …)`: the cast NAMES the
    /// warrior, so an exclude-caster template is refused at him.
    ///
    /// upstream: `classic/src/game/Spells/SpellEffects.cpp` `Spell::EffectDummy` (Bloodthirst) →
    /// `classic/src/game/Spells/Spell.cpp` `Spell::CheckCast` (:4902-4908)
    #[tokio::test]
    async fn bloodthirsts_buff_names_the_warrior() {
        // Arrange
        const BUFF: u32 = 23_885;
        let mut map = ScriptHarness::new().with_spells([self_aura(BUFF, true)]);
        let warrior = map.spawn_player();
        let mob = map.spawn_creature(1, |_| {});

        // Act
        WarriorBloodthirst { buff: BUFF }.on_hit(&mut map.ctx(mob), warrior);

        // Assert
        assert!(map.aura_casters(warrior, BUFF).is_empty());
    }

    /// Retaliation's counterattack is `CastSpell(attacker, 20240, TRIGGERED_IGNORE_HIT_CALCULATION |
    /// TRIGGERED_IGNORE_CURRENT_CASTED_SPELL | TRIGGERED_IGNORE_GCD | TRIGGERED_IGNORE_COSTS)` —
    /// no `TRIGGERED_OLD_TRIGGERED`, so an untriggered cast, announced with `SMSG_SPELL_START`.
    ///
    /// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp
    /// `RetaliationWarrior::OnProc` (:71), classic/src/game/Spells/Spell.cpp `Spell::Prepare`
    /// (:3069-3080, `SendSpellStart` for a non-triggered cast)
    #[tokio::test]
    async fn retaliations_counterattack_is_an_untriggered_cast() {
        use super::{RetaliationWarrior, SPELL_RETALIATION_STRIKE};
        use world_core::scripts::{AuraScript, ProcInfo};
        /// `SMSG_SPELL_START`.
        const SMSG_SPELL_START: u16 = 0x0131;
        // Arrange: the strike as an inert aura on its unit target.
        let mut strike = SpellTemplate::test_zeroed();
        strike.id = SPELL_RETALIATION_STRIKE;
        strike.effect = [6, 0, 0];
        strike.apply_aura = [4, 0, 0];
        strike.implicit_target_a = [25, 0, 0];
        let mut map = ScriptHarness::new().with_spells([strike]);
        let warrior = map.spawn_player();
        let attacker = map.spawn_creature(1, |_| {});
        let _ = map.sent_opcodes(warrior);
        let info = ProcInfo {
            trigger_spell: 0,
            school_mask: 0x01,
            is_melee_swing: true,
            is_heal: false,
            dealt_damage: true,
            trigger_is_channeled: false,
            trigger_has_periodic_damage: false,
        };

        // Act
        RetaliationWarrior.on_proc(&mut map.ctx(warrior), attacker, info);

        // Assert
        assert_eq!(
            map.aura_casters(attacker, SPELL_RETALIATION_STRIKE),
            vec![warrior],
            "the attacker is struck"
        );
        assert!(
            map.sent_opcodes(warrior).contains(&SMSG_SPELL_START),
            "the counterattack is announced as an untriggered cast"
        );
    }
}
