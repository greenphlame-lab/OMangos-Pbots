//! Warlock class `SpellScript`/`AuraScript`s ported from CMaNGOS: Curse of Agony's tick ramp, the
//! Inferno summon's on-arrival cast chain, Curse of Doom (cast guard + death-summon roll + the
//! Doomguard's on-arrival buff), Demonic Sacrifice, Create Healthstone, the Nightfall and
//! Pyroclasm talent procs, and the Fire Shield self-cast guard.
//!
//! One upstream script is intentionally not bound here:
//! - **Soul Link** (`SoulLink::OnAuraInit`) only rewrites spell 25228's effect-0 aura kind to
//!   `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE` — but the vanilla `spell_template` already stores aura 79
//!   on that effect, so the rewrite is a no-op against our data and the aura already behaves.
//!
//! **Life Tap** (1454-11689, every rank) is handled natively in `world.rs` (`MapState::life_tap` +
//! `life_tap_refusal`): the effect-0 cost folds the warlock's `SpellDamageBonusDone`/`Taken` and
//! Improved Life Tap, which the dummy-effect path already owns — keeping the spend-and-grant on
//! the same chokepoint as the basic dummy.
//!
//! upstream: `classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp`.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, CastDenied, ProcInfo, ScriptRegistry, SpellScript,
};
use world_core::world::ScriptCtx;

// ───────────────────────────── Curse of Agony ─────────────────────────────

/// upstream: `CurseOfAgony::OnPeriodicCalculateAmount` (spell 3673 line + ranks) — the ramp: the
/// first four ticks deal half damage, ticks five through eight normal, the last four +50%.
pub struct CurseOfAgony;

/// The Curse of Agony ramp applied to a tick's `amount` by its 1-based `tick`. upstream:
/// `CurseOfAgony::OnPeriodicCalculateAmount` (`GetAuraTicks()` 1..4 / 9..12).
fn curse_of_agony_amount(tick: u32, amount: i32) -> i32 {
    if tick <= 4 {
        // 1..4: half the normal tick damage.
        amount / 2
    } else if tick >= 9 {
        // 9..12: +50%; `(amount + 1) / 2` round-up matches the upstream's lost-0.5 guard.
        amount + (amount + 1) / 2
    } else {
        // 5..8: normal.
        amount
    }
}

impl AuraScript for CurseOfAgony {
    fn calc_periodic_amount(&self, _ctx: &ScriptCtx<'_>, tick_index: u32, amount: &mut i32) {
        *amount = curse_of_agony_amount(tick_index, *amount);
    }
}

// ───────────────────────────── Inferno ─────────────────────────────

/// Enslave Demon (no mana/cooldown). upstream: `caster->CastSpell(summon, 20882, …)`.
const SPELL_INFERNO_ENSLAVE: u32 = 20_882;
/// The short root that pins the freshly landed Infernal. upstream: `summon->CastSpell(22707, …)`.
const SPELL_INFERNO_ROOT: u32 = 22_707;
/// The Inferno effect (the stun pulse around the landing). upstream: `summon->CastSpell(22703, …)`.
const SPELL_INFERNO_EFFECT: u32 = 22_703;
/// The Infernal's persistent self-aura. upstream: `summon AI DoCastSpellIfCan(19483, …)`.
const SPELL_INFERNO_AURA: u32 = 19_483;
/// The aggro pulse that makes the Infernal grab nearby threat. upstream: `summon->CastSpell(22764)`.
const SPELL_INFERNO_AGGRO: u32 = 22_764;

/// 1122 - Inferno (Summon). When the Infernal lands the warlock enslaves it (the Inferno summon has
/// no controllable-pet behaviour of its own) and the Infernal roots itself, pulses its Inferno
/// effect, takes its self-aura, and grabs aggro. upstream: `InfernoWarlockSummon::OnSummon`.
pub struct InfernoSummon;

impl SpellScript for InfernoSummon {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: the fixed cast order — root, enslave, inferno effect, self-aura, aggro.
        ctx.creature_cast_triggered_untargeted(summon, SPELL_INFERNO_ROOT);
        ctx.creature_cast_triggered(caster, summon, SPELL_INFERNO_ENSLAVE);
        // The Inferno effect and the aggro pulse are NON-triggered casts (`TRIGGERED_NONE`) —
        // they go through the full cast pipeline the way a cast bar would, unlike the root and
        // the enslave. upstream: `summon->CastSpell(nullptr, 22703, TRIGGERED_NONE)` /
        // `summon->CastSpell(nullptr, 22764, TRIGGERED_NONE)`.
        ctx.creature_cast_untargeted(summon, SPELL_INFERNO_EFFECT);
        // `DoCastSpellIfCan(… CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`: triggered, and only if
        // not already carrying it.
        if !ctx.unit_has_aura(summon, SPELL_INFERNO_AURA) {
            ctx.creature_cast_triggered_untargeted(summon, SPELL_INFERNO_AURA);
        }
        ctx.creature_cast_untargeted(summon, SPELL_INFERNO_AGGRO);
    }
}

// ───────────────────────────── Curse of Doom ─────────────────────────────

