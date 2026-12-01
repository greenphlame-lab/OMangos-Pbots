//! Ports of the generic dummy-effect spell scripts in `scripts/world/spell_scripts.cpp` —
//! `SpellScript`s bound by spell id (the Rust counterpart of `RegisterSpellScript<…>`).
//!
//! Every vanilla-valid script in `spell_scripts.cpp` (a known 1.12 spell id whose behaviour the
//! current [`ScriptCtx`](world_core::world::ScriptCtx) / `AuraScript` verb surface expresses) is
//! ported here; nothing remains held back.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/spell_scripts.cpp`.

use rand::Rng as _;
use shared::ObjectGuid;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, CastDenied, ProcInfo, ScriptLocation, SpellScript,
};
use world_core::world::ScriptCtx;

// quest 6661 (the Deeprun Tram rat-charming quest). upstream: `spell_scripts.cpp` `enum`
// (`SPELL_MELODIOUS_RAPTURE_VISUAL`, `NPC_DEEPRUN_RAT`, `NPC_ENTHRALLED_DEEPRUN_RAT`).
/// The visual the enthralled rat plays as it is charmed. upstream: `SPELL_MELODIOUS_RAPTURE_VISUAL`.
const SPELL_MELODIOUS_RAPTURE_VISUAL: u32 = 21_051;
/// The wild Deeprun rat — the only valid target. upstream: `NPC_DEEPRUN_RAT`.
const NPC_DEEPRUN_RAT: u32 = 13_016;
/// What the rat becomes once enthralled (and the kill credit). upstream: `NPC_ENTHRALLED_DEEPRUN_RAT`.
const NPC_ENTHRALLED_DEEPRUN_RAT: u32 = 13_017;

/// Melodious Rapture (21050): a Deeprun rat played to becomes an Enthralled Deeprun Rat that follows
/// the caster, granting the kill credit. Refuses any target that is not a wild Deeprun rat; the
/// effect only runs for a player caster (the flute player).
///
/// upstream: `spell_scripts.cpp` `MelodiousRapture` (`RegisterSpellScript("spell_melodious_rapture")`).
pub struct MelodiousRapture;

impl SpellScript for MelodiousRapture {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), world_core::scripts::CastDenied> {
        // upstream: OnCheckCast — the unit target must be a wild Deeprun rat.
        let target = ctx.me();
        if target.is_empty() || ctx.unit_entry(target) != NPC_DEEPRUN_RAT {
            return Err(world_core::scripts::CastDenied::BadTargets);
        }
        Ok(())
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: OnEffectExecute — `if (!caster->IsPlayer()) return;`. The flute (item 17117) is
        // the only source of 21050, so the charm runs for the player who plays it (547c55eb9; the
        // earlier inverted guard made quest 6661 impossible).
        if !caster.is_player() {
            return;
        }
        ctx.morph(NPC_ENTHRALLED_DEEPRUN_RAT);
        // upstream: `target->CastSpell(nullptr, SPELL_MELODIOUS_RAPTURE_VISUAL, TRIGGERED_NONE)`.
        let rat = ctx.me();
        ctx.creature_cast_untargeted(rat, SPELL_MELODIOUS_RAPTURE_VISUAL);
        ctx.follow(caster);
        ctx.kill_credit(caster, NPC_ENTHRALLED_DEEPRUN_RAT);
    }
}

/// The Naxxramas Entry Flag trigger the cloak forwards to. upstream: `spell_scripts.cpp`
/// `caster->CastSpell(target, 29296, …)` (Naxxramas Entry Flag Trigger DND).
const SPELL_NAXX_ENTRY_FLAG_TRIGGER: u32 = 29_296;

/// Arcane Cloaking (28006): used on a player, it forwards the Naxxramas Entry Flag trigger onto that
/// player (the Dread Citadel attunement DND). Does nothing for a non-player target.
///
/// upstream: `spell_scripts.cpp` `ArcaneCloaking` (`RegisterSpellScript("spell_arcane_cloaking")`).
pub struct ArcaneCloaking;

impl SpellScript for ArcaneCloaking {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // The dummy names no target mode, so it runs targetless and upstream's `GetUnitTarget()`
        // is always null: the flag was never cast. `me` is the cast's explicit target here — the
        // player the quest-reward cast is aimed at. Fixed per UPSTREAM_BUGS.md (Arcane Cloaking
        // reads a unit target its targetless dummy never has).
        let target = ctx.me();
        // upstream: `if (target && target->IsPlayer()) caster->CastSpell(target, 29296, …)`.
        // The quest reward's cast is the player's own (`Player::RewardQuest`'s
        // `caster->CastSpell(this, …)` with `caster = this`), so the flag is then named at himself.
        if target.is_player() {
            if target == caster {
                ctx.creature_cast_triggered_at_self(caster, SPELL_NAXX_ENTRY_FLAG_TRIGGER);
            } else {
                ctx.creature_cast_triggered(caster, target, SPELL_NAXX_ENTRY_FLAG_TRIGGER);
            }
        }
    }
}

/// The four PX-238 Winter Wondervolt transform spells the trap rolls between. upstream:
/// `spell_scripts.cpp` `uint32 spells[4] = {26272, 26157, 26273, 26274}`.
const WONDERVOLT_TRANSFORMS: [u32; 4] = [26_272, 26_157, 26_273, 26_274];

/// PX-238 Winter Wondervolt Trap (26275): the effect-0 dummy transforms its unit target into one of
/// four random Winter-Veil costumes (gnome/etc.), as a triggered self-cast.
///
/// upstream: `spell_scripts.cpp` `WondervoltTrap` (`RegisterSpellScript("spell_wondervolt_trap")`).
pub struct WondervoltTrap;

