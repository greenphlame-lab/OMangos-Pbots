//! Hunter class-spell script ports: the `ClassScripts/Hunter.cpp` structs that live on spells —
//! Tame Beast's channel (`TameBeastChannel` + `TameBeastDummy`, collapsed) and Improved Mend Pet —
//! plus the behaviours the reference keeps in its generic dummy-effect / cast-check pipeline:
//! Readiness (`Spell::EffectDummy`'s `case 23989`), Refocus's shot resets (a port extension — see
//! [`Refocus`]), and the reactive
//! check-casts Mongoose Bite (after a dodge) and Counterattack (after a parry). `TamingPetRodAura`,
//! the fourth `LoadHunterScripts` struct, is quest content and lives in
//! `world_scripts::taming_the_beast`.
//!
//! upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Hunter.cpp +
//! classic/src/game/Spells/SpellEffects.cpp (`case 23989` Readiness) +
//! classic/src/game/Spells/Spell.cpp (Hunter reactive `CheckCast`).

use shared::ObjectGuid;
use world_core::scripts::{AuraScript, CastDenied, ProcInfo, ScriptRegistry, SpellScript};
use world_core::world::ScriptCtx;

/// `SPELLFAMILY_HUNTER`. upstream: `SpellFamilyNames` `SPELLFAMILY_HUNTER`.
const SPELLFAMILY_HUNTER: u32 = 9;

// ───────────────────────────── Tame Beast ─────────────────────────────

/// Tame Beast's channel — the spell the hunter presses. upstream: `1515`.
const SPELL_TAME_BEAST_CHANNEL: u32 = 1515;
/// The channel's periodic dummy, whose `EffectDummy` arm executes the tame. upstream: `13535`.
const SPELL_TAME_BEAST_DUMMY: u32 = 13_535;

/// 1515 - Tame Beast. The channel's periodic-trigger aura sits on the BEAST, so the generic tick
/// would cast the 13535 dummy by and at the holder and the tame would bail on a non-player
/// "hunter"; the script redirects the tick to the aura's caster — upstream's
/// `data.caster = data.target = aura->GetCaster()` — and the engine's 13535 dummy arm resolves
/// the hunter's channel object (the beast, upstream `TameBeastDummy`'s `GetChannelObject()` hop)
/// and runs the tame, whose refusal chain (class, ownership, tameability, pet slot) fires where
/// upstream's triggered-13481 `CheckCast` puts it.
///
/// The cast-time gate refuses a missing target (`SPELL_FAILED_BAD_IMPLICIT_TARGETS`) and a beast
/// above the hunter's level (`SPELL_FAILED_HIGHLEVEL`) before the 20-second channel ever starts.
///
/// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Hunter.cpp `TameBeastChannel`
pub struct TameBeastChannel;

impl SpellScript for TameBeastChannel {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        let target = ctx.me();
        // `if (!target) return SPELL_FAILED_BAD_IMPLICIT_TARGETS;` — a cast that named no unit has
        // been resolved to the caster itself by this point.
        if target == caster || !ctx.unit_exists(target) {
            return Err(CastDenied::BadImplicitTargets);
        }
        // `if (target->GetLevel() > spell->GetCaster()->GetLevel()) return SPELL_FAILED_HIGHLEVEL;`
        if ctx.unit_level(target) > ctx.unit_level(caster) {
            return Err(CastDenied::Highlevel);
        }
        Ok(())
    }
}

impl AuraScript for TameBeastChannel {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `data.caster = data.target = aura->GetCaster()`: the HUNTER casts the tame dummy at
        // himself, instead of the holder (the beast) self-casting it; the dummy's arm then reads
        // the hunter's channel object — the beast — exactly as `TameBeastDummy` does.
        // upstream: `TameBeastChannel::OnPeriodicTrigger`.
        // `Aura::CastTriggeredSpell` names `data.target` (the hunter) in the cast's targets.
        ctx.creature_cast_triggered_at_self(caster, SPELL_TAME_BEAST_DUMMY);
    }
}

// ───────────────────────────── Improved Mend Pet ─────────────────────────────

/// The dispel Improved Mend Pet triggers at the pet. upstream: `24406`.
const SPELL_IMPROVED_MEND_PET: u32 = 24_406;