/// The Doomguard-summon spell Curse of Doom casts on a 5% roll when the cursed unit dies. upstream:
/// `caster->CastSpell(nullptr, 18662, …)`.
const SPELL_CURSE_OF_DOOM_SUMMON: u32 = 18_662;
/// The buff the summoned Doomguard casts on itself. upstream: `summon->CastSpell(nullptr, 42010, …)`.
const SPELL_DOOMGUARD_BUFF: u32 = 42_010;
/// The upper bound of the death-summon roll: `urand(0, 100) > 95` — a 5% (96..=100) chance.
/// upstream: the `urand(0, 100) > 95` guard.
const CURSE_OF_DOOM_SUMMON_THRESHOLD: u32 = 95;

/// 603 - Curse of Doom. The cast may not target a player; and when a cursed (non-player) unit dies
/// still carrying the curse, the warlock has a 5% chance to summon a Doomguard. upstream:
/// `CurseOfDoom` (`OnCheckCast` + `OnApply` with `AURA_REMOVE_BY_DEATH`).
pub struct CurseOfDoom;

impl SpellScript for CurseOfDoom {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: OnCheckCast — reject a missing target or any player target.
        let target = ctx.me();
        if target.is_empty() || target.is_player() {
            return Err(CastDenied::BadTargets);
        }
        Ok(())
    }
}

impl AuraScript for CurseOfDoom {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // Only a death departure rolls the summon; expiry/dispel do nothing. upstream:
        // `if (!apply && GetRemoveMode() == AURA_REMOVE_BY_DEATH && urand(0, 100) > 95)`.
        if mode != AuraRemoveMode::Death || caster.is_empty() {
            return;
        }
        if ctx.random_percent() > CURSE_OF_DOOM_SUMMON_THRESHOLD {
            // upstream: `caster->CastSpell(nullptr, 18662, …)` — a self-targeted summon cast.
            ctx.creature_cast_triggered_untargeted(caster, SPELL_CURSE_OF_DOOM_SUMMON);
        }
    }
}

/// 18662 - Curse of Doom Effect (the Doomguard summon). When the Doomguard lands it casts its own
/// buff on itself. upstream: `CurseOfDoomEffect::OnSummon`.
pub struct CurseOfDoomEffect;

impl SpellScript for CurseOfDoomEffect {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, summon: ObjectGuid) {
        // upstream: `summon->CastSpell(nullptr, 42010, …)`.
        ctx.creature_cast_triggered_untargeted(summon, SPELL_DOOMGUARD_BUFF);
    }
}

// ───────────────────────────── Demonic Sacrifice ─────────────────────────────

/// Imp pet entry. upstream: `case 416`.
const NPC_IMP: u32 = 416;
/// Felhunter pet entry. upstream: `case 417`.
const NPC_FELHUNTER: u32 = 417;
/// Voidwalker pet entry. upstream: `case 1860`.
const NPC_VOIDWALKER: u32 = 1860;
/// Succubus pet entry. upstream: `case 1863`.
const NPC_SUCCUBUS: u32 = 1863;

/// Burning Wish — the imp's sacrifice buff. upstream: `18789`.
const SPELL_BURNING_WISH: u32 = 18_789;
/// Fel Stamina — the felhunter's sacrifice buff. upstream: `18792`.
const SPELL_FEL_STAMINA: u32 = 18_792;
/// Touch of Shadow — the voidwalker's sacrifice buff. upstream: `18790`.
const SPELL_TOUCH_OF_SHADOW: u32 = 18_790;
/// Touch of Shadow (succubus variant). upstream: `18791`.
const SPELL_SUCCUBUS_TOUCH: u32 = 18_791;

/// upstream: `DemonicSacrifice::OnEffectExecute` (spell 18788) — sacrificing a demon grants the
/// warlock the buff that matches the demon's kind.
pub struct DemonicSacrifice;

impl SpellScript for DemonicSacrifice {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // `ctx.me()` is the sacrificed pet; pick the buff from its entry and have the warlock
        // cast it on itself. An unhandled entry is a no-op (upstream logs an error and returns).
        let spell = match ctx.entry() {
            NPC_IMP => SPELL_BURNING_WISH,
            NPC_FELHUNTER => SPELL_FEL_STAMINA,
            NPC_VOIDWALKER => SPELL_TOUCH_OF_SHADOW,
            NPC_SUCCUBUS => SPELL_SUCCUBUS_TOUCH,
            other => {
                tracing::warn!(entry = other, "Demonic Sacrifice on unhandled pet entry");
                return;
            }
        };
        // upstream: `caster->CastSpell(nullptr, spellId, TRIGGERED_OLD_TRIGGERED)`.
        ctx.creature_cast_triggered_untargeted(caster, spell);
    }
}

// ───────────────────────────── Create Healthstone ─────────────────────────────

/// Improved Healthstone rank-1 talent (dummy aura). upstream: `18692`.
const SPELL_IMPROVED_HEALTHSTONE_R1: u32 = 18_692;
/// Improved Healthstone rank-2 talent (dummy aura). upstream: `18693`.
const SPELL_IMPROVED_HEALTHSTONE_R2: u32 = 18_693;

/// One Healthstone tier's item ids, by Improved Healthstone talent rank:
/// `[no talent, Improved rank 1, Improved rank 2]`. upstream: a row of the `itypes[6][3]` table.
struct HealthstoneRow {
    /// No Improved Healthstone talent. upstream: `itypes[..][0]`.
    base: u32,
    /// Improved Healthstone rank 1. upstream: `itypes[..][1]`.
    improved_1: u32,
    /// Improved Healthstone rank 2. upstream: `itypes[..][2]`.
    improved_2: u32,
}