impl SpellScript for WondervoltTrap {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `if (effIdx == EFFECT_INDEX_0)` — only the first effect transforms.
        let target = ctx.me();
        if target.is_empty() {
            return;
        }
        // upstream: `spells[urand(0, 3)]` cast triggered on the target itself.
        let pick = rand::rng().random_range(0..WONDERVOLT_TRANSFORMS.len());
        if let Some(&spell) = WONDERVOLT_TRANSFORMS.get(pick) {
            // upstream: `GetUnitTarget()->CastSpell(GetUnitTarget(), spells[urand(0, 3)], …)`.
            ctx.creature_cast_triggered_at_self(target, spell);
        }
    }
}

/// Net Guard (11920) / Hate to Half (19707): the effect-0 dummy halves the *caster's* threat toward
/// its target (a controlled threat drop). One stateless script serves both — they are identical.
///
/// upstream: `spell_scripts.cpp` `NetGuard` / `HateToHalf`
/// (`RegisterSpellScript("spell_net_guard" / "spell_hate_to_half")`).
pub struct HalveCasterThreat;

impl SpellScript for HalveCasterThreat {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (effIdx != EFFECT_INDEX_0) return;` then
        // `caster->getThreatManager().modifyThreatPercent(target, -50)`.
        let target = ctx.me();
        ctx.modify_threat_pct_from(caster, target, -50);
    }
}

/// Hate to Zero (9204 / 20538 / 26569 / 26637): the effect-0 dummy wipes the *caster's* threat
/// toward its target entirely (a full threat drop). One stateless script serves every rank.
///
/// upstream: `spell_scripts.cpp` `HateToZero` (`RegisterSpellScript("spell_hate_to_zero")`).
pub struct ZeroCasterThreat;

impl SpellScript for ZeroCasterThreat {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `caster->getThreatManager().modifyThreatPercent(target, -100)`.
        let target = ctx.me();
        ctx.modify_threat_pct_from(caster, target, -100);
    }
}

/// Random Aggro (25680 / 27628): the effect dummy puts the caster onto its target's threat — a
/// baseline threat injection (the C++ `AddThreat` with the default `0.0f` amount, which still seats
/// the target on the list and lets normal threat accrue). spell.sql binds `spell_random_aggro` to
/// these two ids (not 23878, which is `spell_random_aggro_1000000`).
///
/// upstream: `spell_scripts.cpp` `RandomAggro` (`RegisterSpellScript("spell_random_aggro")`).
pub struct RandomAggro;

impl SpellScript for RandomAggro {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `spell->GetCaster()->AddThreat(spell->GetUnitTarget())` (amount defaults to 0).
        let target = ctx.me();
        ctx.add_threat_from(caster, target, 0.0);
    }
}

/// The petrification aura itself, shed by [`shed_stoned`]. upstream: `SPELL_STONED = 10255`.
const SPELL_STONED: u32 = 10_255;
/// The entry guard 25507 (a TBC-only creature absent from 1.12) Stoned skips — kept so the port
/// reads against the C++. upstream: `spell_scripts.cpp` `Stoned` `if (target->GetEntry() == 25507)`.
const STONED_EXEMPT_ENTRY: u32 = 25_507;
/// The cleanup spell Stoned re-casts on removal to drop the flags + root it set. upstream:
/// `spell_scripts.cpp` `target->CastSpell(nullptr, 10254, …)`.
const SPELL_STONED_REMOVE: u32 = 10_254;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: `UnitDefines.h`.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: `UnitDefines.h`.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `UNIT_FLAG_UNINTERACTIBLE` (vanilla `UNIT_FLAG_NOT_SELECTABLE`). upstream: `UnitDefines.h`.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_FLAG_DISABLE_MOVE` — the `UNIT_STAT_ROOT` the C++ adds is expressed here as the rooting
/// `UNIT_FIELD_FLAGS` bit (the only root-toggle the script surface exposes). upstream: the
/// `addUnitState(UNIT_STAT_ROOT)` Stoned sets on apply.
const UNIT_FLAG_DISABLE_MOVE: u32 = 0x0000_0004;

/// Stoned (10255): the petrification aura roots the holding creature and makes it immune /
/// non-interactible while applied, then on removal re-casts 10254 to unwind those flags. A no-op for
/// players and for the exempt TBC creature.
///
/// upstream: `spell_scripts.cpp` `Stoned` (`RegisterSpellScript("spell_stoned")`).
pub struct Stoned;

impl AuraScript for Stoned {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        let target = ctx.me();
        // upstream: only creatures (and not the exempt entry) are petrified.
        if !target.is_any_creature() || ctx.unit_entry(target) == STONED_EXEMPT_ENTRY {
            return;
        }
        // upstream: `SetFlag(IMMUNE_TO_PLAYER | IMMUNE_TO_NPC | UNINTERACTIBLE)` + root.
        ctx.set_unit_flag_on(
            target,
            UNIT_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC | UNIT_FLAG_UNINTERACTIBLE,
            true,
        );
        ctx.set_unit_flag_on(target, UNIT_FLAG_DISABLE_MOVE, true);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        let target = ctx.me();
        if !target.is_any_creature() || ctx.unit_entry(target) == STONED_EXEMPT_ENTRY {
            return;
        }
        // upstream: the dummy effect of 10254 clears the flags/root the apply set.
        // upstream: `target->CastSpell(nullptr, 10254, TRIGGERED_OLD_TRIGGERED)`.
        ctx.creature_cast_triggered_untargeted(target, SPELL_STONED_REMOVE);
    }
}

