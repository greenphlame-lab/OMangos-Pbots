//! Rogue class-spell `SpellScript`/`AuraScript` ports.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Rogue.cpp

use shared::ObjectGuid;
use world_core::auras::AURA_MOD_STEALTH;
use world_core::scripts::{AuraScript, ProcInfo, ScriptRegistry, SpellScript};
use world_core::spells::SPELLFAMILY_ROGUE;
use world_core::world::ScriptCtx;

/// Stealth (the base spell whose chain-rank is re-applied). upstream: `1784`.
const SPELL_STEALTH_BASE: u32 = 1784;
/// Preparation (clears the rogue's own class cooldowns). upstream: `14185`.
const SPELL_PREPARATION: u32 = 14_185;
/// Earthbind (the totem snare whose proc must not break Stealth). upstream: `SPELL_EARTHBIND`.
const SPELL_EARTHBIND: u32 = 3600;
/// Improved Vanish rank-trigger aura (100% trigger chance). upstream: `23582`.
const SPELL_IMPROVED_VANISH: u32 = 23_582;
/// The Improved Vanish triggered effect. upstream: `23583`.
const SPELL_IMPROVED_VANISH_TRIGGER: u32 = 23_583;

// ───────────────────────────── Preparation ─────────────────────────────

/// upstream: `Preparation::OnEffectExecute` (spell 14185) — immediately readies the rogue's own class
/// cooldowns (`SpellFamilyName == SPELLFAMILY_ROGUE && Id != 14185`).
pub struct Preparation;

impl SpellScript for Preparation {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: only a player caster has cooldowns to clear; the family filter spares Preparation
        // itself.
        ctx.remove_player_family_cooldowns(caster, SPELLFAMILY_ROGUE, SPELL_PREPARATION);
    }
}

// ───────────────────────────── Stealth ─────────────────────────────

/// upstream: `Stealth::OnCheckProc` (aura 1784, also Prowl) — per the 1.12.0 patch notes the Earthbind
/// snare must not break Stealth, so its proc is vetoed.
pub struct Stealth;

/// Whether a proc from `trigger_spell` is allowed to break Stealth. upstream:
/// `Stealth::OnCheckProc` (the Earthbind veto).
fn stealth_proc_allowed(trigger_spell: u32) -> bool {
    trigger_spell != SPELL_EARTHBIND
}

impl AuraScript for Stealth {
    fn check_proc(&self, _ctx: &ScriptCtx<'_>, _other: ObjectGuid, info: ProcInfo) -> bool {
        // upstream: `if (data.spell && data.spell->Id == SPELL_EARTHBIND) return false;`.
        stealth_proc_allowed(info.trigger_spell)
    }
}

// ───────────────────────────── Vanish ─────────────────────────────

/// upstream: `VanishRogue::OnCast` (spell 1856) — re-applies the rogue's highest Stealth rank (resetting
/// its cooldown), and, with Improved Vanish (23582) up, triggers 23583.
pub struct VanishRogue;

impl SpellScript for VanishRogue {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.cast_highest_known_rank(caster, SPELL_STEALTH_BASE);
        // upstream: the override-script stand-in — Improved Vanish (100% trigger chance) fires 23583.
        if ctx.unit_has_aura(caster, SPELL_IMPROVED_VANISH) {
            // upstream: `spell->GetCaster()->CastSpell(nullptr, 23583, TRIGGERED_OLD_TRIGGERED)`.
            ctx.creature_cast_triggered_untargeted(caster, SPELL_IMPROVED_VANISH_TRIGGER);
        }
    }
}

// ───────────────────────────── Sap ─────────────────────────────

/// upstream: `SapRogue::OnHit` (spell 6770) — Sap suppresses its own stealth-break proc
/// (`SPELL_ATTR_EX3_SUPPRESS_TARGET_PROCS`), so it strips the target's stealth by hand on a clean hit.
pub struct SapRogue;

impl SpellScript for SapRogue {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `on_hit` fires only on SPELL_MISS_NONE; `ctx.me()` is the struck unit target.
        ctx.remove_unit_auras_of_type(ctx.me(), AURA_MOD_STEALTH);
    }
}

// ───────────────────────────── Improved Sap ─────────────────────────────

/// upstream: `ImprovedSap::OnSuccessfulFinish` — re-applies the rogue's highest Stealth rank once
/// the talent's triggered "Vanished" (14093) finishes. The C++ header comment names the talent
/// (14076); the binding is on 14093 (see [`register`]).
pub struct ImprovedSap;

impl SpellScript for ImprovedSap {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.cast_highest_known_rank(caster, SPELL_STEALTH_BASE);
    }
}

// ───────────────────────────── Setup ─────────────────────────────