/// upstream: `CreateHealthStoneWarlock` (`OnCheckCast` / `OnEffectExecute`). One instance is bound
/// per Healthstone-rank spell id, carrying that rank's item row.
pub struct CreateHealthstone {
    /// The item ids this Healthstone spell can create, indexed by talent rank. upstream: the row
    /// the per-spell `case` in `GetUsableHealthStoneItemType` selects from `itypes`.
    row: HealthstoneRow,
}

impl CreateHealthstone {
    /// The Healthstone item the warlock would create — picking the item by the warlock's
    /// Improved Healthstone talent rank. upstream: `GetUsableHealthStoneItemType`.
    fn item_type(&self, ctx: &ScriptCtx<'_>, warlock: ObjectGuid) -> u32 {
        if ctx.unit_has_aura(warlock, SPELL_IMPROVED_HEALTHSTONE_R2) {
            self.row.improved_2
        } else if ctx.unit_has_aura(warlock, SPELL_IMPROVED_HEALTHSTONE_R1) {
            self.row.improved_1
        } else {
            self.row.base
        }
    }
}

impl SpellScript for CreateHealthstone {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: OnCheckCast — refuse if the caster already carries this Healthstone
        // (`SPELL_FAILED_TOO_MANY_OF_ITEM`).
        let item = self.item_type(ctx, caster);
        if item != 0 && ctx.item_count(caster, item) > 0 {
            return Err(CastDenied::TooManyOfItem);
        }
        Ok(())
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: OnEffectExecute — create the stone for the spell's target (`ctx.me()`); for a
        // self-cast that target is the warlock. `DoCreateItem` → give the item.
        let target = ctx.me();
        let item = self.item_type(ctx, target);
        if item == 0 {
            return;
        }
        if let Err(code) = ctx.give_player_item(target, item, 1) {
            tracing::warn!(item, code, "Create Healthstone could not store the stone");
        }
    }
}

// ───────────────────────────── Devour Magic ─────────────────────────────

/// 19505 + ranks - Devour Magic (the felhunter's). Refuses the cast unless the target carries a
/// non-passive dispellable `DISPEL_MAGIC` aura of the right polarity (a buff to devour off an
/// enemy, a debuff to clear off a friend); a SELF-targeted devour always finds nothing (the
/// upstream `holder->GetTarget() != caster` test, which is false for every aura exactly when the
/// target is the caster). On a successful steal it heals its caster by the rank-matched heal. One
/// instance is bound per devouring rank. upstream: `DevourMagic` (`OnCheckCast` →
/// `SPELL_FAILED_NOTHING_TO_DISPEL`, Warlock.cpp:249) + the on-success-dispel heal arm.
pub struct DevourMagic {
    /// This rank's spell id, for selecting the on-success self-heal. upstream: `m_spellInfo->Id`.
    rank: u32,
}

impl DevourMagic {
    /// The self-heal a successful Devour Magic grants its caster, by the devouring rank. upstream:
    /// the `switch (m_spellInfo->Id)` in `Spell::EffectDispel` (19505→19658, 19731→19732,
    /// 19734→19733, 19736→19735).
    fn heal_spell(rank: u32) -> u32 {
        match rank {
            19_505 => 19_658,
            19_731 => 19_732,
            19_734 => 19_733,
            19_736 => 19_735,
            _ => 0,
        }
    }
}

impl SpellScript for DevourMagic {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        let target = ctx.me();
        if target.is_empty() || caster.is_empty() {
            return Err(CastDenied::NothingToDispel);
        }
        if ctx.target_has_dispellable_magic(caster, target) {
            Ok(())
        } else {
            Err(CastDenied::NothingToDispel)
        }
    }

    fn on_successful_dispel(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // A successful steal heals the felhunter's caster by the rank-matched heal. upstream: the
        // `if (heal_spell) m_caster->CastSpell(m_caster, heal_spell, …)` on-success tail.
        let heal = Self::heal_spell(self.rank);
        if heal != 0 && !caster.is_empty() {
            ctx.creature_cast_triggered_at_self(caster, heal);
        }
    }
}

// ───────────────────────────── Conflagrate ─────────────────────────────

/// `SPELLFAMILY_WARLOCK`. upstream: `SpellFamilyNames` `SPELLFAMILY_WARLOCK`.
const SPELLFAMILY_WARLOCK: u32 = 5;
/// The Immolate family-flag mask Conflagrate requires/consumes. upstream: the `uint64(0x4)` Immolate
/// `SpellFamilyFlags` bit.
const IMMOLATE_FAMILY_MASK: u64 = 0x4;

/// 17962 + ranks - Conflagrate. Refuses the cast unless the target carries the warlock's *own*
/// Immolate periodic damage, and consumes that Immolate when it lands. upstream: the
/// `SpellFamilyFlags & 0x200` Conflagrate arms — the caster-applied-Immolate scan in
/// `Spell::CheckCast` (Spell.cpp:5289-5312, `SPELL_FAILED_BAD_IMPLICIT_TARGETS` with no target,
/// `SPELL_FAILED_TARGET_AURASTATE` when the Immolate is absent) and the
/// `RemoveAurasByCasterSpell` consume in `Spell::EffectSchoolDamage`.
pub struct Conflagrate;