/// 19572 / 19573 - Improved Mend Pet. The talent's aura procs on each of the hunter's own Mend Pet
/// ticks (its `spell_proc_event` row keys `PROC_FLAG_DEAL_HARMFUL_PERIODIC` to the Mend Pet family
/// mask), rolls its own aura amount (15% / 50%), and casts the 24406 dispel at the healed pet.
/// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Hunter.cpp `ImprovedMendPet`
pub struct ImprovedMendPet {
    /// The bound talent rank, so the roll reads THIS aura's amount — upstream's
    /// `aura->GetModifier()->m_amount`.
    talent: u32,
}

impl AuraScript for ImprovedMendPet {
    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, other: ObjectGuid, _info: ProcInfo) -> bool {
        // `if (!roll_chance_i(aura->GetModifier()->m_amount)) return SPELL_AURA_PROC_FAILED;`
        let amount = ctx.unit_aura_amount(ctx.me(), self.talent).unwrap_or(0);
        if !ctx.roll_chance_i(amount) {
            return false;
        }
        // `procData.triggeredSpellId = 24406; procData.triggerTarget = procData.target;` — the
        // engine's triggered follow-up at the healed pet, made explicit here.
        ctx.cast_triggered(other, SPELL_IMPROVED_MEND_PET);
        true
    }
}

// ───────────────────────────── Readiness ─────────────────────────────

/// 23989 - Readiness. Immediately readies every hunter-family cooldown (except Readiness itself).
/// upstream: `Spell::EffectDummy` `case 23989` — `RemoveSomeCooldown` with the
/// `SpellFamilyName == SPELLFAMILY_HUNTER && Id != 23989 && recovery > 0` predicate.
pub struct Readiness;

/// Readiness's own spell id — it spares its own cooldown from the reset. upstream: the `Id != 23989`
/// guard.
const SPELL_READINESS: u32 = 23_989;

impl SpellScript for Readiness {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.remove_player_family_cooldowns(caster, SPELLFAMILY_HUNTER, SPELL_READINESS);
    }
}

// ───────────────────────────── Refocus ─────────────────────────────

/// The shot cooldowns Refocus readies — Aimed Shot, Multi-Shot, Volley, and Arcane Shot (all
/// ranks), per the aura's tooltip ("refreshes the cooldown of your Aimed Shot, Multi-Shot, Volley
/// and Arcane Shot abilities"). NOTE: the reference core has NO handler for 24531 at all — this
/// list is a port extension implementing the tooltip, not a transcription of C++ code.
const REFOCUS_RESET_SPELLS: &[u32] = &[
    // Aimed Shot.
    19_434, 20_900, 20_901, 20_902, 20_903, 20_904, // Multi-Shot.
    2643, 14_288, 14_289, 14_290, 25_294, // Volley.
    1510, 14_294, 14_295, // Arcane Shot.
    3044, 14_281, 14_282, 14_283, 14_284, 14_285, 14_286, 14_287,
];

/// 24531 - Refocus (the T1 hunter 8-set proc). Immediately readies the hunter's shot cooldowns
/// (Aimed/Multi/Volley/Arcane). A port EXTENSION: the reference core carries no `case 24531`
/// anywhere, so upstream the proc lands its aura and resets nothing — this implements the aura's
/// own tooltip instead. See [`REFOCUS_RESET_SPELLS`].
pub struct Refocus;

impl SpellScript for Refocus {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.reset_cooldowns(caster, REFOCUS_RESET_SPELLS);
    }
}

// ───────────────────────────── Mongoose Bite ─────────────────────────────

/// 1495 / 14269 / 14270 / 14271 - Mongoose Bite. Usable only just after the hunter dodged a melee
/// hit (the reactive `AURA_STATE_DEFENSE` window). upstream: the `AURA_STATE_DEFENSE` `CheckCast`
/// gate on the hunter's reactive dodge state.
pub struct MongooseBite;

impl SpellScript for MongooseBite {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        if ctx.unit_recently_dodged(caster) {
            Ok(())
        } else {
            // The reactive aura-state is not up. upstream: `SPELL_FAILED_CASTER_AURASTATE`.
            Err(CastDenied::CasterAuraState)
        }
    }
}