/// Clears the petrification bundle [`Stoned`]'s apply set on `statue`: the immunity /
/// uninteractible flags and the root. upstream: the `case 10254` body —
/// `clearUnitState(UNIT_STAT_ROOT)` + `RemoveFlag(UNIT_FIELD_FLAGS, IMMUNE_TO_PLAYER |
/// IMMUNE_TO_NPC | UNINTERACTIBLE)`.
fn shed_stoned_flags(ctx: &mut ScriptCtx<'_>, statue: ObjectGuid) {
    ctx.set_unit_flag_on(
        statue,
        UNIT_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC | UNIT_FLAG_UNINTERACTIBLE,
        false,
    );
    ctx.set_unit_flag_on(statue, UNIT_FLAG_DISABLE_MOVE, false);
}

/// Stone Dwarf Awaken Visual (10254): the recast [`Stoned`]'s removal fires — its dummy effect
/// unwinds the petrification bundle from the *casting* statue (the recast is always the statue's
/// own self-cast, see spell 10255). A no-op for a non-creature caster.
///
/// upstream: `SpellEffects.cpp` `Spell::EffectDummy` (`case 10254` — "Stone Dwarf Awaken Visual").
pub struct StoneDwarfAwakenVisual;

impl SpellScript for StoneDwarfAwakenVisual {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (m_caster->GetTypeId() == TYPEID_UNIT)` — the unwind acts on the caster.
        if caster.is_any_creature() {
            shed_stoned_flags(ctx, caster);
        }
    }
}

/// Sheds this creature's Stoned petrification in one scripted step: drops the 10255 aura and
/// unwinds the flag bundle its apply set. The module-side stand-in for upstream's
/// `RemoveAurasDueToSpell(SPELL_STONED)`, whose flag unwind rides the aura's removal recast of
/// 10254 ([`StoneDwarfAwakenVisual`]) — a chain the engine only replays on expiry/death, not on a
/// scripted removal (the BRD Ironhand Guardians wake through this).
///
/// upstream: `Unit::RemoveAurasDueToSpell(SPELL_STONED)` + `Spell::EffectDummy` `case 10254`.
pub fn shed_stoned(ctx: &mut ScriptCtx<'_>) {
    ctx.remove_aura(SPELL_STONED);
    let me = ctx.me();
    shed_stoned_flags(ctx, me);
}

/// The `spell_shroud_of_death` script: while held, the aura sets `UNIT_AURAFLAG_ALIVE_INVISIBLE` on
/// its holder — living observers cannot see the (dead-interactible) NPC, only dead/ghost players
/// can — and clears it on removal. Registered by name only: upstream unbound Shroud of Death 27978
/// (cf284a158), whose ghost NPCs are hidden by 27614's type-5 invisibility instead.
///
/// upstream: `spell_scripts.cpp` `InvisibleForAlive` (`RegisterSpellScript("spell_shroud_of_death")`).
pub struct ShroudOfDeath;

impl AuraScript for ShroudOfDeath {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // upstream: `aura->GetTarget()->m_AuraFlags |= UNIT_AURAFLAG_ALIVE_INVISIBLE`.
        let target = ctx.me();
        ctx.set_alive_invisible(target, true);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // upstream: `aura->GetTarget()->m_AuraFlags &= ~UNIT_AURAFLAG_ALIVE_INVISIBLE`.
        let target = ctx.me();
        ctx.set_alive_invisible(target, false);
    }
}

/// The Increased Healing Done dummy ranks (4406/4407 etc. cast 27855/28851/28853/28856). Registered
/// at the [`SpellHealingDone`](ScriptLocation::SpellHealingDone) location; the engine consults the
/// holder's auras at the healing-done bonus step and adds the dummy effect's flat amount.
///
/// upstream: `spell_scripts.cpp` `IncreasedHealingDoneDummy`
/// (`RegisterSpellScript("spell_increased_healing_done_dummy")`).
pub struct IncreasedHealingDoneDummy;

impl AuraScript for IncreasedHealingDoneDummy {
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[ScriptLocation::SpellHealingDone]
    }

    fn calc_damage(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _target: ObjectGuid,
        aura_spell: u32,
        _heal_spell: u32,
        eff_index: usize,
        advertised_benefit: &mut i32,
        _total_mod: &mut f64,
    ) {
        // upstream: `advertisedBenefit += aura->GetModifier()->m_amount` — the matched dummy effect's
        // rolled amount on the holder (the caster, for the done location).
        *advertised_benefit += ctx.spell_base_value(aura_spell, eff_index, caster);
    }
}

/// The Increased Spell Damage Done dummy ranks (cast 27859/28857). Registered at the
/// [`SpellDamageDone`](ScriptLocation::SpellDamageDone) location; the engine consults the holder's
/// auras at the spell-damage-done bonus step and adds the dummy effect's flat amount.
///
/// upstream: `spell_scripts.cpp` `IncreasedSpellDamageDoneDummy`
/// (`RegisterSpellScript("spell_increased_spell_damage_done_dummy")`).
pub struct IncreasedSpellDamageDoneDummy;

impl AuraScript for IncreasedSpellDamageDoneDummy {
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[ScriptLocation::SpellDamageDone]
    }

    fn calc_damage(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _target: ObjectGuid,
        aura_spell: u32,
        _spell: u32,
        eff_index: usize,
        advertised_benefit: &mut i32,
        _total_mod: &mut f64,
    ) {
        // upstream: `advertisedBenefit += aura->GetModifier()->m_amount`.
        *advertised_benefit += ctx.spell_base_value(aura_spell, eff_index, caster);
    }
}

/// How long Illusion Passive waits before despawning the illusion once it procs. upstream:
/// `spell_scripts.cpp` `ForcedDespawn(1000)`.
const ILLUSION_DESPAWN_MS: u32 = 1_000;

/// Illusion Passive (7131): a passive self-buff on the various illusion NPCs; the first time it procs
/// (the illusion is struck / acts), the illusion creature despawns itself after one second. Bound to
/// the illusion creatures, whose holder is also the aura's caster, so the despawn lands on `me`.
///
/// upstream: `spell_scripts.cpp` `IllusionPassive` (`RegisterSpellScript("spell_illusion_passive")`).
pub struct IllusionPassive;

impl AuraScript for IllusionPassive {
    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, _other: ObjectGuid, _info: ProcInfo) -> bool {
        // upstream: `if (caster->IsCreature()) ForcedDespawn(1000)` — the passive is a self-buff on
        // the illusion creature, so the aura's caster is the holder (`me`).
        if ctx.me().is_any_creature() {
            ctx.despawn_after(ILLUSION_DESPAWN_MS);
        }
        // upstream: `return SPELL_AURA_PROC_OK;`
        true
    }
}

/// Scourge Strike (28265): a creature ability whose script-target filter drops any player or
/// player-controlled victim — the Scourge mob only ever strikes other NPCs. A charmed creature keeps
/// a CREATURE guid yet is player-controlled, which [`is_player_controlled`](ScriptCtx::is_player_controlled)
/// catches where a plain `is_player` check would not.
///
/// upstream: `spell_scripts.cpp` `spell_scourge_strike` (`RegisterSpellScript("spell_scourge_strike")`).
pub struct ScourgeStrike;

impl SpellScript for ScourgeStrike {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        // upstream: `if (target->IsPlayer() || target->IsPlayerControlled()) return false;`.
        !ctx.is_player_controlled(ctx.me())
    }
}

/// The "goes into a rage after seeing a friend fall" line the Crushridge death roars. upstream:
/// `spell_scripts.cpp` `SAY_RAGE_FALLEN = 1151`.
const SAY_RAGE_FALLEN: u32 = 1151;

/// One faction's on-death rage spell (the dying mob's entry it may only land on, and the rage spell
/// it casts as it dies). upstream: `spell_scripts.cpp` `TribalDeath`'s two switches.
pub struct TribalDeath {
    /// The creature entry this death spell may target (0 = the unknown Riverpaw case, which never
    /// matches). upstream: the `OnCheckTarget` entry switch.
    pub target_entry: u32,
    /// The rage spell the dying creature casts. upstream: the `OnEffectExecute` spell switch.
    pub rage_spell: u32,
    /// Whether this is the Crushridge death that also roars [`SAY_RAGE_FALLEN`]. upstream:
    /// `if (spell->m_spellInfo->Id == SPELL_CRUSHRIDGE_DEATH) DoBroadcastText(...)`.
    pub roars: bool,
}

impl TribalDeath {
    /// Thistlefur death (8603 → Thistlefur Avenger 3925, rages with 8602). upstream: `case 8603`.
    #[must_use]
    pub const fn thistlefur() -> Self {
        Self {
            target_entry: 3925,
            rage_spell: 8602,
            roars: false,
        }
    }
    /// Riverpaw death (8655 → unknown entry/rage in upstream, so it never lands). upstream: `case 8655`
    /// (`entry = 0`, `spellId = 0`).
    #[must_use]
    pub const fn riverpaw() -> Self {
        Self {
            target_entry: 0,
            rage_spell: 0,
            roars: false,
        }
    }
    /// Stromgarde death (8894 → Stromgarde Vindicator 2585, rages with 8602). upstream: `case 8894`.
    #[must_use]
    pub const fn stromgarde() -> Self {
        Self {
            target_entry: 2585,
            rage_spell: 8602,
            roars: false,
        }
    }
    /// Crushridge death (9144 → Crushridge Warmonger 2287, rages with 8269 and roars). upstream:
    /// `case 9144`.
    #[must_use]
    pub const fn crushridge() -> Self {
        Self {
            target_entry: 2287,
            rage_spell: 8269,
            roars: true,
        }
    }
}

impl SpellScript for TribalDeath {
    fn check_target(&self, ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        // upstream: `OnCheckTarget` — only the faction's own fallen kin (entry 0 never matches).
        self.target_entry != 0 && ctx.unit_entry(ctx.me()) == self.target_entry
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `ctx.me()` is the dying creature (the death spell is self-cast at death).
        let target = ctx.me();
        if self.rage_spell != 0 {
            // upstream: `target->CastSpell(nullptr, spellId, …)` — its rage shout.
            ctx.creature_cast_triggered_untargeted(target, self.rage_spell);
        }
        // upstream: `if (!target->IsInCombat()) AttackStart(GetKillerGuid())` — the dying mob turns on
        // its slayer. `start_attack` no-ops when the attacker is already fighting, folding in the
        // `!IsInCombat()` gate.
        if let Some(killer) = ctx.killer() {
            ctx.start_attack(target, killer);
        }
        if self.roars {
            // upstream: `DoBroadcastText(SAY_RAGE_FALLEN, target, caster)`.
            ctx.broadcast_text_by(target, SAY_RAGE_FALLEN, Some(caster));
        }
    }
}

/// Retaliation (creature variant, 22858): the parry-counter only fires at a foe the caster is facing
/// — refused as a wrong aura-state otherwise. upstream: `spell_scripts.cpp` `RetaliationCreature`
/// (`RegisterSpellScript("spell_retaliation_creature")`).
pub struct RetaliationCreature;

/// The full front arc Retaliation requires its target to be within. upstream: `HasInArc(target)` —
/// the default `M_PI` (a 180° frontal arc).
const RETALIATION_ARC: f32 = std::f32::consts::PI;

impl SpellScript for RetaliationCreature {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: `if (!target || !caster->HasInArc(target)) return SPELL_FAILED_CASTER_AURASTATE;`.
        let target = ctx.me();
        if target.is_empty() || !ctx.has_in_arc(target, RETALIATION_ARC) {
            return Err(CastDenied::CasterAuraState);
        }
        Ok(())
    }
}

/// The crushing threat Random Aggro (22913) dumps on its unlucky pick. upstream: `spell_scripts.cpp`
/// `spell->GetCaster()->AddThreat(target, 1000000.f)`.
const RANDOM_AGGRO_THREAT: f32 = 1_000_000.0;

/// Random Aggro (22913): on cast, picks a uniform-random member of the spell's resolved target list
/// and slams a million threat onto it (forcing the caster onto that target), and additionally seats
/// each struck target on the threat list via the effect dummy.
///
/// upstream: `spell_scripts.cpp` `RandomAggro1000000` (`RegisterSpellScript("spell_random_aggro_1000000")`).
pub struct RandomAggro1000000;

impl SpellScript for RandomAggro1000000 {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `OnCast` — `std::advance(itr, urand(0, list.size() - 1))` then 1M threat.
        let targets = ctx.cast_targets();
        if targets.is_empty() {
            return;
        }
        let pick = rand::rng().random_range(0..targets.len());
        let Some(&victim) = targets.get(pick) else {
            return;
        };
        ctx.add_threat_from(caster, victim, RANDOM_AGGRO_THREAT);
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `OnEffectExecute` — `AddThreat(target)` seats the struck target (amount 0).
        let target = ctx.me();
        ctx.add_threat_from(caster, target, 0.0);
    }
}

/// How far a gathering/lockpicking cast wakes its unfriendly neighbours. upstream:
/// `spell_scripts.cpp` `AnyUnfriendlyUnitInObjectRangeCheck(spell->GetCaster(), 12.f)`.
const CALL_FOR_HELP_RANGE: f32 = 12.0;

/// Gameobject Call For Help On Usage (491/857/1804/… — the gathering, mining, herbing and lockpicking
/// spells): when the cast goes off, every unfriendly *enemy* within 12 yd of the gatherer turns and
/// attacks them — the classic "a mob aggroed while I was opening that chest". One stateless script
/// serves every bound spell.
///
/// upstream: `spell_scripts.cpp` `GameobjectCallForHelpOnUsage`
/// (`RegisterSpellScript("spell_gameobject_call_for_help_on_usage")`). The C++ runs this from
/// `OnSuccessfulStart`; the Rust [`SpellScript::on_cast`] is the equivalent cast-goes-off hook. The
/// C++ also skips `IsCritter()` units; that is subsumed here by the [`is_enemy`](ScriptCtx::is_enemy)
/// filter — a critter is never an enemy of the caster.
pub struct GameobjectCallForHelpOnUsage;

impl SpellScript for GameobjectCallForHelpOnUsage {
    fn on_cast(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: scan the unfriendly units in range, then engage the true enemies among them.
        let attackers: Vec<ObjectGuid> = ctx
            .unfriendly_units_in_range(caster, CALL_FOR_HELP_RANGE)
            .into_iter()
            .filter(|&unit| ctx.is_enemy(unit))
            .collect();
        for attacker in attackers {
            // upstream: `attacker->AI()->AttackStart(spell->GetCaster())`.
            ctx.start_attack(attacker, caster);
        }
    }
}

/// Summon-no-follow (4072/4100/10837/11802/15125/21688/22372): a summon spell whose conjured creature
/// holds its ground instead of trailing its summoner. One stateless script serves every bound spell.
///
/// upstream: `spell_scripts.cpp` `spell_effect_summon_no_follow_movement`
/// (`RegisterSpellScript("spell_effect_summon_no_follow_movement")`).
pub struct SummonNoFollowMovement;

impl SpellScript for SummonNoFollowMovement {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: `summon->AI()->SetFollowMovement(false)`.
        ctx.set_follow_movement(summon, false);
    }
}

/// Instill Lord Valthalak's Spirit (27360): the summon is registered as a tracked minion of its
/// caster, so a later event step can find it. upstream: `spell_scripts.cpp`
/// `InstillLordValthalaksSpirit` (`RegisterSpellScript("spell_instill_lord_valthalaks_spirit")`).
const SPELL_INSTILL_LORD_VALTHALAKS_SPIRIT: u32 = 27_360;

/// Instill Lord Valthalak's Spirit (27360). See [`SPELL_INSTILL_LORD_VALTHALAKS_SPIRIT`].
pub struct InstillLordValthalaksSpirit;

impl SpellScript for InstillLordValthalaksSpirit {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: `spell->GetCaster()->AddCreature(spell->m_spellInfo->Id, summon)` — track it under
        // the casting creature keyed by this spell.
        ctx.track_summon(SPELL_INSTILL_LORD_VALTHALAKS_SPIRIT, summon);
    }
}

/// Summon Water Elemental (17162): the summoned elemental (template 10955, level 1) takes its
/// summoner's level — the Crimson Conjuror's and Captain Balinda Stonehearth's elementals fight at
/// 57-61, not 1.
///
/// upstream: `spell_scripts.cpp` `SummonWaterElemental`
/// (`RegisterSpellScript("spell_summon_water_elemental")`, c0279d379).
pub struct SummonWaterElemental;

impl SpellScript for SummonWaterElemental {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: `summon->SelectLevel(spell->GetCaster()->GetLevel())`.
        let level = ctx.unit_level(caster);
        ctx.select_summon_level(summon, level);
    }
}

/// The spell-visual kit the food munch animation plays each heartbeat. upstream: `spell_scripts.cpp`
/// `SPELL_VISUAL_KIT_FOOD = 406`.
const SPELL_VISUAL_KIT_FOOD: u32 = 406;
/// The spell-visual kit the drink sip animation plays each heartbeat. upstream: `spell_scripts.cpp`
/// `SPELL_VISUAL_KIT_DRINK = 438`.
const SPELL_VISUAL_KIT_DRINK: u32 = 438;

/// Food animation (the eat auras 433/434/…): every unit heartbeat (~5 s) while the buff is up, the
/// eater plays the food munch spell-visual kit. One stateless script serves every bound food spell.
///
/// upstream: `spell_scripts.cpp` `FoodAnimation` (`RegisterSpellScript("spell_food_animation")`).
pub struct FoodAnimation;

impl AuraScript for FoodAnimation {
    fn on_heartbeat(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `aura->GetTarget()->PlaySpellVisual(SPELL_VISUAL_KIT_FOOD)`.
        ctx.play_spell_visual(ctx.me(), SPELL_VISUAL_KIT_FOOD);
    }
}

/// Drink animation (the drink auras 833/…): every unit heartbeat (~5 s) while the buff is up, the
/// drinker plays the drink sip spell-visual kit. One stateless script serves every bound drink spell.
///
/// upstream: `spell_scripts.cpp` `DrinkAnimation` (`RegisterSpellScript("spell_drink_animation")`).
pub struct DrinkAnimation;

impl AuraScript for DrinkAnimation {
    fn on_heartbeat(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `aura->GetTarget()->PlaySpellVisual(SPELL_VISUAL_KIT_DRINK)`.
        ctx.play_spell_visual(ctx.me(), SPELL_VISUAL_KIT_DRINK);
    }
}

/// Greater Invisibility Mob's spell id — the aura whose periodicity its own apply forces. upstream:
/// `spell_scripts.cpp` the bound `spell_greater_invisibility_mob` id.
const SPELL_GREATER_INVISIBILITY_MOB: u32 = 16_380;
/// How often the Greater Invisibility detection aura re-scans for a victim. upstream:
/// `spell_scripts.cpp` `aura->ForcePeriodicity(1 * IN_MILLISECONDS)`.
const GREATER_INVISIBILITY_TICK_MS: u32 = 1_000;

/// Greater Invisibility Mob (16380): an invisible creature's self-buff. On apply it forces a 1 s
/// periodicity, and at the end of each tick it sweeps its detection range for the first attackable,
/// aggro-on-sight enemy and pounces — breaking its invisibility to attack.
///
/// upstream: `spell_scripts.cpp` `GreaterInvisibilityMob`
/// (`RegisterSpellScript("spell_greater_invisibility_mob")`). The C++ additionally guards each
/// candidate with `IsWithinLOSInMap`; the engine does not model line-of-sight for this sweep, so the
/// faithful [`can_attack_on_sight`](ScriptCtx::can_attack_on_sight) predicate (faction + enemy +
/// alive + not-feigning) is the only filter applied.
pub struct GreaterInvisibilityMob;

impl AuraScript for GreaterInvisibilityMob {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
        // upstream: `if (apply) aura->ForcePeriodicity(1 * IN_MILLISECONDS)` — tick every second,
        // on the `Aura` the hook runs for.
        let me = ctx.me();
        ctx.force_aura_periodicity(
            me,
            SPELL_GREATER_INVISIBILITY_MOB,
            eff_index,
            GREATER_INVISIBILITY_TICK_MS,
        );
    }

    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: only a creature hunts (`if (!target->IsCreature()) return;`).
        let me = ctx.me();
        if !me.is_any_creature() {
            return;
        }
        // upstream: scan the detection range, attack the first attackable enemy on sight.
        let candidates = ctx.unfriendly_units_in_range(me, ctx.detection_range());
        if let Some(victim) = candidates
            .into_iter()
            .find(|&unit| ctx.can_attack_on_sight(unit))
        {
            ctx.start_attack(me, victim);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Every `spell_scripts.cpp` script with a known vanilla id whose behaviour the `ScriptCtx` /
// `AuraScript` surface expresses is now ported. No `spell_scripts.cpp` script remains held back.
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{
        GREATER_INVISIBILITY_TICK_MS, NPC_DEEPRUN_RAT, NPC_ENTHRALLED_DEEPRUN_RAT,
        SPELL_GREATER_INVISIBILITY_MOB, SPELL_MELODIOUS_RAPTURE_VISUAL, SPELL_VISUAL_KIT_DRINK,
        SPELL_VISUAL_KIT_FOOD, WONDERVOLT_TRANSFORMS,
    };

    /// The radius a Greater Invisibility sweep scans is the creature's own detection range: its
    /// template's `Detection` (18 yd when the template names none), or the range a script set on
    /// this one creature. upstream: `GreaterInvisibilityMob::OnPeriodicTickEnd` —
    /// `invisible->GetDetectionRange()`, the `m_detectionRange` that `Creature::InitEntry` seeds
    /// from `CreatureInfo::Detection` and `SetDetectionRange` overwrites.
    #[tokio::test]
    async fn a_creatures_detection_range_is_its_template_detection_or_its_override() {
        use world_core::world::testkit::ScriptHarness;
        /// A template that sees 10 yd, and one at the default.
        const NEAR_SIGHTED: u32 = 900_001;
        const ORDINARY: u32 = 900_002;
        let mut map = ScriptHarness::new().with_detection_ranges([(NEAR_SIGHTED, 10.0)]);
        let near_sighted = map.spawn_creature(NEAR_SIGHTED, |_| {});
        let ordinary = map.spawn_creature(ORDINARY, |_| {});

        assert!((map.ctx(near_sighted).detection_range() - 10.0).abs() < f32::EPSILON);
        assert!((map.ctx(ordinary).detection_range() - 18.0).abs() < f32::EPSILON);

        map.ctx(ordinary).set_detection_range(2.0);
        assert!((map.ctx(ordinary).detection_range() - 2.0).abs() < f32::EPSILON);
    }

    /// Turning in "The Dread Citadel - Naxxramas" casts Arcane Cloaking (28006) from the player at
    /// himself. Its one effect is a DUMMY naming no target mode, so it runs targetless, with no
    /// unit target — upstream's `GetUnitTarget()` is null there and its script forwarded nothing.
    /// Here the script reads the cast's explicit target, so the player gets the Naxxramas Entry
    /// Flag Trigger (29296) the script exists to cast. upstream: `spell_scripts.cpp`
    /// `ArcaneCloaking::OnEffectExecute`; see `UPSTREAM_BUGS.md` (Arcane Cloaking reads a unit
    /// target its targetless dummy never has).
    #[tokio::test]
    async fn arcane_cloaking_flags_the_player_who_turned_the_quest_in() {
        use world_core::scripts::SpellScript;
        use world_core::spells::SpellTemplate;
        use world_core::world::testkit::ScriptHarness;
        const ARCANE_CLOAKING: u32 = 28_006;
        let mut cloak = SpellTemplate::test_zeroed();
        cloak.id = ARCANE_CLOAKING;
        // `SPELL_EFFECT_DUMMY`, `TARGET_NONE` / `TARGET_NONE`, as live.
        cloak.effect = [3, 0, 0];
        let mut flag = SpellTemplate::test_zeroed();
        flag.id = super::SPELL_NAXX_ENTRY_FLAG_TRIGGER;
        // A `SPELL_AURA_DUMMY` marker on the cast's unit target (`TARGET_UNIT`), so it shows.
        flag.effect = [6, 0, 0];
        flag.apply_aura = [4, 0, 0];
        flag.implicit_target_a = [25, 0, 0];
        let mut map = ScriptHarness::new()
            .with_spells([cloak, flag])
            .with_spell_scripts([(
                ARCANE_CLOAKING,
                Box::new(super::ArcaneCloaking) as Box<dyn SpellScript>,
            )]);
        let player = map.spawn_player();

        map.ctx(player)
            .creature_cast_triggered_at_self(player, ARCANE_CLOAKING);

        assert_eq!(
            map.aura_casters(player, super::SPELL_NAXX_ENTRY_FLAG_TRIGGER),
            vec![player],
            "the player who turned the quest in carries the Naxxramas entry flag trigger"
        );
    }

    #[test]
    fn melodious_rapture_ids_match_upstream() {
        // upstream: `spell_scripts.cpp` enum — guards against a typo'd id silently changing behaviour.
        assert_eq!(SPELL_MELODIOUS_RAPTURE_VISUAL, 21_051);
        assert_eq!(NPC_DEEPRUN_RAT, 13_016);
        assert_eq!(NPC_ENTHRALLED_DEEPRUN_RAT, 13_017);
    }

    /// The flute (item 17117) is the only source of 21050, so the caster is always a player: the
    /// charm must run for it, enthralling the Deeprun rat into following the player (quest 6661).
    /// upstream: `spell_scripts.cpp` `MelodiousRapture::OnEffectExecute` — `if (!caster->IsPlayer())
    /// return;` (547c55eb9).
    #[tokio::test]
    async fn melodious_rapture_played_by_a_player_enthralls_the_rat() {
        use world_core::motion::motion_master::GeneratorKind;
        use world_core::scripts::SpellScript as _;
        use world_core::world::testkit::ScriptHarness;

        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let rat = map.spawn_creature(NPC_DEEPRUN_RAT, |_| {});
        super::MelodiousRapture.on_effect(&mut map.ctx(rat), player);
        // The entry swap lands through the off-task template load; the follow is the synchronous
        // witness that the effect body ran.
        assert_eq!(
            map.motion_kind(rat),
            Some(GeneratorKind::Follow),
            "a player's Melodious Rapture must enthrall the Deeprun rat into following the player"
        );

        // A creature caster does nothing.
        let other_rat = map.spawn_creature(NPC_DEEPRUN_RAT, |_| {});
        super::MelodiousRapture.on_effect(&mut map.ctx(other_rat), rat);
        assert_ne!(map.motion_kind(other_rat), Some(GeneratorKind::Follow));
    }