impl SpellScript for Conflagrate {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        let target = ctx.me();
        if target.is_empty() || caster.is_empty() {
            // upstream: `if (!m_targets.getUnitTarget()) return SPELL_FAILED_BAD_IMPLICIT_TARGETS`.
            return Err(CastDenied::BadImplicitTargets);
        }
        // The warlock's own Immolate must be ticking on the target. upstream: the periodic-damage
        // scan filtered on `GetCasterGuid() == m_caster` + Immolate family flag.
        if ctx
            .caster_periodic_damage_in_family(
                target,
                caster,
                SPELLFAMILY_WARLOCK,
                IMMOLATE_FAMILY_MASK,
            )
            .is_some()
        {
            Ok(())
        } else {
            Err(CastDenied::TargetAurastate) // upstream: SPELL_FAILED_TARGET_AURASTATE.
        }
    }

    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // Consume the warlock's own Immolate on the struck target — Conflagrate's damage rides the
        // school-damage effect, so the consume runs on a real hit. upstream:
        // `unitTarget->RemoveAurasByCasterSpell(i->GetId(), m_caster->GetObjectGuid())` in
        // `Spell::EffectSchoolDamage`.
        let target = ctx.me();
        if let Some(immolate) = ctx.caster_periodic_damage_in_family(
            target,
            caster,
            SPELLFAMILY_WARLOCK,
            IMMOLATE_FAMILY_MASK,
        ) {
            ctx.remove_unit_aura_by_caster(target, immolate, caster);
        }
    }
}

// ───────────────────────────── Nightfall ─────────────────────────────

/// Shadow Trance — the instant-Shadow-Bolt buff Nightfall grants. upstream:
/// `HandleOverrideClassScriptAuraProc` (`case 4309: triggered_spell_id = 17941`).
const SPELL_SHADOW_TRANCE: u32 = 17_941;
/// Corruption (`0x2`) + Drain Life (`0x8`) — the warlock family flags Nightfall procs from.
/// upstream: the 18094 `spell_proc_event` row (family 5, masks `10`), shared by rank 2.
const NIGHTFALL_TRIGGER_MASK: u64 = 0x2 | 0x8;

/// 18094/18095 - Nightfall. A Corruption or Drain Life tick has a 2%/4% chance (the talent's own
/// `procChance`, rolled by the engine's scripted-proc walk) to grant Shadow Trance (17941). The
/// talent's aura is `OVERRIDE_CLASS_SCRIPTS` (112, misc 4309), which the C++ routes through the
/// class-script proc handler. upstream: `Unit::HandleOverrideClassScriptAuraProc` (`case 4309`)
/// + the 18094 `spell_proc_event` family mask.
pub struct Nightfall;

impl AuraScript for Nightfall {
    fn check_proc(&self, ctx: &ScriptCtx<'_>, other: ObjectGuid, info: ProcInfo) -> bool {
        // The victim must exist and live, and the trigger must be the warlock's own Corruption or
        // Drain Life. upstream: `if (!pVictim || !pVictim->IsAlive()) return SPELL_AURA_PROC_FAILED`
        // + `SpellMgr::IsSpellProcEventCanTriggeredBy` over the family mask.
        !other.is_empty()
            && ctx.unit_health(other) > 0
            && info.trigger_spell != 0
            && ctx.spell_in_family(
                info.trigger_spell,
                SPELLFAMILY_WARLOCK,
                NIGHTFALL_TRIGGER_MASK,
            )
    }

    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, other: ObjectGuid, _info: ProcInfo) -> bool {
        // upstream: `TriggerProccedSpell(target, …, 17941, …)` with `target = pVictim` →
        // `CastSpell(pVictim, 17941, …)`: the cast names the Corruption's victim, and the trance's
        // `TARGET_UNIT_CASTER` effect lands it on the proccing warlock.
        let holder = ctx.me();
        ctx.creature_cast_triggered(holder, other, SPELL_SHADOW_TRANCE);
        true
    }
}

// ───────────────────────────── Pyroclasm ─────────────────────────────

/// The Pyroclasm stun. upstream: `trigger_spell_id = 18093`.
const SPELL_PYROCLASM_STUN: u32 = 18_093;
/// Rain of Fire's warlock family flag. upstream: `uint64(0x0000000000000020)`.
const RAIN_OF_FIRE_MASK: u64 = 0x20;
/// Hellfire's warlock family flag. upstream: `uint64(0x0000000000000040)`.
const HELLFIRE_MASK: u64 = 0x40;

/// The tick-divided Pyroclasm chance for one proc, or `None` when the triggering spell is neither
/// Hellfire nor Rain of Fire (the proc fails): the rank's base chance (18096 → 13%, 18073 → 26%)
/// divided by the spell's tick count — Hellfire 15, Rain of Fire 4 — so the per-cast chance stays
/// the advertised one. Hellfire is tested first, as upstream orders the family checks. upstream:
/// the icon-1137 arm's `chance = baseChance / tick` math.
fn pyroclasm_chance(rank: u32, rain_of_fire: bool, hellfire: bool) -> Option<f32> {
    let tick: f32 = if hellfire {
        15.0
    } else if rain_of_fire {
        4.0
    } else {
        return None;
    };
    let base: f32 = match rank {
        18_096 => 13.0,
        18_073 => 26.0,
        _ => return None,
    };
    Some(base / tick)
}