/// upstream: `SetupRogue::OnCheckProc` (aura 13983) — Setup procs only when the attacker is the
/// victim's current target (`data.victim->GetTarget() == data.attacker`).
pub struct SetupRogue;

/// Whether Setup may proc: the ROGUE's own current target (`rogue_target`) must be the `attacker`
/// that just struck them. The direction matters — the mirror image (the attacker's target being the
/// rogue) is true of nearly every incoming blow and would make the talent proc on everything.
///
/// upstream: `SetupRogue::OnCheckProc` — `return data.victim->GetTarget() == data.attacker;`
fn setup_proc_allowed(rogue_target: Option<ObjectGuid>, attacker: ObjectGuid) -> bool {
    rogue_target == Some(attacker)
}

impl AuraScript for SetupRogue {
    fn check_proc(&self, ctx: &ScriptCtx<'_>, other: ObjectGuid, _info: ProcInfo) -> bool {
        // `ctx.me()` is the holder (the victim of the strike, i.e. the rogue); `other` is the
        // attacker. Setup rewards the rogue who is already facing down the unit that struck them,
        // so a mob taking a swing at a rogue busy on another target grants nothing.
        setup_proc_allowed(ctx.unit_target(ctx.me()), other)
    }
}

/// Registers this class's spell/aura scripts by spell id. upstream: `LoadRogueScripts`.
pub fn register(registry: &mut ScriptRegistry) {
    registry.bind_spell(SPELL_PREPARATION, Box::new(Preparation));
    registry.bind_aura(SPELL_STEALTH_BASE, Box::new(Stealth));
    registry.bind_spell(1856, Box::new(VanishRogue));
    registry.bind_spell(6770, Box::new(SapRogue));
    registry.bind_aura(13_983, Box::new(SetupRogue));

    // The `RegisterSpellScript` half. The id arms above cover only rank 1 of Stealth, Vanish, Sap
    // and Setup; the `spell_scripts` rows are what put the same script on the other ranks
    // (1785-1787/5215/6783/9913, 1857, 2070/11297, 14070/14071), which is why they were inert here
    // until the table was read.
    //
    // Improved Sap gets NO id arm, deliberately. The C++ comment reads `// 14076 - Improved Sap`,
    // but 14076 is the TALENT — a passive aura-42 (`PROC_TRIGGER_SPELL`) that fires 14093
    // ("Vanished") — and it is 14093, the sanctuary effect that actually finishes, that
    // `sql/scriptdev2/spell.sql` binds and that must re-stealth the rogue. The talent itself is
    // never cast, so a 14076 arm could only ever mislead. The name registration below plus the
    // 14093 `spell_scripts` row are the whole binding, exactly as upstream ships it.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name("spell_preparation", Box::new(Preparation));
    registry.bind_aura_name("spell_stealth", Box::new(Stealth));
    registry.bind_spell_name("spell_vanish", Box::new(VanishRogue));
    registry.bind_spell_name("spell_sap", Box::new(SapRogue));
    registry.bind_spell_name("spell_improved_sap", Box::new(ImprovedSap));
    registry.bind_aura_name("spell_setup_rogue", Box::new(SetupRogue));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stealth_suppresses_only_the_earthbind_break() {
        // Earthbind's snare proc is vetoed; an unrelated trigger (and a bare swing, id 0) is allowed.
        assert!(!stealth_proc_allowed(SPELL_EARTHBIND));
        assert!(stealth_proc_allowed(0));
        assert!(stealth_proc_allowed(1725)); // Distract — not vetoed in 1.12 upstream.
    }

    /// A guid stand-in for each side of the strike.
    fn guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(shared::HighGuid::Unit, counter)
    }

    // `data.victim->GetTarget() == data.attacker`: the ROGUE must be targeting its attacker.
    #[test]
    fn setup_procs_only_when_the_rogue_targets_its_attacker() {
        let attacker = guid(1);
        let someone_else = guid(2);
        assert!(setup_proc_allowed(Some(attacker), attacker));
        assert!(
            !setup_proc_allowed(Some(someone_else), attacker),
            "a rogue busy on another target gets nothing"
        );
        assert!(
            !setup_proc_allowed(None, attacker),
            "an untargeting rogue gets nothing"
        );
    }

    /// Improved Sap is bound by NAME plus the shipped `spell_scripts` row on 14093 ("Vanished"),
    /// never on the 14076 TALENT, which is a passive proc aura and is never cast.
    ///
    /// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Rogue.cpp
    /// `LoadRogueScripts` + sql/scriptdev2/spell.sql (:411, `(14093,'spell_improved_sap')`)
    #[test]
    fn improved_sap_is_bound_by_name_only_never_on_the_talent_id() {
        let mut registry = ScriptRegistry::default();
        register(&mut registry);
        assert!(
            registry.spell_script(14_076).is_none(),
            "14076 is the talent aura, not the finishing cast"
        );
    }
}