    /// Upstream c0279d379: 17162 Summon Water Elemental carries `spell_summon_water_elemental`,
    /// whose `OnSummon` re-levels the elemental (template 10955 is min=max=1) to its summoner's
    /// level — the level-58 Crimson Conjuror's elemental is level 58, not 1.
    #[tokio::test]
    async fn summon_water_elemental_raises_the_summon_to_the_casters_level() {
        use world_core::world::testkit::ScriptHarness;

        const SPELL_SUMMON_WATER_ELEMENTAL: u32 = 17_162;
        const NPC_CRIMSON_CONJUROR: u32 = 10_419;
        const NPC_SUMMONED_WATER_ELEMENTAL: u32 = 10_955;

        let registry = crate::registry();
        let mut map = ScriptHarness::new();
        let conjuror = map.spawn_creature(NPC_CRIMSON_CONJUROR, |creature| creature.level = 58);
        let elemental =
            map.spawn_creature(NPC_SUMMONED_WATER_ELEMENTAL, |creature| creature.level = 1);

        let script = registry
            .spell_script(SPELL_SUMMON_WATER_ELEMENTAL)
            .expect("17162 carries spell_summon_water_elemental");
        script.on_summon(&mut map.ctx(conjuror), conjuror, elemental);

        assert_eq!(
            map.creature(elemental).map(|creature| creature.level),
            Some(58),
            "the summoned Water Elemental must take its level-58 summoner's level"
        );
    }