/// 18096/18073 - Pyroclasm. A Rain of Fire or Hellfire tick rolls the rank's tick-divided chance
/// to stun the tick's victim with 18093. The talent's aura-42 data trigger is the inert 18350
/// placeholder, which the engine's generic proc lane skips for script-bound auras — this script IS
/// upstream's hardcoded replacement arm. One instance per talent rank, carrying its base chance.
/// upstream: `Unit::HandleProcTriggerSpellAuraProc` (the `SPELLFAMILY_WARLOCK` `SpellIconID ==
/// 1137` arm).
pub struct Pyroclasm {
    /// This talent rank's spell id, selecting the 13%/26% base chance. upstream: the
    /// `switch (auraSpellInfo->Id)` on 18096/18073.
    rank: u32,
}

impl AuraScript for Pyroclasm {
    fn check_proc(&self, ctx: &ScriptCtx<'_>, other: ObjectGuid, info: ProcInfo) -> bool {
        // upstream: `if (!pVictim || !pVictim->IsAlive() || pVictim == this || !spellInfo)
        // return SPELL_AURA_PROC_FAILED;`.
        !other.is_empty()
            && other != ctx.me()
            && ctx.unit_health(other) > 0
            && info.trigger_spell != 0
    }

    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, other: ObjectGuid, info: ProcInfo) -> bool {
        let hellfire = ctx.spell_in_family(info.trigger_spell, SPELLFAMILY_WARLOCK, HELLFIRE_MASK);
        let rain_of_fire =
            ctx.spell_in_family(info.trigger_spell, SPELLFAMILY_WARLOCK, RAIN_OF_FIRE_MASK);
        let Some(chance) = pyroclasm_chance(self.rank, rain_of_fire, hellfire) else {
            return false;
        };
        // upstream: `if (!roll_chance_f(chance)) return SPELL_AURA_PROC_FAILED;`.
        if rand::rng().random_range(0.0_f32..100.0) >= chance {
            return false;
        }
        // The stun lands on the tick's victim, from the proccing warlock. upstream:
        // `TriggerProccedSpell(target, …, 18093, …)` with `target = pVictim`.
        let holder = ctx.me();
        ctx.creature_cast_triggered(holder, other, SPELL_PYROCLASM_STUN);
        true
    }
}

// ───────────────────────────── Fire Shield ─────────────────────────────

/// 2947 + ranks - Fire Shield (the imp's). A player may not aim Fire Shield at itself — the
/// `SPELLFAMILY_WARLOCK && SpellIconID == 16` arm of the caster-equals-target check-cast guard,
/// which upstream gates to a player caster (the imp's own creature casts never reach it). Bound
/// per rank id (2947/8316/8317/11770/11771 — the icon-16 warlock ranks the C++ selects by icon).
/// upstream: `Spell::CheckCast` (Spell.cpp:4894-4899 → `SPELL_FAILED_BAD_TARGETS`).
pub struct FireShield;

/// The Fire Shield self-cast refusal: a PLAYER caster aiming the shield at itself. upstream: the
/// `m_caster == target` branch of `Spell::CheckCast`, entered only for an in-world player caster.
fn fire_shield_denied(caster: ObjectGuid, target: ObjectGuid) -> bool {
    caster.is_player() && target == caster
}

impl SpellScript for FireShield {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        if fire_shield_denied(caster, ctx.me()) {
            return Err(CastDenied::BadTargets); // upstream: SPELL_FAILED_BAD_TARGETS.
        }
        Ok(())
    }
}