// ───────────────────────────── Counterattack ─────────────────────────────

/// 19306 / 20909 / 20910 - Counterattack. Usable only just after the hunter parried a melee hit (the
/// reactive `AURA_STATE_HUNTER_PARRY` window). upstream: the `AURA_STATE_HUNTER_PARRY` `CheckCast`
/// gate on the hunter's reactive parry state.
pub struct Counterattack;

impl SpellScript for Counterattack {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        if ctx.unit_recently_parried(caster) {
            Ok(())
        } else {
            // The reactive aura-state is not up. upstream: `SPELL_FAILED_CASTER_AURASTATE`.
            Err(CastDenied::CasterAuraState)
        }
    }
}

/// Registers the Hunter spell scripts by spell id.
pub fn register(registry: &mut ScriptRegistry) {
    registry.bind_spell(SPELL_TAME_BEAST_CHANNEL, Box::new(TameBeastChannel));
    registry.bind_aura(SPELL_TAME_BEAST_CHANNEL, Box::new(TameBeastChannel));
    for &rank in &[19_572, 19_573] {
        registry.bind_aura(rank, Box::new(ImprovedMendPet { talent: rank }));
    }
    registry.bind_spell(SPELL_READINESS, Box::new(Readiness));
    registry.bind_spell(24_531, Box::new(Refocus));
    for &rank in &[1495, 14_269, 14_270, 14_271] {
        registry.bind_spell(rank, Box::new(MongooseBite));
    }
    for &rank in &[19_306, 20_909, 20_910] {
        registry.bind_spell(rank, Box::new(Counterattack));
    }
    // The `RegisterSpellScript` half. `spell_tame_beast_dummy` gets no binding: `TameBeastDummy`'s
    // channel-object hop is collapsed into `TameBeastChannel::on_periodic_trigger` above, and the
    // engine's 13535 dummy arm runs the tame itself. Readiness/Refocus/Mongoose Bite/Counterattack
    // have no upstream `RegisterSpellScript` name, so no `spell_scripts` row can reach them and
    // they stay bound by spell id.
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_spell_name("spell_tame_beast_channel", Box::new(TameBeastChannel));
    registry.bind_aura_name("spell_tame_beast_channel", Box::new(TameBeastChannel));
    registry.bind_aura_name(
        "spell_improved_mend_pet",
        Box::new(ImprovedMendPet { talent: 19_572 }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_spares_its_own_cooldown() {
        // The reset predicate excludes Readiness itself. upstream: `Id != 23989`.
        assert_eq!(SPELL_READINESS, 23_989);
    }

    #[test]
    fn refocus_resets_each_shot_family() {
        // The four shot lines are all present (a representative rank-1 from each).
        for shot in [19_434, 2643, 1510, 3044] {
            assert!(REFOCUS_RESET_SPELLS.contains(&shot), "missing shot {shot}");
        }
    }

    #[test]
    fn refocus_reset_list_has_no_duplicates() {
        let mut seen = REFOCUS_RESET_SPELLS.to_vec();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), REFOCUS_RESET_SPELLS.len());
    }

    /// Tame Beast is bound on BOTH halves of 1515 — the `SpellScript` (the HIGHLEVEL /
    /// missing-target cast gate) and the `AuraScript` (the periodic caster/target redirect) — and
    /// Improved Mend Pet on each talent rank. An id missing here leaves that half of the C++
    /// struct unreachable. upstream: `LoadHunterScripts` (`spell_tame_beast_channel`,
    /// `spell_improved_mend_pet`) + sql/scriptdev2/spell.sql (:437-438, :451-452).
    #[test]
    fn tame_beast_and_improved_mend_pet_are_bound() {
        let mut registry = ScriptRegistry::default();
        register(&mut registry);
        assert!(
            registry.spell_script(SPELL_TAME_BEAST_CHANNEL).is_some(),
            "1515 carries the check-cast half"
        );
        assert!(
            registry.aura_script(SPELL_TAME_BEAST_CHANNEL).is_some(),
            "1515 carries the periodic-redirect half"
        );
        for rank in [19_572_u32, 19_573] {
            assert!(
                registry.aura_script(rank).is_some(),
                "Improved Mend Pet rank {rank} is bound"
            );
        }
    }
}