    #[test]
    fn wondervolt_rolls_the_four_costume_transforms() {
        // upstream: `spell_scripts.cpp` `uint32 spells[4] = {26272, 26157, 26273, 26274}`.
        assert_eq!(WONDERVOLT_TRANSFORMS, [26_272, 26_157, 26_273, 26_274]);
    }

    #[test]
    fn tribal_death_variants_key_their_entries_and_rage_spells() {
        // upstream: `TribalDeath`'s two switches (8603→3925/8602, 8894→2585/8602, 9144→2287/8269).
        let thistlefur = super::TribalDeath::thistlefur();
        assert_eq!(
            (thistlefur.target_entry, thistlefur.rage_spell),
            (3925, 8602)
        );
        let stromgarde = super::TribalDeath::stromgarde();
        assert_eq!(
            (stromgarde.target_entry, stromgarde.rage_spell),
            (2585, 8602)
        );
        let crushridge = super::TribalDeath::crushridge();
        assert_eq!(
            (crushridge.target_entry, crushridge.rage_spell),
            (2287, 8269)
        );
        assert!(crushridge.roars);
        // upstream: the Riverpaw case is `entry = 0` / `spellId = 0` — it never lands and never rages.
        let riverpaw = super::TribalDeath::riverpaw();
        assert_eq!((riverpaw.target_entry, riverpaw.rage_spell), (0, 0));
        assert!(!riverpaw.roars);
    }