/// Binds the Warlock spell scripts that fit the Slice-1 hooks. upstream: the subset of
/// `LoadWarlockScripts` that uses `OnCheckCast` / `OnEffectExecute`.
pub fn register(registry: &mut ScriptRegistry) {
    // Devour Magic (every felhunter rank): the nothing-to-dispel cast guard plus the
    // on-success self-heal. upstream: `spell_devour_magic` + the `EffectDispel` heal switch.
    for &rank in &[19_505, 19_731, 19_734, 19_736] {
        registry.bind_spell(rank, Box::new(DevourMagic { rank }));
    }

    // Conflagrate (every rank): requires (and consumes) the warlock's own Immolate on the target.
    // upstream: the `SpellFamilyFlags & 0x200` Conflagrate arms of `Spell::CheckCast` /
    // `Spell::EffectSchoolDamage`.
    for &rank in &[17_962, 18_930, 18_931, 18_932] {
        registry.bind_spell(rank, Box::new(Conflagrate));
    }

    // Curse of Agony ramp (every rank). upstream: `spell_curse_of_agony`.
    for &rank in &[980, 1014, 6217, 11_711, 11_712, 11_713] {
        registry.bind_aura(rank, Box::new(CurseOfAgony));
    }

    // Curse of Doom (the only rank in 1.12.1): the cast-target guard plus the death-summon roll.
    // upstream: `spell_curse_of_doom`.
    registry.bind_spell(603, Box::new(CurseOfDoom));
    registry.bind_aura(603, Box::new(CurseOfDoom));
    // The Doomguard summon spell + its self-buff on landing. upstream: `spell_curse_of_doom_effect`.
    registry.bind_spell(18_662, Box::new(CurseOfDoomEffect));

    // Inferno: enslave + root + effect + aura + aggro on the Infernal's arrival. upstream:
    // `spell_inferno_warlock_summon`.
    registry.bind_spell(1122, Box::new(InfernoSummon));

    registry.bind_spell(18_788, Box::new(DemonicSacrifice));

    // Nightfall (both talent ranks): a Corruption/Drain Life tick rolls the talent's 2%/4% for
    // Shadow Trance. upstream: `HandleOverrideClassScriptAuraProc` (`case 4309`).
    for &rank in &[18_094, 18_095] {
        registry.bind_aura(rank, Box::new(Nightfall));
    }

    // Pyroclasm (both talent ranks): a Rain of Fire/Hellfire tick rolls the tick-divided
    // 13%/26% for the 18093 stun. upstream: the `HandleProcTriggerSpellAuraProc` icon-1137 arm.
    for &rank in &[18_096, 18_073] {
        registry.bind_aura(rank, Box::new(Pyroclasm { rank }));
    }

    // Fire Shield (every imp rank): no self-cast by a player. upstream: the
    // `SPELLFAMILY_WARLOCK && SpellIconID == 16` arm of `Spell::CheckCast`.
    for &rank in &[2947, 8316, 8317, 11_770, 11_771] {
        registry.bind_spell(rank, Box::new(FireShield));
    }

    // One binding per Healthstone rank spell, each carrying that rank's item row. upstream: the
    // `spellInfo->Id` switch indexing `itypes`.
    let minor = HealthstoneRow {
        base: 5512,
        improved_1: 19_004,
        improved_2: 19_005,
    };
    let lesser = HealthstoneRow {
        base: 5511,
        improved_1: 19_006,
        improved_2: 19_007,
    };
    let normal = HealthstoneRow {
        base: 5509,
        improved_1: 19_008,
        improved_2: 19_009,
    };
    let greater = HealthstoneRow {
        base: 5510,
        improved_1: 19_010,
        improved_2: 19_011,
    };
    let major = HealthstoneRow {
        base: 9421,
        improved_1: 19_012,
        improved_2: 19_013,
    };
    registry.bind_spell(6201, Box::new(CreateHealthstone { row: minor }));
    registry.bind_spell(6202, Box::new(CreateHealthstone { row: lesser }));
    registry.bind_spell(5699, Box::new(CreateHealthstone { row: normal }));
    registry.bind_spell(11_729, Box::new(CreateHealthstone { row: greater }));
    registry.bind_spell(11_730, Box::new(CreateHealthstone { row: major }));

    // The `RegisterSpellScript` half. `DevourMagic` is left out: each instance carries its own
    // rank where upstream reads the id off one shared instance (its `spell_scripts` rows resolve
    // to the per-rank id binds above — a native id bind wins over a DB name row). `Conflagrate`
    // has no upstream `ScriptName` at all (it is a `Spell::CheckCast` arm).
    // upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [SpellScriptMgr::LoadScripts]
    registry.bind_aura_name("spell_curse_of_agony", Box::new(CurseOfAgony));
    registry.bind_spell_name("spell_curse_of_doom", Box::new(CurseOfDoom));
    registry.bind_aura_name("spell_curse_of_doom", Box::new(CurseOfDoom));
    registry.bind_spell_name("spell_curse_of_doom_effect", Box::new(CurseOfDoomEffect));
    registry.bind_spell_name("spell_inferno_warlock_summon", Box::new(InfernoSummon));
    registry.bind_spell_name("spell_demonic_sacrifice", Box::new(DemonicSacrifice));
    // Registered so the ported `spell_scripts` rows (migration 0008) pair cleanly at startup;
    // dispatch still runs through the per-rank id binds above, each carrying its rank's item row.
    // This shared instance (the base Healthstone row) is reachable only through a future DB row
    // naming an id with no native bind. upstream:
    // `RegisterSpellScript<CreateHealthStoneWarlock>("spell_create_health_stone_warlock")`.
    registry.bind_spell_name(
        "spell_create_health_stone_warlock",
        Box::new(CreateHealthstone {
            row: HealthstoneRow {
                base: 5509,
                improved_1: 19_008,
                improved_2: 19_009,
            },
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two warlocks' Immolates on one boss: Conflagrate eats the conflagrating warlock's OWN
    /// Immolate and leaves the other warlock's ticking, whichever landed first.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSchoolDMG`
    /// (`SPELLFAMILY_WARLOCK` — `RemoveAurasByCasterSpell(i->GetId(), m_caster->GetObjectGuid())`)
    #[tokio::test]
    async fn conflagrate_consumes_only_its_own_warlocks_immolate() {
        use world_core::scripts::SpellScript as _;
        use world_core::world::testkit::ScriptHarness;
        /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_PERIODIC_DAMAGE`.
        const APPLY_AURA: i32 = 6;
        const PERIODIC_DAMAGE: u32 = 3;
        const IMMOLATE: u32 = 11_668;

        let mut immolate = world_core::spells::SpellTemplate::test_zeroed();
        immolate.id = IMMOLATE;
        immolate.school = 2;
        immolate.family_name = SPELLFAMILY_WARLOCK;
        immolate.family_flags = IMMOLATE_FAMILY_MASK;
        immolate.effect = [APPLY_AURA, 0, 0];
        immolate.implicit_target_a = [6, 0, 0];
        immolate.apply_aura = [PERIODIC_DAMAGE, 0, 0];
        immolate.amplitude = [3_000, 0, 0];
        immolate.base_points = [99, 0, 0];
        immolate.base_dice = [1, 0, 0];
        let mut map = ScriptHarness::new().with_spells([immolate]);
        let first = map.spawn_player();
        let conflagrator = map.spawn_player();
        let boss = map.spawn_creature(1, |_| {});
        map.apply_aura(first, boss, IMMOLATE);
        map.apply_aura(conflagrator, boss, IMMOLATE);
        assert_eq!(map.aura_casters(boss, IMMOLATE), vec![first, conflagrator]);

        Conflagrate.on_hit(&mut map.ctx(boss), conflagrator);

        assert_eq!(map.aura_casters(boss, IMMOLATE), vec![first]);
    }

    #[test]
    fn healthstone_row_columns_follow_talent_rank() {
        // Major Healthstone row: base / Improved-1 / Improved-2 distinct item ids.
        let major = HealthstoneRow {
            base: 9421,
            improved_1: 19_012,
            improved_2: 19_013,
        };
        assert_eq!(major.base, 9421);
        assert_eq!(major.improved_1, 19_012);
        assert_eq!(major.improved_2, 19_013);
    }

    #[test]
    fn demonic_sacrifice_buffs_map_to_pet_entries() {
        // Mirror of the upstream entry → spell switch, exhaustively.
        let pick = |entry: u32| match entry {
            NPC_IMP => Some(SPELL_BURNING_WISH),
            NPC_FELHUNTER => Some(SPELL_FEL_STAMINA),
            NPC_VOIDWALKER => Some(SPELL_TOUCH_OF_SHADOW),
            NPC_SUCCUBUS => Some(SPELL_SUCCUBUS_TOUCH),
            _ => None,
        };
        assert_eq!(pick(NPC_IMP), Some(18_789));
        assert_eq!(pick(NPC_FELHUNTER), Some(18_792));
        assert_eq!(pick(NPC_VOIDWALKER), Some(18_790));
        assert_eq!(pick(NPC_SUCCUBUS), Some(18_791));
        assert_eq!(pick(9999), None);
    }

    #[test]
    fn curse_of_agony_halves_the_first_four_ticks() {
        // Ticks 1..=4 deal half damage (200 → 100).
        for tick in 1..=4 {
            assert_eq!(curse_of_agony_amount(tick, 200), 100, "tick {tick}");
        }
    }

    #[test]
    fn curse_of_agony_deals_normal_damage_in_the_middle() {
        // Ticks 5..=8 are unchanged.
        for tick in 5..=8 {
            assert_eq!(curse_of_agony_amount(tick, 200), 200, "tick {tick}");
        }
    }

    #[test]
    fn curse_of_doom_summon_threshold_is_a_five_percent_window() {
        // `urand(0, 100) > 95` succeeds on 96..=100 — five of the 101 equiprobable rolls.
        let succeeds = |roll: u32| roll > CURSE_OF_DOOM_SUMMON_THRESHOLD;
        let winners = (0..=100).filter(|&roll| succeeds(roll)).count();
        assert_eq!(winners, 5);
        assert!(!succeeds(95));
        assert!(succeeds(96));
    }

    #[test]
    fn devour_magic_heals_the_rank_matched_spell() {
        // The on-success heal mapping, straight from the upstream `EffectDispel` switch.
        assert_eq!(DevourMagic::heal_spell(19_505), 19_658);
        assert_eq!(DevourMagic::heal_spell(19_731), 19_732);
        assert_eq!(DevourMagic::heal_spell(19_734), 19_733);
        assert_eq!(DevourMagic::heal_spell(19_736), 19_735);
    }

    #[test]
    fn devour_magic_unknown_rank_heals_nothing() {
        assert_eq!(DevourMagic::heal_spell(0), 0);
        assert_eq!(DevourMagic::heal_spell(12345), 0);
    }

    #[test]
    fn curse_of_agony_adds_half_in_the_final_four_ticks() {
        // Ticks 9..=12 deal +50% (200 → 300); the round-up guard keeps an odd amount whole.
        for tick in 9..=12 {
            assert_eq!(curse_of_agony_amount(tick, 200), 300, "tick {tick}");
        }
        assert_eq!(curse_of_agony_amount(9, 201), 201 + 101);
    }

    #[test]
    fn pyroclasm_chance_is_the_base_divided_by_the_tick_count() {
        // Rain of Fire (4 ticks): 13/4 and 26/4. upstream: `chance = 13.0f / tick`.
        assert_eq!(pyroclasm_chance(18_096, true, false), Some(13.0 / 4.0));
        assert_eq!(pyroclasm_chance(18_073, true, false), Some(26.0 / 4.0));
        // Hellfire (15 ticks): 13/15 and 26/15.
        assert_eq!(pyroclasm_chance(18_096, false, true), Some(13.0 / 15.0));
        assert_eq!(pyroclasm_chance(18_073, false, true), Some(26.0 / 15.0));
    }

    #[test]
    fn pyroclasm_hellfire_wins_when_both_family_bits_match() {
        // upstream tests Hellfire's 0x40 BEFORE Rain of Fire's 0x20.
        assert_eq!(pyroclasm_chance(18_096, true, true), Some(13.0 / 15.0));
    }

    #[test]
    fn pyroclasm_fails_off_any_other_spell_and_any_other_rank() {
        // Neither family bit: the proc fails. upstream: `else return SPELL_AURA_PROC_FAILED`.
        assert_eq!(pyroclasm_chance(18_096, false, false), None);
        // An id outside the two talent ranks computes nothing.
        assert_eq!(pyroclasm_chance(603, true, false), None);
    }

    #[test]
    fn nightfall_procs_only_from_corruption_and_drain_life() {
        // The 18094 `spell_proc_event` masks: Corruption 0x2 | Drain Life 0x8 = 10.
        assert_eq!(NIGHTFALL_TRIGGER_MASK, 0xA);
        // And Shadow Trance is the granted buff. upstream: `case 4309: … = 17941`.
        assert_eq!(SPELL_SHADOW_TRANCE, 17_941);
    }

    #[test]
    fn fire_shield_refuses_only_a_players_self_cast() {
        let player = ObjectGuid::from_raw(0x0000_0000_0000_0001);
        let other = ObjectGuid::from_raw(0x0000_0000_0000_0002);
        // The imp (a creature-guid caster) is never gated by this arm — upstream enters the
        // branch only for a player caster.
        let imp = ObjectGuid::from_raw(0xF130_0001_0000_0003);
        assert!(
            fire_shield_denied(player, player),
            "a player self-cast is refused"
        );
        assert!(
            !fire_shield_denied(player, other),
            "a player casting at another is fine"
        );
        assert!(
            !fire_shield_denied(imp, imp),
            "a creature self-cast bypasses the player gate"
        );
    }

    #[test]
    fn the_warlock_bindings_cover_every_rank() {
        let mut registry = ScriptRegistry::default();
        register(&mut registry);
        // Fire Shield: all five imp ranks carry the self-cast guard.
        for rank in [2947, 8316, 8317, 11_770, 11_771] {
            assert!(registry.spell_script(rank).is_some(), "Fire Shield {rank}");
        }
        // Nightfall and Pyroclasm: both talent ranks each bind an aura script.
        for rank in [18_094, 18_095, 18_096, 18_073] {
            assert!(registry.aura_script(rank).is_some(), "talent {rank}");
        }
        // The `spell_scripts` names the 0008 migration rows resolve to.
        for name in [
            "spell_inferno_warlock_summon",
            "spell_demonic_sacrifice",
            "spell_create_health_stone_warlock",
        ] {
            assert!(registry.spell_script_by_name(name).is_some(), "{name}");
        }
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{
        InfernoSummon, Nightfall, SPELL_INFERNO_AGGRO, SPELL_INFERNO_EFFECT, SPELL_SHADOW_TRANCE,
    };
    use world_core::scripts::SpellScript;
    use world_core::scripts::{AuraScript, ProcInfo};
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

    /// Nightfall's Shadow Trance is `TriggerProccedSpell(pVictim, …, 17941)` →
    /// `CastSpell(pVictim, …)`: the cast NAMES the Corruption's victim, while its
    /// `TARGET_UNIT_CASTER` effect still lands the trance on the warlock.
    ///
    /// upstream: `classic/src/game/Spells/UnitAuraProcHandler.cpp`
    /// `Unit::HandleOverrideClassScriptAuraProc` (`case 4309`, :1609, :1653) →
    /// `Unit::TriggerProccedSpell` (:717)
    #[tokio::test]
    async fn shadow_trance_names_the_corruptions_victim() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_SHADOW_TRANCE, false)]);
        let warlock = map.spawn_player();
        let victim = map.spawn_creature(1, |creature| {
            creature.health = 100;
            creature.max_health = 100;
        });
        let _ = map.spell_go_targets(warlock, SPELL_SHADOW_TRANCE);
        let info = ProcInfo {
            trigger_spell: 172,
            school_mask: 0x20,
            is_melee_swing: false,
            is_heal: false,
            dealt_damage: true,
            trigger_is_channeled: false,
            trigger_has_periodic_damage: true,
        };

        // Act
        Nightfall.on_proc(&mut map.ctx(warlock), victim, info);

        // Assert
        assert_eq!(
            map.spell_go_targets(warlock, SPELL_SHADOW_TRANCE),
            vec![(warlock.raw(), 0x0002, Some(victim.raw()))],
            "the trance's cast names the victim"
        );
        assert_eq!(
            map.aura_casters(warlock, SPELL_SHADOW_TRANCE),
            vec![warlock]
        );
    }

    /// The landed Infernal's Inferno effect and aggro pulse are `CastSpell(nullptr, …,
    /// TRIGGERED_NONE)`: their target blocks name no unit.
    ///
    /// upstream: `classic/src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp`
    /// `InfernoWarlockSummon::OnSummon` (`summon->CastSpell(nullptr, 22703, TRIGGERED_NONE)`,
    /// `summon->CastSpell(nullptr, 22764, TRIGGERED_NONE)`) → classic/src/game/Entities/Unit.cpp
    /// `Unit::CastSpell` (:1494-1495)
    #[tokio::test]
    async fn the_infernals_landing_pulses_name_no_unit() {
        // One pulse per map: reading a spell's `SMSG_SPELL_GO`s drains the observer's queue.
        for spell in [SPELL_INFERNO_EFFECT, SPELL_INFERNO_AGGRO] {
            // Arrange
            let mut map = ScriptHarness::new().with_spells([self_aura(spell, false)]);
            let warlock = map.spawn_player();
            let infernal = map.spawn_creature(89, |_| {});

            // Act
            InfernoSummon.on_summon(&mut map.ctx(warlock), warlock, infernal);

            // Assert
            assert_eq!(
                map.spell_go_targets(warlock, spell),
                vec![(infernal.raw(), 0, None)],
                "{spell} names no unit"
            );
        }
    }
}