    #[test]
    fn random_aggro_uses_a_million_threat() {
        // upstream: `AddThreat(target, 1000000.f)`.
        assert!((super::RANDOM_AGGRO_THREAT - 1_000_000.0).abs() < f32::EPSILON);
    }

    #[test]
    fn retaliation_requires_a_frontal_arc() {
        // upstream: the default `HasInArc(target)` — a 180° (M_PI) frontal arc.
        assert!((super::RETALIATION_ARC - std::f32::consts::PI).abs() < f32::EPSILON);
    }

    #[test]
    fn food_and_drink_visual_kits_match_upstream() {
        // upstream: `SPELL_VISUAL_KIT_FOOD = 406`, `SPELL_VISUAL_KIT_DRINK = 438`.
        assert_eq!(SPELL_VISUAL_KIT_FOOD, 406);
        assert_eq!(SPELL_VISUAL_KIT_DRINK, 438);
    }

    #[test]
    fn stoned_removal_recast_and_flag_bundle_match_upstream() {
        // upstream: spell_scripts.cpp Stoned (10255 recasts 10254 on removal) + SpellEffects.cpp
        // case 10254 clearing IMMUNE_TO_PLAYER (0x100) | IMMUNE_TO_NPC (0x200) |
        // UNINTERACTIBLE (0x2000000) + the root.
        assert_eq!(super::SPELL_STONED, 10_255);
        assert_eq!(super::SPELL_STONED_REMOVE, 10_254);
        assert_eq!(
            super::UNIT_FLAG_IMMUNE_TO_PLAYER
                | super::UNIT_FLAG_IMMUNE_TO_NPC
                | super::UNIT_FLAG_UNINTERACTIBLE,
            0x0200_0300
        );
        assert_eq!(super::UNIT_FLAG_DISABLE_MOVE, 0x4);
    }

    #[test]
    fn greater_invisibility_ticks_every_second() {
        // upstream: `aura->ForcePeriodicity(1 * IN_MILLISECONDS)` on the 16380 self-buff.
        assert_eq!(SPELL_GREATER_INVISIBILITY_MOB, 16_380);
        assert_eq!(GREATER_INVISIBILITY_TICK_MS, 1_000);
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// An enthralled Deeprun Rat's rapture visual is an untriggered cast.
    /// upstream: `spell_scripts.cpp` `MelodiousRapture::OnEffectExecute`
    /// (`target->CastSpell(nullptr, SPELL_MELODIOUS_RAPTURE_VISUAL, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn the_rapture_visual_is_untriggered() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_MELODIOUS_RAPTURE_VISUAL)]);
        let player = map.spawn_player();
        let rat = map.spawn_creature(NPC_DEEPRUN_RAT, |_| {});
        let _ = map.sent_opcodes(player);

        MelodiousRapture.on_effect(&mut map.ctx(rat), player);

        assert!(announced(&mut map, player));
    }
}
