//! Ruins of Ahn'Qiraj (AQ20) boss scripts (the C++ `ruins_of_ahnqiraj/` tree).
//!
//! Ports **Kurinnaxx** (`boss_kurinnaxx`): Mortal Wound on the tank, Wide Slash, Thrash, the Sand
//! Trap chain (the parent 26524 script effect → the struck raider's own trap summon 25648 →
//! Kurinnaxx springing the latest landed trap 4 s later), and a one-shot Enrage at 30%
//! health; and **Moam** (`boss_moam`): Trample, Drain Mana, a periodic Arcane Eruption, and an
//! Energize phase backed by the three Mana Fiend adds ([`SummonManaFiendsMoam`] fanning out
//! 25681/25682/25683). Both standalone (no instance coupling beyond `SetData`).
//!
//! Deferred: Moam's `SetPower(MANA, 0)` reset bookkeeping.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/ruins_of_ahnqiraj/`
//! [`boss_kurinnaxx`], [`boss_moam`].

use std::collections::HashMap;

use rand::Rng;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    GoUseScript, GossipRowId, MapEffect, MapScript, POINT_MOTION_TYPE, SpellScript, gossip_action,
    gossip_icon, gossip_sender,
};
use world_core::world::{EventCtx, POWER_MANA, ScriptCtx, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: the `SAY_*` / `SPELL_*` of `boss_kurinnaxx`.
const SAY_ENRAGE: i32 = -1_000_002;
const SPELL_THRASH: u32 = 3_391;
const SPELL_WIDE_SLASH: u32 = 25_814;
const SPELL_MORTAL_WOUND: u32 = 25_646;
const SPELL_SANDTRAP: u32 = 26_524;
const SPELL_ENRAGE: u32 = 26_527;
/// The trap summon the struck raider casts on themselves (effect 76 dropping the Sand Trap
/// gameobject 180647 — upstream `GO_SAND_TRAP` — at their feet). upstream: the hardcoded `25648`
/// of `SpellEffects.cpp` case 26524.
const SPELL_SUMMON_SAND_TRAP: u32 = 25_648;
/// Kurinnaxx springs the latest landed Sand Trap this long after it lands. upstream: the
/// `ResetTimer(KURINNAXX_TRAP_TRIGGER, 4000)` in `JustSummoned(GameObject*)`.
const SAND_TRAP_ARM_MS: u32 = 4_000;
/// The Sand Trap gameobject the trap summon drops. upstream: `GO_SAND_TRAP`.
const GO_SAND_TRAP: u32 = 180_647;
/// Kurinnaxx enrages below this health fraction. upstream: the `GetHealthPercent() <= 30.0f`
/// timerless action.
const ENRAGE_HEALTH_PCT: f32 = 0.30;
/// Kurinnaxx's encounter slot — his death cues the General Andorov / Rajaxx event. upstream:
/// `TYPE_KURINNAXX`.
const TYPE_KURINNAXX: u32 = 0;

/// upstream: `boss_kurinnaxxAI`.
pub struct KurinnaxxAi {
    mortal_wound_ms: u32,
    sand_trap_ms: u32,
    thrash_ms: u32,
    wide_slash_ms: u32,
    /// Whether the one-shot Enrage has fired. upstream: the timerless action's
    /// `SetActionReadyStatus(false)`.
    enraged: bool,
    /// Time left before he springs `sand_trap`; `None` while disarmed. A `TIMER_ALWAYS` custom
    /// action: it runs in and out of combat and an evade leaves it alone.
    /// upstream: `KURINNAXX_TRAP_TRIGGER` (`AddCustomAction(..., true, ...)`)
    trap_trigger_ms: Option<u32>,
    /// The latest Sand Trap his victims dropped — the only one he springs.
    /// upstream: `m_sandtrapGuid`
    sand_trap: Option<ObjectGuid>,
}

impl Default for KurinnaxxAi {
    fn default() -> Self {
        KurinnaxxAi {
            mortal_wound_ms: urand(8_000, 10_000),
            sand_trap_ms: urand(5_000, 10_000),
            thrash_ms: urand(1_000, 5_000),
            wide_slash_ms: urand(10_000, 15_000),
            enraged: false,
            trap_trigger_ms: None,
            sand_trap: None,
        }
    }
}

impl CreatureScript for KurinnaxxAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // An evade resets every timer but a `TIMER_ALWAYS` one: a trap already armed still fires.
        // upstream: classic/src/game/AI/ScriptDevAI/base/TimerAI.cpp
        // `TimerManager::ResetTimersOnEvade`
        let (trap_trigger_ms, sand_trap) = (self.trap_trigger_ms, self.sand_trap);
        *self = KurinnaxxAi {
            trap_trigger_ms,
            sand_trap,
            ..KurinnaxxAi::default()
        };
    }

    fn just_respawned(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // A fresh life resets every timer, the trap trigger included.
        // upstream: `CreatureAI::JustRespawned` → `ResetAllTimers`
        self.trap_trigger_ms = None;
        self.sand_trap = None;
    }

    fn just_summoned_gameobject(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        object: ObjectGuid,
        entry: u32,
    ) {
        // Each new trap restarts the 4 s trigger and replaces the one it will spring.
        // upstream: `boss_kurinnaxxAI::JustSummoned(GameObject*)`
        if entry == GO_SAND_TRAP {
            self.trap_trigger_ms = Some(SAND_TRAP_ARM_MS);
            self.sand_trap = Some(object);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // His fall summons General Andorov and cues the Qiraji-army event. upstream:
        // `instance::OnCreatureDeath` → `SetData(TYPE_KURINNAXX, DONE)` → `DoSpawnAndorovIfCan`.
        ctx.map_set_data(TYPE_KURINNAXX, ENCOUNTER_DONE);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The trap trigger runs ahead of the combat gate (`UnitAI::UpdateAI` updates every timer
        // before `SelectHostileTarget`). Firing, he uses the latest trap himself; one already gone
        // is skipped. upstream: `boss_kurinnaxxAI::TriggerTrap` — `trap->Use(m_creature)`
        if let Some(remaining) = self.trap_trigger_ms {
            if remaining <= diff {
                self.trap_trigger_ms = None;
                if let Some(trap) = self.sand_trap {
                    ctx.use_gameobject(trap);
                }
            } else {
                self.trap_trigger_ms = Some(remaining - diff);
            }
        }
        if ctx.victim().is_none() {
            return;
        }
        // One-shot Enrage below 30% health.
        let me = ctx.me();
        if !self.enraged && ctx.health_pct() <= ENRAGE_HEALTH_PCT && ctx.cast(me, SPELL_ENRAGE) {
            ctx.script_text(SAY_ENRAGE, None);
            self.enraged = true;
        }
        // Mortal Wound on the tank (a stacking healing-reduction wound).
        if self.mortal_wound_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MORTAL_WOUND)
            {
                self.mortal_wound_ms = urand(8_000, 10_000);
            }
        } else {
            self.mortal_wound_ms -= diff;
        }
        // Sand Trap on the tank (summons the trap object).
        if self.sand_trap_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SANDTRAP)
            {
                self.sand_trap_ms = urand(10_000, 15_000);
            }
        } else {
            self.sand_trap_ms -= diff;
        }
        // Thrash (an extra-attack proc-buff).
        if self.thrash_ms <= diff {
            if ctx.cast(me, SPELL_THRASH) {
                self.thrash_ms = urand(12_000, 17_000);
            }
        } else {
            self.thrash_ms -= diff;
        }
        // Wide Slash (a frontal cleave).
        if self.wide_slash_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_WIDE_SLASH)
            {
                self.wide_slash_ms = urand(12_000, 15_000);
            }
        } else {
            self.wide_slash_ms -= diff;
        }
    }
}

/// Sand Trap (26524) — the parent script effect lands on one random raider (the spell's own
/// area-select caps at one target); they cast the trap summon (25648) on themselves, dropping the
/// Sand Trap gameobject at their feet. Kurinnaxx, the cast's original caster, hears it land and
/// springs it 4 s later ([`KurinnaxxAi`]).
///
/// upstream: `SpellEffects.cpp` case 26524 — `unitTarget->CastSpell(unitTarget, 25648,
/// TRIGGERED_OLD_TRIGGERED, nullptr, nullptr, m_caster->GetObjectGuid())`.
pub struct SandTrap;

impl SpellScript for SandTrap {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // The script context is centred on the struck target; they summon the trap on themselves,
        // on Kurinnaxx's behalf — he is the cast's original caster, who hears the trap land.
        let target = ctx.me();
        ctx.creature_cast_triggered_for_at_self(target, SPELL_SUMMON_SAND_TRAP, caster);
    }
}

/// upstream: the emotes / `SPELL_*` / `NPC_*` of `boss_moam`.
const TYPE_MOAM: u32 = 2;
const EMOTE_MOAM_AGGRO: i32 = -1_509_000;
const EMOTE_MANA_FULL: i32 = -1_509_001;
const EMOTE_ENERGIZING: i32 = -1_509_028;
const SPELL_TRAMPLE: u32 = 15_550;
const SPELL_DOUBLE_ATTACK: u32 = 18_941;
const SPELL_DRAIN_MANA: u32 = 25_676;
const SPELL_ARCANE_ERUPTION: u32 = 25_672;
const SPELL_SUMMON_MANAFIENDS: u32 = 25_684;
const SPELL_ENERGIZE: u32 = 25_685;
/// The three individual guardian summons 25684's script fans out (each one Mana Fiend 15527).
/// upstream: `SPELL_SUMMON_MANA_FIEND_1` / `_2` / `_3`.
const SPELL_SUMMON_MANA_FIENDS: [u32; 3] = [25_681, 25_682, 25_683];
/// Moam's summoned Mana Fiends. upstream: `NPC_MANA_FIEND`.
const NPC_MANA_FIEND: u32 = 15_527;
/// How long Moam stays Energized if his Mana Fiends are not all killed first. upstream: the
/// `ResetTimer(MOAM_CANCEL_ENERGIZE, 90000)`.
const ENERGIZE_DURATION_MS: u32 = 90_000;

/// upstream: `boss_moamAI` — Trample, Drain Mana, a periodic Arcane Eruption, and an Energize phase
/// (with Mana Fiend adds) that ends when the fiends die or after 90s. Standalone (`SetData`-only
/// coupling). He resets to an empty mana pool, and the eruption's 25000-mana cost gates it.
pub struct MoamAi {
    arcane_eruption_ms: u32,
    trample_ms: u32,
    double_attack_ms: u32,
    mana_drain_ms: u32,
    mana_fiends_ms: u32,
    energize_ms: u32,
    /// Countdown to forcibly ending the Energize (ms); `0` when not energized. upstream:
    /// `MOAM_CANCEL_ENERGIZE`.
    energize_cancel_ms: u32,
    /// Living Mana Fiends; when the last dies, the Energize ends early. upstream: `m_summons`.
    fiends_alive: u32,
}

impl Default for MoamAi {
    fn default() -> Self {
        MoamAi {
            arcane_eruption_ms: 0,
            trample_ms: 9_000,
            double_attack_ms: urand(8_000, 12_000),
            mana_drain_ms: 6_000,
            mana_fiends_ms: 90_000,
            energize_ms: 90_000,
            energize_cancel_ms: 0,
            fiends_alive: 0,
        }
    }
}

impl CreatureScript for MoamAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MoamAi::default();
        // He starts every attempt dry: Arcane Eruption (25000 mana) only goes off once he has
        // drained or energized his way up to it. upstream: `Reset` — `SetPower(POWER_MANA, 0)`.
        let me = ctx.me();
        ctx.set_unit_power(me, POWER_MANA, 0);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(EMOTE_MOAM_AGGRO, None);
        ctx.map_set_data(TYPE_MOAM, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_MOAM, ENCOUNTER_DONE);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_MANA_FIEND {
            self.fiends_alive += 1;
            // Each fresh fiend is pinned onto a random raider with a huge threat add. upstream:
            // `JustSummoned` — `SetInCombatWithZone` + `AddThreat(target, 100000.f)` +
            // `AttackStart` on a random player from Moam's threat list.
            if let Some(target) = ctx.random_player_attacker() {
                ctx.add_threat_from(summon, target, 100_000.0);
                ctx.start_attack(summon, target);
            }
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // The last Mana Fiend dying snaps Moam out of his Energize early. upstream:
        // `SummonedCreatureJustDied` → remove `SPELL_ENERGIZE` when `m_summons` empties.
        if entry == NPC_MANA_FIEND {
            self.fiends_alive = self.fiends_alive.saturating_sub(1);
            if self.fiends_alive == 0 {
                ctx.remove_aura(SPELL_ENERGIZE);
                self.energize_cancel_ms = 0;
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Energize wears off after its full duration if the fiends survive.
        if self.energize_cancel_ms > 0 {
            if self.energize_cancel_ms <= diff {
                ctx.remove_aura(SPELL_ENERGIZE);
                self.energize_cancel_ms = 0;
            } else {
                self.energize_cancel_ms -= diff;
            }
        }
        // Arcane Eruption (a mana-fuelled nova).
        if self.arcane_eruption_ms <= diff {
            if ctx.cast(me, SPELL_ARCANE_ERUPTION) {
                ctx.script_text(EMOTE_MANA_FULL, None);
                self.arcane_eruption_ms = 5_000;
            }
        } else {
            self.arcane_eruption_ms -= diff;
        }
        // Trample on the tank.
        if self.trample_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_TRAMPLE)
            {
                self.trample_ms = 15_000;
            }
        } else {
            self.trample_ms -= diff;
        }
        // Double Attack (a self melee buff).
        if self.double_attack_ms <= diff {
            if ctx.cast(me, SPELL_DOUBLE_ATTACK) {
                self.double_attack_ms = urand(8_000, 12_000);
            }
        } else {
            self.double_attack_ms -= diff;
        }
        // Drain Mana from the raid.
        if self.mana_drain_ms <= diff {
            if ctx.cast(me, SPELL_DRAIN_MANA) {
                self.mana_drain_ms = 6_000;
            }
        } else {
            self.mana_drain_ms -= diff;
        }
        // Summon the Mana Fiends.
        if self.mana_fiends_ms <= diff {
            if ctx.cast(me, SPELL_SUMMON_MANAFIENDS) {
                self.mana_fiends_ms = 90_000;
            }
        } else {
            self.mana_fiends_ms -= diff;
        }
        // Energize: drain to power up, then ride it out for 90s (or until the fiends die).
        if self.energize_ms <= diff {
            if ctx.cast(me, SPELL_ENERGIZE) {
                ctx.script_text(EMOTE_ENERGIZING, None);
                self.energize_cancel_ms = ENERGIZE_DURATION_MS;
                self.energize_ms = 180_000;
            }
        } else {
            self.energize_ms -= diff;
        }
    }
}

/// Summon Mana Fiends (25684) — the script effect fans out the three individual guardian summons
/// (25681/25682/25683, each one Mana Fiend 15527), so Moam's Energize phase raises its three
/// mana-burn adds; killing them all snaps him out of the Energize early.
///
/// upstream: `SummonManaFiendsMoam` (`spell_summon_mana_fiends_moam`) — the `OnEffectExecute`
/// casting all three `TRIGGERED_OLD_TRIGGERED` from the caster.
pub struct SummonManaFiendsMoam;

impl SpellScript for SummonManaFiendsMoam {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        for spell in SPELL_SUMMON_MANA_FIENDS {
            ctx.creature_cast_triggered_untargeted(caster, spell);
        }
    }
}

// ── Buru the Gorger (boss_buru) ─────────────────────────────────────────────────────────────────
// upstream: ruins_of_ahnqiraj/boss_buru.cpp. He hard-locks onto one random player and chases them,
// gathering speed the longer the hunt runs — nearly immune in his egg phase, the raid must lure him
// onto the Buru Eggs and kill them: each egg explodes for proximity damage (and 15% of Buru's health
// when he is near, sending him after a new target). Below 20% he transforms, the remaining eggs
// hatch, and he chases at full speed with Creeping Plague. (The CREATURE_SPECIAL retarget relay is
// inlined; the egg→Buru retarget rides a notify.)

/// His encounter slot. upstream: `ruins_of_ahnqiraj.h` `TYPE_BURU`.
const TYPE_BURU: u32 = 3;
/// Buru himself — sought by his eggs' blast. upstream: `NPC_BURU`.
const NPC_BURU: u32 = 15_370;

/// "%s sets eyes on $n!" — called out at each prey he fixes on. upstream: `EMOTE_TARGET`.
const EMOTE_BURU_TARGET: i32 = -1_509_002;

const SPELL_CREEPING_PLAGUE: u32 = 20_512;
const SPELL_DISMEMBER: u32 = 96;
const SPELL_GATHERING_SPEED: u32 = 1_834;
const SPELL_FULL_SPEED: u32 = 1_557;
const SPELL_BURU_THORNS: u32 = 25_640;
const SPELL_BURU_TRANSFORM: u32 = 24_721;
const SPELL_SUMMON_HATCHLING: u32 = 1_881;

/// The Buru Eggs ringing his pool. upstream: `boss_buru.cpp` `NPC_BURU_EGG`.
const NPC_BURU_EGG: u32 = 15_514;
/// The map-data kind Buru raises when he transforms at 20% — the instance relays it to every
/// live egg so the clutch hatches at once. upstream: `SPELL_BURU_TRANSFORM` being an area cast
/// (`DoCastSpellIfCan(nullptr, …)`) precisely so the eggs hear it.
const DATA_BURU_TRANSFORMED: u32 = 6;
/// The instance → egg ping that Buru transformed: hatch and vanish. upstream:
/// `npc_buru_eggAI::SpellHit` on `SPELL_BURU_TRANSFORM`.
const EVENT_BURU_EGG_HATCH: u32 = 2;

/// The egg explosion reaches this far; the player damage scales 100→500 by closeness. upstream: the
/// `SPELL_EXPLODE` 25-yd range and `100 + (25-dist)/25 * 400` formula.
const BURU_EXPLODE_RANGE: f32 = 25.0;
/// An egg detonating next to Buru tears 15% of his health off. upstream: `maxHealth * 15 / 100`.
const BURU_EGG_HEALTH_PCT: f64 = 0.15;

/// An egg → Buru ping: detonated beside him, pick a new prey. upstream: `ScheduleNewTarget`.
const EVENT_BURU_NEW_TARGET: u32 = 1;

/// upstream: `boss_buruAI`.
pub struct BuruAi {
    transformed: bool,
    dismember_ms: u32,
    /// `None` until the 20% transform arms it. upstream: `AddCombatAction(BURU_CREEPING_PLAGUE,
    /// true)` (added disabled).
    plague_ms: Option<u32>,
    gathering_ms: u32,
    full_speed_ms: u32,
}

impl Default for BuruAi {
    fn default() -> Self {
        BuruAi {
            transformed: false,
            dismember_ms: 5_000,
            plague_ms: None,
            gathering_ms: 9_000,
            full_speed_ms: 60_000,
        }
    }
}

impl BuruAi {
    /// Hard-locks onto a fresh random player — attacking it and calling it out — and resets the
    /// speed-gather clock. upstream: `DoAttackNewTarget`.
    fn lock_new_target(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.transformed {
            return;
        }
        let me = ctx.me();
        ctx.reset_threat();
        ctx.creature_remove_aura(me, SPELL_GATHERING_SPEED);
        ctx.creature_remove_aura(me, SPELL_FULL_SPEED);
        if let Some(target) = ctx.random_player_attacker() {
            ctx.add_threat(target, 1_000_000.0);
            ctx.attack(target);
            ctx.script_text(EMOTE_BURU_TARGET, Some(target));
        }
        self.gathering_ms = 9_000;
        self.full_speed_ms = 60_000;
    }
}

impl CreatureScript for BuruAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = BuruAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.map_set_data(TYPE_BURU, ENCOUNTER_IN_PROGRESS);
        ctx.script_text(EMOTE_BURU_TARGET, Some(who));
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_THORNS)` — untriggered.
        ctx.cast_with_flags(None, SPELL_BURU_THORNS, 0);
        self.lock_new_target(ctx);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // Slaying the prey sends him after another. upstream: `KilledUnit` → ScheduleNewTarget.
        if ctx.victim() == Some(victim) {
            self.lock_new_target(ctx);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // An egg detonated next to him — pick fresh prey. upstream: ScheduleNewTarget from the egg.
        if event == EVENT_BURU_NEW_TARGET {
            self.lock_new_target(ctx);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_BURU, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_BURU, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let me = ctx.me();
        // Below 20% he transforms: the eggs hatch and he chases at full speed. upstream: phase 2.
        if !self.transformed && ctx.health_pct() < 0.20 {
            self.transformed = true;
            ctx.reset_threat();
            ctx.creature_remove_aura(me, SPELL_BURU_THORNS);
            // upstream: `HandlePhaseTwo` (`DoCastSpellIfCan(nullptr, SPELL_BURU_TRANSFORM)`) — untriggered.
            ctx.cast_with_flags(None, SPELL_BURU_TRANSFORM, 0);
            // The transform is an area cast so the eggs hear it — every remaining egg hatches
            // (relayed through the instance). upstream: `npc_buru_eggAI::SpellHit(24721)`.
            ctx.map_set_data(DATA_BURU_TRANSFORMED, 1);
            ctx.cast_with_flags(
                None,
                SPELL_FULL_SPEED,
                cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
            );
            // The plague starts with the transform. upstream: the phase-2 transition's
            // `ResetCombatAction(BURU_CREEPING_PLAGUE, 0)`.
            self.plague_ms = Some(0);
        }
        if ctx.victim().is_none() {
            return;
        }
        // Creeping Plague, once the transform has armed it.
        if let Some(plague_ms) = self.plague_ms {
            if plague_ms <= diff {
                if ctx.cast(me, SPELL_CREEPING_PLAGUE) {
                    self.plague_ms = Some(6_000);
                }
            } else {
                self.plague_ms = Some(plague_ms - diff);
            }
        }
        if self.transformed {
            return;
        }
        // Egg-phase only: Dismember the prey and gather speed during the chase.
        if self.dismember_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_DISMEMBER)
            {
                self.dismember_ms = 5_000;
            }
        } else {
            self.dismember_ms -= diff;
        }
        if self.full_speed_ms <= diff {
            if ctx.cast(me, SPELL_FULL_SPEED) {
                ctx.creature_remove_aura(me, SPELL_GATHERING_SPEED);
                self.full_speed_ms = u32::MAX;
                self.gathering_ms = u32::MAX;
            }
        } else if self.gathering_ms <= diff {
            if ctx.cast(me, SPELL_GATHERING_SPEED) {
                self.gathering_ms = 9_000;
            }
            self.full_speed_ms = self.full_speed_ms.saturating_sub(diff);
        } else {
            self.gathering_ms -= diff;
            self.full_speed_ms = self.full_speed_ms.saturating_sub(diff);
        }
    }
}

/// A Buru Egg — passive until killed, then it detonates (proximity damage + 15% to a nearby Buru,
/// who then re-targets) and hatches a Buru Hatchling. upstream: `npc_buru_eggAI`.
#[derive(Default)]
pub struct BuruEggAi;

impl CreatureScript for BuruEggAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // It does not move or fight; the raid kills it to detonate it. upstream: REACT_PASSIVE.
        ctx.set_react_state(0);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Buru's 20% transform reached the egg — hatch a Hatchling and vanish (no explosion).
        // upstream: `SpellHit(SPELL_BURU_TRANSFORM)` → `SPELL_SUMMON_HATCHLING` + `ForcedDespawn`.
        if event == EVENT_BURU_EGG_HATCH {
            ctx.cast_triggered_untargeted(SPELL_SUMMON_HATCHLING);
            ctx.despawn();
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        let (ex, ey, ez, _) = ctx.position();
        // Proximity blast on nearby players: 100 at the edge → 500 at the centre. upstream: SPELL_EXPLODE.
        for player in ctx.players_within_guids(BURU_EXPLODE_RANGE) {
            if let Some((px, py, pz, _)) = ctx.unit_position(player) {
                let dist = ((px - ex).powi(2) + (py - ey).powi(2) + (pz - ez).powi(2)).sqrt();
                let closeness =
                    (BURU_EXPLODE_RANGE - dist.min(BURU_EXPLODE_RANGE)) / BURU_EXPLODE_RANGE;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a bounded 100..=500 blast value"
                )]
                let damage = 100 + (closeness * 400.0) as u32;
                ctx.deal_damage(player, damage);
            }
        }
        // If Buru is in the blast, tear 15% off him and send him after fresh prey. upstream: the
        // NPC_BURU branch of the explode.
        for buru in ctx.creatures_near(NPC_BURU, BURU_EXPLODE_RANGE) {
            let max = ctx.unit_max_health(buru);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a 15% fraction of a u32 health pool stays in range"
            )]
            let damage = (f64::from(max) * BURU_EGG_HEALTH_PCT).round() as u32;
            ctx.deal_damage(buru, damage);
            ctx.notify(buru, EVENT_BURU_NEW_TARGET);
        }
        // Hatch a Hatchling. upstream: SPELL_SUMMON_HATCHLING.
        ctx.cast_triggered_untargeted(SPELL_SUMMON_HATCHLING);
    }
}

// ── Ayamiss the Hunter (boss_ayamiss) ───────────────────────────────────────────────────────────
// upstream: ruins_of_ahnqiraj/boss_ayamiss.cpp. The wasp queen opens airborne and untouchable,
// raining Poison Stinger / Stinger Spray, Paralyzing a random raider (a Larva crawls out to feed on
// them) and seeding Swarmers that teleport to the walls. At 70% she lands to melee with Lash + Thrash
// (Poison Stinger drops off), and frenzies below 20%. (The air hover uses fly-to-point; the levitate
// visual + the altar-feed/waypoint path land below the script layer — the Larva simply hunts the
// paralyzed target.)

const TYPE_AYAMISS: u32 = 4;
const EMOTE_AYAMISS_FRENZY: i32 = -1_000_002;
const SPELL_STINGER_SPRAY: u32 = 25_749;
const SPELL_POISON_STINGER: u32 = 25_748;
const SPELL_SUMMON_SWARMER: u32 = 25_708;
const SPELL_PARALYZE: u32 = 25_725;
const SPELL_LASH: u32 = 25_852;
const SPELL_AYAMISS_FRENZY: u32 = 8_269;
const SPELL_AYAMISS_THRASH: u32 = 3_391;
const SPELL_SUMMON_LARVA: [u32; 2] = [26_538, 26_539];
const SPELL_SWARMER_TELEPORTS: [u32; 5] = [25_709, 25_825, 25_826, 25_827, 25_828];
const NPC_AYAMISS_LARVA: u32 = 15_555;
/// How long a dead Larva lies before it vanishes. upstream: `summoned->SetCorpseDelay(5)`.
const LARVA_CORPSE_DELAY_SECS: u32 = 5;
const NPC_AYAMISS_SWARMER: u32 = 15_546;
const NPC_AYAMISS_HORNET: u32 = 15_934;
/// Her airborne hover point + its move-id. upstream: the `MovePoint(POINT_AIR, …)` location.
const AYAMISS_AIR_POINT: (f32, f32, f32) = (-9_689.292, 1_547.912, 48.027_29);
const AYAMISS_POINT_AIR: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AyamissPhase {
    Air,
    Ground,
}

/// upstream: `boss_ayamissAI`.
pub struct AyamissAi {
    phase: AyamissPhase,
    paralyze_target: Option<ObjectGuid>,
    swarmers: Vec<ObjectGuid>,
    poison_stinger_ms: u32,
    stinger_spray_ms: u32,
    paralyze_ms: u32,
    summon_swarmer_ms: u32,
    swarmer_attack_ms: u32,
    lash_ms: u32,
    thrash_ms: u32,
    frenzied: bool,
}

impl Default for AyamissAi {
    fn default() -> Self {
        AyamissAi {
            phase: AyamissPhase::Air,
            paralyze_target: None,
            swarmers: Vec::new(),
            poison_stinger_ms: 5_000,
            stinger_spray_ms: urand(20_000, 30_000),
            paralyze_ms: 15_000,
            summon_swarmer_ms: 5_000,
            swarmer_attack_ms: 60_000,
            lash_ms: u32::MAX,
            thrash_ms: u32::MAX,
            frenzied: false,
        }
    }
}

impl CreatureScript for AyamissAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the `boss_ayamissAI` constructor — `m_creature->SetWalk(false)`.
        ctx.set_walk(false);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = AyamissAi::default();
        ctx.despawn_summons();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_AYAMISS, ENCOUNTER_IN_PROGRESS);
        // Take to the air — hover at the perch and rain ranged abilities. upstream: AYAMISS_FLY_UP.
        let (x, y, z) = AYAMISS_AIR_POINT;
        ctx.fly_to_point(x, y, z, AYAMISS_POINT_AIR);
        ctx.set_combat_movement(false);
        ctx.set_melee_enabled(false);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_AYAMISS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_AYAMISS, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        match entry {
            NPC_AYAMISS_SWARMER => {
                // Store the swarmer and teleport it to one of the wall perches. upstream: JustSummoned.
                self.swarmers.push(summon);
                let spell = SPELL_SWARMER_TELEPORTS
                    .get(urand(0, 4) as usize)
                    .copied()
                    .unwrap_or(25_709);
                ctx.creature_cast_triggered_untargeted(summon, spell);
            }
            NPC_AYAMISS_LARVA => {
                // The Larva runs to the paralyzed raider to feed, locked onto it, and its body
                // lingers only five seconds. upstream: `summoned->SetCorpseDelay(5)` +
                // `SetWalk(false)` + `AttackStart(paralyzeTarget)` + `FixateTarget(paralyzeTarget)`.
                ctx.set_creature_corpse_delay(summon, LARVA_CORPSE_DELAY_SECS);
                ctx.set_creature_walk(summon, false);
                if let Some(target) = self.paralyze_target {
                    ctx.start_attack(summon, target);
                    ctx.fixate_target(summon, Some(target));
                }
            }
            NPC_AYAMISS_HORNET => {
                if let Some(target) = ctx.random_player_attacker() {
                    ctx.start_attack(summon, target);
                }
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // At 70% she lands to melee — Poison Stinger stops, Lash + Thrash begin. upstream: PHASE_2.
        if self.phase == AyamissPhase::Air && ctx.health_pct() <= 0.70 {
            self.phase = AyamissPhase::Ground;
            ctx.set_combat_movement(true);
            ctx.set_melee_enabled(true);
            ctx.reset_threat();
            self.poison_stinger_ms = u32::MAX;
            self.lash_ms = urand(5_000, 8_000);
            self.thrash_ms = urand(3_000, 6_000);
        }
        // Frenzy below 20%.
        if !self.frenzied && ctx.health_pct() < 0.20 && ctx.cast(me, SPELL_AYAMISS_FRENZY) {
            ctx.script_text(EMOTE_AYAMISS_FRENZY, None);
            self.frenzied = true;
        }
        // Poison Stinger on the tank (air phase only, rapid).
        if self.poison_stinger_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_POISON_STINGER)
            {
                self.poison_stinger_ms = urand(2_000, 3_000);
            }
        } else if self.poison_stinger_ms != u32::MAX {
            self.poison_stinger_ms -= diff;
        }
        // Stinger Spray (a frontal cone).
        if self.stinger_spray_ms <= diff {
            if ctx.cast(me, SPELL_STINGER_SPRAY) {
                self.stinger_spray_ms = urand(15_000, 20_000);
            }
        } else {
            self.stinger_spray_ms -= diff;
        }
        // Paralyze a random raider and send a Larva to feed.
        if self.paralyze_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_PARALYZE)
            {
                self.paralyze_target = Some(target);
                let larva = SPELL_SUMMON_LARVA
                    .get(usize::from(urand(0, 1) == 1))
                    .copied()
                    .unwrap_or(26_538);
                ctx.cast_triggered_untargeted(larva);
                self.paralyze_ms = 15_000;
            }
        } else {
            self.paralyze_ms -= diff;
        }
        // Seed Swarmers.
        if self.summon_swarmer_ms <= diff {
            if ctx.cast(me, SPELL_SUMMON_SWARMER) {
                self.summon_swarmer_ms = 5_000;
            }
        } else {
            self.summon_swarmer_ms -= diff;
        }
        // Send the gathered Swarmers at the raid.
        if self.swarmer_attack_ms <= diff {
            for swarmer in std::mem::take(&mut self.swarmers) {
                if let Some(target) = ctx.random_player_attacker() {
                    ctx.start_attack(swarmer, target);
                }
            }
            self.swarmer_attack_ms = 60_000;
        } else {
            self.swarmer_attack_ms -= diff;
        }
        if self.phase == AyamissPhase::Ground {
            if self.lash_ms <= diff {
                if let Some(victim) = ctx.victim()
                    && ctx.cast(victim, SPELL_LASH)
                {
                    self.lash_ms = urand(8_000, 15_000);
                }
            } else {
                self.lash_ms -= diff;
            }
            if self.thrash_ms <= diff {
                if ctx.cast(me, SPELL_AYAMISS_THRASH) {
                    self.thrash_ms = urand(5_000, 7_000);
                }
            } else {
                self.thrash_ms -= diff;
            }
        }
    }
}

// ── npc_hive_zara_larva (Ayamiss's feeder larva) ─────────────────────────────────────────────────
// upstream: boss_ayamiss.cpp npc_hive_zara_larva. During the Ayamiss fight a larva is sent at the
// raider she paralyzed onto the altar; it defends rather than roams, holds its melee, and the
// instant it reaches its target it Feeds on them (devouring the paralyzed victim). Outside the
// encounter it is a plain melee mob.

const SPELL_LARVA_FEED: u32 = 25_721;
/// `REACT_DEFENSIVE`. upstream: CreatureAI.h.
const REACT_DEFENSIVE: u8 = 1;

/// upstream: `npc_hive_zara_larvaAI`.
pub struct HiveZaraLarvaAi;

impl CreatureScript for HiveZaraLarvaAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // While Ayamiss is up the larva is a directed feeder: it defends and does not melee-swing
        // (it Feeds instead, on reach). upstream: the REACT_DEFENSIVE constructor + the UpdateAI that
        // skips the melee swing during the encounter.
        if ctx.map_get_data(TYPE_AYAMISS) == ENCOUNTER_IN_PROGRESS {
            ctx.set_react_state(REACT_DEFENSIVE);
            ctx.set_melee_enabled(false);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // Reaching its paralyzed target during the fight, the larva Feeds on them. upstream:
        // MoveInLineOfSight → SPELL_FEED when `who` is the victim and within melee range.
        if ctx.map_get_data(TYPE_AYAMISS) == ENCOUNTER_IN_PROGRESS
            && ctx.victim() == Some(who)
            && ctx.can_reach_melee(who)
        {
            ctx.cast_triggered(who, SPELL_LARVA_FEED);
        }
    }
}

// ── boss_ossirian + go_ossirian_crystal ─────────────────────────────────────────────────────────
// upstream: boss_ossirian.cpp [boss_ossirianAI] + [GOUse_go_ossirian_crystal].
//
// Ossirian stands permanently under Supreme (a damage-done buff he re-applies every 45 s). The raid
// strips it by clicking the Ossirian Crystals that bloom by the ring of trigger NPCs around his
// arena: the click has the crystal's trigger NPC cast one RANDOM school weakness (25177 fire /
// 25178 frost / 25180 nature / 25181 arcane / 25183 shadow — each −100% base resistance and +100%
// damage taken for its school, the raid's burn window) at Ossirian; the landing weakness knocks
// Supreme off, restarts its 45 s clock, and blooms the next crystal. The weakness is a 30-yd
// script-target cast anchored at the trigger, so the raid must drag Ossirian to the crystal.
//
// Crystal placement rides the triggers: a trigger NPC casts Summon Crystal (25192, a
// SUMMON_OBJECT_WILD that drops the GO at the trigger). The used crystal GO is a consumable goober
// (`data5 = 1`) the engine retires on use. Divergence from upstream's trigger lifecycle (the
// reference keeps triggers dead and *respawns* one per bloom, force-despawning the used crystal's
// trigger for 2 h): here the triggers stay alive as permanent spawn anchors, so the next bloom may
// re-pick the just-used trigger's spot.

/// Ossirian's encounter slot. upstream: `ruins_of_ahnqiraj.h` `TYPE_OSSIRIAN`.
const TYPE_OSSIRIAN: u32 = 5;
/// The Ossirian Crystal a trigger NPC's Summon Crystal drops. upstream: `ruins_of_ahnqiraj.h`
/// `GO_OSSIRIAN_CRYSTAL`.
const GO_OSSIRIAN_CRYSTAL: u32 = 180_619;
/// The crystal-weakness trigger NPCs ringing his arena (DB-spawned; the instance keeps the set and
/// hands it to him via `map_select_guids`). upstream: `NPC_OSSIRIAN_TRIGGER`.
const NPC_OSSIRIAN_TRIGGER: u32 = 15_590;
/// The Sand Vortex tornadoes he summons on aggro. upstream: `NPC_SAND_VORTEX`.
const NPC_SAND_VORTEX: u32 = 15_428;

const SAY_OSSIRIAN_SUPREME: [i32; 3] = [-1_509_018, -1_509_019, -1_509_020];
const SAY_OSSIRIAN_INTRO_RAND: [i32; 3] = [-1_509_021, -1_509_023, -1_509_024];
const SAY_OSSIRIAN_AGGRO: i32 = -1_509_025;
const SAY_OSSIRIAN_DEATH: i32 = -1_509_027;
/// His slay line (a positive `broadcast_text` id, unlike the negative `DoScriptText` ids).
/// upstream: `SAY_SLAY = 11450`.
const TEXT_OSSIRIAN_SLAY: u32 = 11_450;

const SPELL_CURSE_OF_TONGUES: u32 = 25_195;
const SPELL_CYCLONE: u32 = 25_189;
const SPELL_STOMP: u32 = 25_188;
const SPELL_SUPREME: u32 = 25_176;
const SPELL_SUMMON_CRYSTAL: u32 = 25_192;
const SPELL_SAND_STORM: u32 = 25_160;
const SPELL_OSSIRIAN_DOUBLE_ATTACK: u32 = 19_818;

/// The two Sand Vortex spawn anchors. upstream: `aSandVortexSpawnPos`.
const SAND_VORTEX_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-9_523.482, 1_880.435, 85.645, 5.08),
    (-9_321.39, 1_822.968, 84.266, 3.16),
];

/// The arena centre the crystals bloom around, and the point the Sand Vortices roam. upstream:
/// `aCrystalSpawnPos`.
const OSSIRIAN_CRYSTAL_CENTRE: (f32, f32, f32) = (-9_355.75, 1_905.43, 85.55);
/// How far from [`OSSIRIAN_CRYSTAL_CENTRE`] a Sand Vortex roams. upstream: the
/// `MoveRandomAroundPoint(..., 100.0f)` radius.
const SAND_VORTEX_ROAM_RADIUS: f32 = 100.0;

/// His mid-fight chase Speedup. upstream: `UpdateSpeed(MOVE_RUN, false, 2.2f)`.
const OSSIRIAN_SPEEDUP_RATE: f32 = 2.2;
/// How many crystals bloom when combat opens. upstream: `DoSpawnNextCrystal(5)`.
const OSSIRIAN_INITIAL_CRYSTALS: usize = 5;
/// He notices an approaching player within this range to speak an intro. upstream: the 75-yd
/// `MoveInLineOfSight` guess.
const OSSIRIAN_INTRO_RANGE: f32 = 75.0;

/// The five school weaknesses a crystal can land on Ossirian — fire / frost / nature / arcane /
/// shadow, each an aura pair of −100% base resistance (142) and +100% damage taken (87) for its
/// school. upstream: `aWeaknessSpell`.
const OSSIRIAN_WEAKNESS_SPELLS: [u32; 5] = [25_177, 25_178, 25_180, 25_181, 25_183];
/// A crystal click reaches the trigger NPC it stands on within this range. upstream: the
/// `GetClosestCreatureWithEntry(go, NPC_OSSIRIAN_TRIGGER, 10.0f)` of `GOUse_go_ossirian_crystal`.
const OSSIRIAN_CRYSTAL_TRIGGER_RANGE: f32 = 10.0;

/// upstream: `boss_ossirianAI`.
pub struct OssirianAi {
    supreme_ms: u32,
    cyclone_ms: u32,
    stomp_ms: u32,
    curse_ms: u32,
    initial_spawn_ms: u32,
    speedup_ms: u32,
    /// The two one-shot combat actions, once fired. upstream: `DisableCombatAction`.
    initial_spawned: bool,
    sped_up: bool,
    /// Said once per spawn (preserved across `Reset`, like the upstream member). upstream:
    /// `m_saidIntro`.
    said_intro: bool,
}

impl Default for OssirianAi {
    fn default() -> Self {
        OssirianAi {
            supreme_ms: 45_000,
            cyclone_ms: 20_000,
            stomp_ms: 30_000,
            curse_ms: 30_000,
            initial_spawn_ms: 10_000,
            speedup_ms: 10_000,
            initial_spawned: false,
            sped_up: false,
            said_intro: false,
        }
    }
}

/// Blooms `count` crystals: picks that many random trigger NPCs and has each cast Summon Crystal
/// (the GO drops at the trigger). upstream: `boss_ossirianAI::DoSpawnNextCrystal`.
fn spawn_ossirian_crystals(ctx: &mut ScriptCtx<'_>, count: usize) {
    use rand::seq::SliceRandom;
    let mut triggers = ctx.map_select_guids(NPC_OSSIRIAN_TRIGGER);
    triggers.shuffle(&mut rand::rng());
    for trigger in triggers.into_iter().take(count) {
        ctx.creature_cast_triggered_untargeted(trigger, SPELL_SUMMON_CRYSTAL);
    }
}

impl CreatureScript for OssirianAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // `m_saidIntro` survives Reset upstream, so reset the timers/flags by hand rather than
        // `Self::default()`.
        let said_intro = self.said_intro;
        *self = OssirianAi::default();
        self.said_intro = said_intro;
        ctx.set_creature_run_speed(1.0);
        if !ctx.has_aura(SPELL_OSSIRIAN_DOUBLE_ATTACK) {
            ctx.cast_triggered_untargeted(SPELL_OSSIRIAN_DOUBLE_ATTACK);
        }
        if !ctx.has_aura(SPELL_SUPREME) {
            ctx.cast_triggered_untargeted(SPELL_SUPREME);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        !self.said_intro
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        if self.said_intro || !who.is_player() {
            return;
        }
        let me_pos = ctx.position();
        let Some(who_pos) = ctx.unit_position(who) else {
            return;
        };
        let d2 = (me_pos.0 - who_pos.0).powi(2)
            + (me_pos.1 - who_pos.1).powi(2)
            + (me_pos.2 - who_pos.2).powi(2);
        if d2 > OSSIRIAN_INTRO_RANGE * OSSIRIAN_INTRO_RANGE {
            return;
        }
        let line = SAY_OSSIRIAN_INTRO_RAND
            .get(urand(0, 2) as usize)
            .copied()
            .unwrap_or(SAY_OSSIRIAN_INTRO_RAND[0]);
        ctx.script_text(line, None);
        self.said_intro = true;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_OSSIRIAN_AGGRO, None);
        ctx.map_set_data(TYPE_OSSIRIAN, ENCOUNTER_IN_PROGRESS);
        for &(x, y, z, o) in &SAND_VORTEX_SPAWNS {
            ctx.summon_at(NPC_SAND_VORTEX, (x, y, z, o), TempSpawn::dead(), None, None);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Each Sand Vortex whirls its Sand Storm and roams the arena with it, so the Harsh Winds
        // pulse sweeps through the raid. upstream: `JustSummoned` → `CastSpell(SPELL_SAND_STORM)` +
        // `MoveRandomAroundPoint(aCrystalSpawnPos, 100.0f)`.
        if entry == NPC_SAND_VORTEX {
            ctx.creature_cast_triggered_at_self(summon, SPELL_SAND_STORM);
            let (x, y, z) = OSSIRIAN_CRYSTAL_CENTRE;
            ctx.creature_wander_around(summon, x, y, z, SAND_VORTEX_ROAM_RADIUS);
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.broadcast_text(TEXT_OSSIRIAN_SLAY, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_OSSIRIAN_DEATH, None);
        ctx.map_set_data(TYPE_OSSIRIAN, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_OSSIRIAN, ENCOUNTER_FAIL);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // A crystal weakness landed (cast by the trigger the used crystal stood on): shed Supreme,
        // restart its 45 s clock, bloom a fresh crystal. A missed/resisted weakness never reaches
        // this hook — Supreme stays, like upstream. upstream: `SpellHit` — the
        // `NPC_OSSIRIAN_TRIGGER` caster + `aWeaknessSpell` gate → `RemoveAurasDueToSpell(SUPREME)`
        // + `ResetCombatAction(OSSIRIAN_SUPREME, 45000)` + `DoSpawnNextCrystal(1)`.
        if caster.entry() != NPC_OSSIRIAN_TRIGGER || !OSSIRIAN_WEAKNESS_SPELLS.contains(&spell) {
            return;
        }
        ctx.remove_aura(SPELL_SUPREME);
        self.supreme_ms = 45_000;
        spawn_ossirian_crystals(ctx, 1);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // The opening crystal bloom, 10 s in (one-shot).
        if !self.initial_spawned {
            if self.initial_spawn_ms <= diff {
                spawn_ossirian_crystals(ctx, OSSIRIAN_INITIAL_CRYSTALS);
                self.initial_spawned = true;
            } else {
                self.initial_spawn_ms -= diff;
            }
        }
        // Chase Speedup, 10 s in (one-shot).
        if !self.sped_up {
            if self.speedup_ms <= diff {
                ctx.set_creature_run_speed(OSSIRIAN_SPEEDUP_RATE);
                self.sped_up = true;
            } else {
                self.speedup_ms -= diff;
            }
        }
        // Supreme — re-applied only when absent (so a crystal-stripped window stays open until the
        // 45 s clock comes round again). upstream: the `CAST_AURA_NOT_PRESENT` Supreme action.
        if self.supreme_ms <= diff {
            if !ctx.has_aura(SPELL_SUPREME) && ctx.cast(me, SPELL_SUPREME) {
                let line = SAY_OSSIRIAN_SUPREME
                    .get(urand(0, 2) as usize)
                    .copied()
                    .unwrap_or(SAY_OSSIRIAN_SUPREME[0]);
                ctx.script_text(line, None);
                self.supreme_ms = 45_000;
            }
        } else {
            self.supreme_ms -= diff;
        }
        // Cyclone on the tank.
        if self.cyclone_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CYCLONE)
            {
                self.cyclone_ms = 20_000;
            }
        } else {
            self.cyclone_ms -= diff;
        }
        // War Stomp (a self-centred knockback).
        if self.stomp_ms <= diff {
            if ctx.cast(me, SPELL_STOMP) {
                self.stomp_ms = 30_000;
            }
        } else {
            self.stomp_ms -= diff;
        }
        // Curse of Tongues (a self-centred caster-slow).
        if self.curse_ms <= diff {
            if ctx.cast(me, SPELL_CURSE_OF_TONGUES) {
                self.curse_ms = urand(20_000, 30_000);
            }
        } else {
            self.curse_ms -= diff;
        }
    }
}

/// upstream: `GOUse_go_ossirian_crystal` — a player clicks an Ossirian Crystal: the trigger NPC it
/// stands on casts one random school weakness at Ossirian (a 30-yd script-target cast, so he must
/// have been dragged to the crystal); the landing weakness reaches [`OssirianAi::spell_hit`],
/// which sheds Supreme and blooms the next crystal.
pub struct OssirianCrystalGoUse;

impl GoUseScript for OssirianCrystalGoUse {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        // upstream anchors the trigger lookup on the GO; the event context anchors on the using
        // player, who stands at the crystal (interact range), so the same trigger resolves. The
        // weakness's own script-AoE targeting gathers Ossirian (spell_script_target 15339) within
        // its 30-yd radius of the trigger.
        if let Some(trigger) =
            ctx.nearest_creature(NPC_OSSIRIAN_TRIGGER, OSSIRIAN_CRYSTAL_TRIGGER_RANGE)
        {
            let spell = OSSIRIAN_WEAKNESS_SPELLS
                .get(urand(0, 4) as usize)
                .copied()
                .unwrap_or(OSSIRIAN_WEAKNESS_SPELLS[0]);
            // upstream: `pOssirianTrigger->CastSpell(nullptr, …, TRIGGERED_NONE)` — untriggered.
            ctx.creature_cast_untargeted(trigger, spell);
        }
        true
    }
}

// ── npc_kaldorei_elite (General Andorov's honour guard) ─────────────────────────────────────────
// upstream: boss_rajaxx.cpp `npc_kaldorei_eliteAI`. The four Kaldorei summoned with Andorov trail
// him until the army marches (TYPE_RAJAXX IN_PROGRESS), then drop their immunity and fight the
// waves with Cleave + Mortal Strike; on evade they fall back in behind the General. (Their
// summon-time immunity keeps them out of the fight until Andorov leads them in.)

/// The Kaldorei Elite escort. upstream: `NPC_KALDOREI_ELITE`.
const NPC_KALDOREI_ELITE: u32 = 15_473;
const SPELL_KALDOREI_CLEAVE: u32 = 26_350;
const SPELL_KALDOREI_MORTAL_STRIKE: u32 = 16_856;
/// Keeps the escort out of combat until Andorov leads them in. upstream: `UNIT_FLAG_IMMUNE_TO_NPC`.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;

/// upstream: `npc_kaldorei_eliteAI`.
pub struct KaldoreiEliteAi {
    cleave_ms: u32,
    strike_ms: u32,
    /// Whether the escort has dropped immunity and joined the fight. upstream: implicit in the army
    /// event starting.
    engaged: bool,
}

impl Default for KaldoreiEliteAi {
    fn default() -> Self {
        KaldoreiEliteAi {
            cleave_ms: urand(2_000, 4_000),
            strike_ms: urand(8_000, 11_000),
            engaged: false,
        }
    }
}

impl CreatureScript for KaldoreiEliteAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = KaldoreiEliteAi::default();
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
    }

    fn evade_override(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        // It does not run home: it sheds the fight and falls back in on the General from where it
        // stands, while he lives, then resets. upstream: `EnterEvadeMode` (no base call) —
        // `RemoveAllAurasOnEvade`, `CombatStop(true)`, `MoveFollow(andorov,
        // GetDistance(andorov), GetAngle(andorov))`, `SetLootRecipient(nullptr)`, `Reset()`.
        ctx.remove_all_auras_on_evade();
        ctx.stop_combat();
        if let Some(andorov) = ctx.map_select_guid(NPC_GENERAL_ANDOROV)
            && ctx.unit_alive(andorov)
        {
            let me = ctx.me();
            ctx.creature_follow_from_where_it_stands(me, andorov);
        }
        ctx.clear_loot_recipient();
        self.reset(ctx);
        true
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Once the army marches, shed immunity and wade in.
        if !self.engaged && ctx.map_get_data(TYPE_RAJAXX) == ENCOUNTER_IN_PROGRESS {
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
            self.engaged = true;
        }
        // Out of combat it keeps whatever follow the General gave it on the march (or its evade
        // set). upstream: `CombatAI::UpdateAI` acts only on a victim.
        if ctx.victim().is_none() {
            return;
        }
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KALDOREI_CLEAVE)
            {
                self.cleave_ms = urand(5_000, 7_000);
            }
        } else {
            self.cleave_ms -= diff;
        }
        if self.strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KALDOREI_MORTAL_STRIKE)
            {
                self.strike_ms = urand(9_000, 13_000);
            }
        } else {
            self.strike_ms -= diff;
        }
    }
}

// ── npc_general_andorov (the Rajaxx-event escort leader) ────────────────────────────────────────
// upstream: boss_rajaxx.cpp `npc_general_andorovAI`. Summoned with his Kaldorei after Kurinnaxx
// falls, Andorov marches up to a parley spot and offers to lead the assault; on the player's word he
// advances to the battle line reciting his charge, then signals the instance to loose the Qiraji
// army (TYPE_RAJAXX IN_PROGRESS — the wave engine). He fights the waves (Aura of Command / Bash /
// Strike), turns to face and attack Rajaxx if the General closes, and once the army is beaten the
// instance flags him a quartermaster (vendor) before he withdraws. His killer gloats if it is
// Rajaxx. The `DialogueHelper` is modelled as a step timer paused between the two march legs.

const SAY_ANDOROV_INTRO_1: i32 = -1_509_004;
const SAY_ANDOROV_INTRO_2: i32 = -1_509_031;
const SAY_ANDOROV_INTRO_3: i32 = -1_509_003;
const SAY_ANDOROV_INTRO_4: i32 = -1_509_029;
const SAY_ANDOROV_ATTACK_START: i32 = -1_509_030;
const SAY_ANDOROV_DESPAWN: i32 = -1_509_032;
/// Rajaxx's line over Andorov's corpse. upstream: `SAY_KILLS_ANDOROV`, spoken by Rajaxx.
const SAY_RAJAXX_KILLS_ANDOROV: i32 = -1_509_016;

const SPELL_AURA_OF_COMMAND: u32 = 25_516;
const SPELL_ANDOROV_BASH: u32 = 25_515;
const SPELL_ANDOROV_STRIKE: u32 = 22_591;

const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
// upstream: Unit.h `UNIT_NPC_FLAG_VENDOR = 0x00000004` (0x80 is INNKEEPER).
const UNIT_NPC_FLAG_VENDOR: u32 = 0x0000_0004;

/// Andorov's march waypoints (the C++ `aAndorovMoveLocs`): 0→1→2 to the parley spot, then, once the
/// player sends him in, 3→4 to the battle line.
const ANDOROV_MOVE_LOCS: [(f32, f32, f32); 5] = [
    (-8701.51, 1561.80, 32.092),
    (-8718.66, 1577.69, 21.612),
    (-8876.97, 1651.96, 21.57),
    (-8882.15, 1602.77, 21.386),
    (-8940.45, 1550.69, 21.616),
];
/// The parley waypoint where he offers his gossip. upstream: `POINT_ID_MOVE_INTRO`.
const ANDOROV_POINT_PARLEY: u32 = 2;
/// The battle-line waypoint where his charge dialogue resumes. upstream: `POINT_ID_MOVE_ATTACK`.
const ANDOROV_POINT_BATTLE: u32 = 4;
/// Andorov attacks Rajaxx if the General closes within this range. upstream: the 50-yd
/// `MoveInLineOfSight` check.
const ANDOROV_RAJAXX_SIGHT: f32 = 50.0;
/// The gossip page he greets the raid with. upstream: `GOSSIP_TEXT_ID_INTRO`.
const GOSSIP_TEXT_ANDOROV_INTRO: u32 = 7883;
/// The "lead us to battle" option, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_START` (-3509000) in `boss_rajaxx.cpp`.
const GOSSIP_ITEM_ANDOROV_START: i32 = -3_509_000;
/// The "let me see your goods" option he offers once he turns quartermaster.
/// upstream: `GOSSIP_ITEM_TRADE` (-3509001) in `boss_rajaxx.cpp`.
const GOSSIP_ITEM_ANDOROV_TRADE: i32 = -3_509_001;
/// The instance signals Andorov (`CUSTOM_A`) that the army is beaten — turn vendor + withdraw.
const EVENT_RAJAXX_ARMY_DONE: u32 = 1;
/// Sentinel for an idle one-shot timer.
const ESCORT_TIMER_OFF: u32 = u32::MAX;

/// His intro dialogue (text, delay-to-next-ms). A `0` delay is a stop: the first three play on the
/// way in (the last pausing for the parley), the rest after he reaches the line, and the final line
/// looses the army. upstream: `aIntroDialogue` + `JustDidDialogueStep`.
const ANDOROV_DIALOGUE: [(i32, u32); 5] = [
    (SAY_ANDOROV_INTRO_1, 7_000),
    (SAY_ANDOROV_INTRO_2, 0),
    (SAY_ANDOROV_INTRO_3, 4_000),
    (SAY_ANDOROV_INTRO_4, 6_000),
    (SAY_ANDOROV_ATTACK_START, 0),
];

/// upstream: `npc_general_andorovAI`.
pub struct AndorovAi {
    point_id: u32,
    /// Countdown to the opening march (`OFF` once kicked). upstream: the `ANDOROV_MOVE` custom action.
    march_kick_ms: u32,
    /// The intro-dialogue cursor and its countdown (`OFF` while paused). upstream: `DialogueHelper`.
    dialogue_idx: usize,
    dialogue_ms: u32,
    /// Whether he has loosed the army (`SetData(TYPE_RAJAXX, IN_PROGRESS)`). upstream: implicit.
    started: bool,
    command_aura_ms: u32,
    bash_ms: u32,
    strike_ms: u32,
    /// Countdown to his withdrawal once the army is beaten (`OFF` until then). upstream: the
    /// `ANDOROV_DESPAWN` custom action (135 s).
    despawn_ms: u32,
    /// Whether the opening march has been kicked (survives the combat reset). upstream:
    /// `JustRespawned`'s one-shot `ResetTimer(ANDOROV_MOVE)`.
    kicked: bool,
}

impl Default for AndorovAi {
    fn default() -> Self {
        AndorovAi {
            point_id: 0,
            march_kick_ms: ESCORT_TIMER_OFF,
            dialogue_idx: 0,
            dialogue_ms: ESCORT_TIMER_OFF,
            started: false,
            command_aura_ms: urand(1_000, 3_000),
            bash_ms: urand(8_000, 11_000),
            strike_ms: urand(2_000, 5_000),
            despawn_ms: ESCORT_TIMER_OFF,
            kicked: false,
        }
    }
}

impl AndorovAi {
    /// Speaks dialogue line `idx` and arms its countdown to the next (or pauses on a `0` delay).
    /// upstream: `StartNextDialogueText`.
    fn say_dialogue(&mut self, ctx: &mut ScriptCtx<'_>, idx: usize) {
        if let Some(&(text, delay)) = ANDOROV_DIALOGUE.get(idx) {
            ctx.script_text(text, None);
            self.dialogue_idx = idx;
            self.dialogue_ms = if delay > 0 { delay } else { ESCORT_TIMER_OFF };
        }
    }
}

/// The rows General Andorov offers, given the Rajaxx encounter's state and his own npc flags —
/// `None` when he shows no menu at all.
///
/// The menu itself is unconditional; each row carries its own condition, and only an army already
/// on the march suppresses the whole thing. That distinction is the point: withholding the parley
/// row moves the vendor row from slot 1 to slot 0, so the row a click means is decided by the
/// `(sender, action)` it was added with, never by where it landed.
///
/// upstream: `GossipHello_npc_general_andorov`
/// (`classic/src/game/AI/ScriptDevAI/scripts/kalimdor/ruins_of_ahnqiraj/boss_rajaxx.cpp:279`)
fn andorov_gossip_rows(rajaxx: u32, npc_flags: u32) -> Option<Vec<GossipRowId>> {
    if rajaxx == ENCOUNTER_IN_PROGRESS {
        return None;
    }
    let mut rows: Vec<GossipRowId> = Vec::with_capacity(2);
    if rajaxx == ENCOUNTER_NOT_STARTED || rajaxx == ENCOUNTER_FAIL {
        rows.push(GossipRowId::new(
            gossip_icon::CHAT,
            GOSSIP_ITEM_ANDOROV_START,
            gossip_sender::MAIN,
            gossip_action::INFO_DEF + 1,
        ));
    }
    // He becomes the raid's quartermaster once the army is beaten, and the same menu then carries
    // his shop. upstream: the `HasFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_VENDOR)` row.
    if npc_flags & UNIT_NPC_FLAG_VENDOR != 0 {
        rows.push(GossipRowId::new(
            gossip_icon::VENDOR,
            GOSSIP_ITEM_ANDOROV_TRADE,
            gossip_sender::MAIN,
            gossip_action::TRADE,
        ));
    }
    Some(rows)
}

impl CreatureScript for AndorovAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.command_aura_ms = urand(1_000, 3_000);
        self.bash_ms = urand(8_000, 11_000);
        self.strike_ms = urand(2_000, 5_000);
        // Immune to the Qiraji until he leads the charge.
        if !self.started {
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
        }
        // Kick the opening march once, 5 s after he is summoned. upstream: `JustRespawned`.
        if !self.kicked {
            self.kicked = true;
            self.march_kick_ms = 5_000;
        }
    }

    fn reacts_to_sight(&self) -> bool {
        self.started
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // Once the army marches, charge Rajaxx if he closes. upstream: the `NPC_RAJAXX` sight check.
        if !self.started || who.entry() != NPC_RAJAXX {
            return;
        }
        let me_pos = ctx.position();
        if let Some(wp) = ctx.unit_position(who) {
            let d2 =
                (me_pos.0 - wp.0).powi(2) + (me_pos.1 - wp.1).powi(2) + (me_pos.2 - wp.2).powi(2);
            if d2 <= ANDOROV_RAJAXX_SIGHT * ANDOROV_RAJAXX_SIGHT {
                let me = ctx.me();
                ctx.start_attack(me, who);
            }
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, killer: ObjectGuid) {
        if killer.entry() == NPC_RAJAXX {
            ctx.script_text_by_entry(NPC_RAJAXX, SAY_RAJAXX_KILLS_ANDOROV);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The army is beaten — become a quartermaster, then withdraw. upstream: `ReceiveAIEvent`
        // `CUSTOM_A` → `SetFlag(GOSSIP | VENDOR)` + the 135 s despawn.
        if event == EVENT_RAJAXX_ARMY_DONE {
            ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
            ctx.set_npc_flag(UNIT_NPC_FLAG_VENDOR, true);
            self.despawn_ms = 135_000;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        let Some(rows) = andorov_gossip_rows(ctx.map_get_data(TYPE_RAJAXX), ctx.npc_flags()) else {
            return true;
        };
        ctx.send_gossip_menu_ids(player, GOSSIP_TEXT_ANDOROV_INTRO, &rows);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `GossipSelect_npc_general_andorov`.
        if action == gossip_action::INFO_DEF + 1 {
            // Advance to the battle line and begin the charge. upstream: `DoMoveToEventLocation`.
            ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
            ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
            if let Some(&(x, y, z)) = ANDOROV_MOVE_LOCS.get(3) {
                self.point_id = 3;
                ctx.move_to_point(x, y, z, 3);
            }
            self.say_dialogue(ctx, 0);
            ctx.close_gossip(player);
        }
        if action == gossip_action::TRADE {
            ctx.send_vendor_list(player);
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type != POINT_MOTION_TYPE {
            return;
        }
        match point_id {
            ANDOROV_POINT_PARLEY => {
                // Reached the parley spot — offer to lead the assault. upstream: the
                // `POINT_ID_MOVE_INTRO` arm's `SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`.
                ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
            }
            ANDOROV_POINT_BATTLE => {
                // At the line, resume the charge dialogue (the last lines loose the army).
                if self.point_id == ANDOROV_POINT_BATTLE {
                    self.point_id = 5;
                    self.say_dialogue(ctx, 2);
                }
            }
            _ => {
                let next = point_id + 1;
                if let Some(&(x, y, z)) = ANDOROV_MOVE_LOCS.get(next as usize) {
                    self.point_id = next;
                    ctx.move_to_point(x, y, z, next);
                }
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Opening march.
        if self.march_kick_ms != ESCORT_TIMER_OFF {
            if self.march_kick_ms <= diff {
                self.march_kick_ms = ESCORT_TIMER_OFF;
                // upstream: `HandleMove` — `SetWalk(false)` + `MovePoint(m_pointId, …)`.
                ctx.set_walk(false);
                if let Some(&(x, y, z)) = ANDOROV_MOVE_LOCS.first() {
                    self.point_id = 0;
                    ctx.move_to_point(x, y, z, 0);
                }
                // His guard falls in on him where it stands. upstream: `HandleMove` →
                // `DoInitializeFollowers` — every Kaldorei `MoveFollow(m_creature,
                // GetDistance(m_creature), GetAngle(m_creature))`.
                let me = ctx.me();
                for kaldorei in ctx.creatures_of_entry_on_map(NPC_KALDOREI_ELITE) {
                    ctx.creature_follow_from_where_it_stands(kaldorei, me);
                }
            } else {
                self.march_kick_ms -= diff;
            }
        }
        // Intro dialogue.
        if self.dialogue_ms != ESCORT_TIMER_OFF {
            if self.dialogue_ms <= diff {
                let next = self.dialogue_idx + 1;
                if let Some(&(text, delay)) = ANDOROV_DIALOGUE.get(next) {
                    ctx.script_text(text, None);
                    self.dialogue_idx = next;
                    self.dialogue_ms = if delay > 0 { delay } else { ESCORT_TIMER_OFF };
                    if text == SAY_ANDOROV_ATTACK_START {
                        ctx.map_set_data(TYPE_RAJAXX, ENCOUNTER_IN_PROGRESS);
                        self.started = true;
                    }
                } else {
                    self.dialogue_ms = ESCORT_TIMER_OFF;
                }
            } else {
                self.dialogue_ms -= diff;
            }
        }
        // Withdrawal after the army is beaten.
        if self.despawn_ms != ESCORT_TIMER_OFF {
            if self.despawn_ms <= diff {
                self.despawn_ms = ESCORT_TIMER_OFF;
                ctx.script_text(SAY_ANDOROV_DESPAWN, None);
                ctx.despawn_after(2_500);
            } else {
                self.despawn_ms -= diff;
            }
        }
        // Combat kit.
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.command_aura_ms <= diff {
            if ctx.cast(me, SPELL_AURA_OF_COMMAND) {
                self.command_aura_ms = urand(30_000, 45_000);
            }
        } else {
            self.command_aura_ms -= diff;
        }
        if self.bash_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_ANDOROV_BASH)
            {
                self.bash_ms = urand(12_000, 15_000);
            }
        } else {
            self.bash_ms -= diff;
        }
        if self.strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_ANDOROV_STRIKE)
            {
                self.strike_ms = urand(4_000, 6_000);
            }
        } else {
            self.strike_ms -= diff;
        }
    }
}

// ── instance_ruins_of_ahnqiraj (the AQ20 backbone) ──────────────────────────────────────────────
// upstream: ruins_of_ahnqiraj.cpp `instance_ruins_of_ahnqiraj`. Tracks the six encounter slots
// (Kurinnaxx / Rajaxx / Moam / Buru / Ayamiss / Ossirian) and remembers the bosses that need
// cross-actor lookup — Ossirian (his crystal-weakness), and the Rajaxx army (General Andorov, the
// colonel, two majors, four captains) for the wave event. Map 509. The bosses self-report their
// own IN_PROGRESS/DONE/FAIL via `map_set_data`; this is the structural state + actor backbone the
// crystal/wave logic builds on. (The Ossirian crystal-trigger list + the Rajaxx wave sequencing
// land with those bosses.)

// The encounter slots are 0 Kurinnaxx / 1 Rajaxx / 2 Moam / 3 Buru / 4 Ayamiss / 5 Ossirian
// (upstream `ruins_of_ahnqiraj.h`). Only the slots whose bosses are ported name a `TYPE_*` const
// (Rajaxx/Moam/Buru/Ayamiss); Kurinnaxx/Ossirian gain theirs with those bosses.
const AQ20_MAX_ENCOUNTER: usize = 6;
/// The Rajaxx (Qiraji army) encounter slot. upstream: `TYPE_RAJAXX`.
const TYPE_RAJAXX: u32 = 1;

const NPC_OSSIRIAN: u32 = 15_339;
/// Ossirian's yell once Kurinnaxx falls. upstream: `ruins_of_ahnqiraj.h` `SAY_OSSIRIAN_INTRO`.
const SAY_OSSIRIAN_INTRO: i32 = -1_509_022;
const NPC_KURINNAXX: u32 = 15_348;
const NPC_MOAM: u32 = 15_340;
const NPC_AYAMISS: u32 = 15_369;
const NPC_RAJAXX: u32 = 15_341;
const NPC_GENERAL_ANDOROV: u32 = 15_471;
const NPC_COLONEL_ZERRAN: u32 = 15_385;
const NPC_MAJOR_PAKKON: u32 = 15_388;
const NPC_MAJOR_YEGGETH: u32 = 15_386;
const NPC_CAPTAIN_XURREM: u32 = 15_390;
const NPC_CAPTAIN_DRENN: u32 = 15_389;
const NPC_CAPTAIN_TUUBID: u32 = 15_392;
const NPC_CAPTAIN_QEEZ: u32 = 15_391;

/// The Qiraji army waves, in order: each `(spawn_group id, Rajaxx yell)` pair. The first two waves
/// march in silently; the rest are heralded by Rajaxx. After all seven, the General himself wades
/// in. upstream: `aArmySortingParameters` (the `AQ20_*` string-ids resolved to these spawn groups)
/// + the `SAY_WAVE*` yells.
const AQ20_ARMY_WAVES: [(u32, i32); 7] = [
    (5_090_005, 0),                  // Captain Qeez
    (5_090_006, 0),                  // Captain Tuubid
    (5_090_007, -1_509_005),         // Captain Drenn (SAY_WAVE3)
    (5_090_008, -1_509_006),         // Captain Xurrem (SAY_WAVE4)
    (5_090_009, -1_509_007),         // Major Yeggeth (SAY_WAVE5)
    (5_090_010, -1_509_008),         // Major Pakkon (SAY_WAVE6)
    (AQ20_ZERRAN_GROUP, -1_509_009), // Colonel Zerran (SAY_WAVE7)
];
/// Colonel Zerran's spawn group — the last captain wave; its wipe sends Rajaxx charging in at
/// once. upstream: the `AQ20_ZERRAN` string-id checked in `OnCreatureGroupDespawn`.
const AQ20_ZERRAN_GROUP: u32 = 5_090_011;
/// Rajaxx's own spawn group, sent in as the final wave. upstream: spawn group `Rajaxx`.
const AQ20_RAJAXX_GROUP: u32 = 5_090_004;
/// Rajaxx's "the time of our retribution is at hand" charge, on the final wave. upstream: `SAY_INTRO`.
const SAY_RAJAXX_INTRO: i32 = -1_509_010;
/// The gap between army waves. Only the last (Zerran) wave short-circuits it — its wipe collapses
/// the clock (`on_creature_group_despawn`); the intermediate waves march on this timer alone.
/// upstream: `3 * MINUTE * IN_MILLISECONDS` + `OnCreatureGroupDespawn`'s `m_armyDelayTimer = 1`.
const AQ20_ARMY_WAVE_DELAY_MS: u32 = 3 * 60 * 1000;

/// Where the General and his four Kaldorei are summoned when Kurinnaxx dies. upstream:
/// `aAndorovSpawnLocs`.
const ANDOROV_SPAWN: (f32, f32, f32, f32) = (-8660.4, 1510.29, 32.449, 2.2184);
const KALDOREI_SPAWNS: [(f32, f32, f32, f32); 4] = [
    (-8655.84, 1509.78, 32.462, 2.33341),
    (-8657.39, 1506.28, 32.418, 2.33346),
    (-8660.96, 1504.9, 32.1567, 2.33306),
    (-8664.45, 1506.44, 32.0944, 2.33302),
];

/// The actors the instance keeps a guid for — the bosses + the Rajaxx army. upstream: the
/// `m_npcEntryGuidStore` set in `OnCreatureCreate`.
const AQ20_STORED_NPCS: [u32; 11] = [
    NPC_BURU,
    NPC_OSSIRIAN,
    NPC_RAJAXX,
    NPC_GENERAL_ANDOROV,
    NPC_COLONEL_ZERRAN,
    NPC_MAJOR_PAKKON,
    NPC_MAJOR_YEGGETH,
    NPC_CAPTAIN_XURREM,
    NPC_CAPTAIN_DRENN,
    NPC_CAPTAIN_TUUBID,
    NPC_CAPTAIN_QEEZ,
];

// ── mob_anubisath_guardian (the AQ20 elite trash) ────────────────────────────────────────────────
// upstream: ruins_of_ahnqirajScripts.cpp `mob_anubisath_guardianAI`. Each Anubisath Guardian rolls a
// random loadout on spawn — one of two damage spells, one of two AoEs, one of two spell reflections,
// one of two death throes (Enrage or Explode), and one of two summons — then fights with them, keeping
// up to four adds and triggering its death throe below 10% health.

/// The randomised ability pool. upstream: the `SPELL_*` / `NPC_*` enum of `mob_anubisath_guardian`.
const SPELL_ANUB_METEOR: u32 = 24_340;
const SPELL_ANUB_PLAGUE: u32 = 22_997;
const SPELL_ANUB_SHADOW_STORM: u32 = 26_546;
const SPELL_ANUB_THUNDER_CLAP: u32 = 26_554;
const SPELL_ANUB_REFLECT_ARFR: u32 = 13_022;
const SPELL_ANUB_REFLECT_FSSH: u32 = 19_595;
const SPELL_ANUB_ENRAGE: u32 = 8_599;
const SPELL_ANUB_EXPLODE: u32 = 25_698;
const SPELL_ANUB_SUMMON_SWARMGUARD: u32 = 17_430;
const SPELL_ANUB_SUMMON_WARRIOR: u32 = 17_431;
const EMOTE_ANUB_FRENZY: i32 = -1_000_002;
/// The guardian holds at most four live adds. upstream: the `m_uiSummonCount < 4` gate.
const ANUB_MAX_SUMMONS: u8 = 4;

/// A coin flip — the Rust form of upstream's `urand(0, 1) ? a : b`.
fn coin(heads: u32, tails: u32) -> u32 {
    if urand(0, 1) == 1 { heads } else { tails }
}

/// upstream: `mob_anubisath_guardianAI` — a randomised elite that reflects two schools (on aggro),
/// lands a damage spell + an `AoE` on timers, summons up to four adds, and at 10 % health either
/// enrages or explodes (whichever it rolled).
pub struct AnubisathGuardianAi {
    /// Meteor or Plague. upstream: `m_uiSpell1`.
    damage_spell: u32,
    /// Shadow Storm or Thunder Clap. upstream: `m_uiSpell2`.
    aoe_spell: u32,
    /// The spell reflection cast on aggro. upstream: `m_uiSpell3`.
    reflect_spell: u32,
    /// Enrage or Explode, fired once below 10 % health. upstream: `m_uiSpell4`.
    death_throe: u32,
    /// Summon Swarmguard or Summon Warrior. upstream: `m_uiSpell5`.
    summon_spell: u32,
    damage_ms: u32,
    aoe_ms: u32,
    summon_ms: u32,
    /// Live adds, capped at [`ANUB_MAX_SUMMONS`]. upstream: `m_uiSummonCount`.
    summons: u8,
    /// Whether the 10 %-health throe has fired (guards the whole block, as upstream's `m_bIsEnraged`
    /// — so a rolled Explode, which never sets it, re-fires each hit below the threshold).
    low_triggered: bool,
}

impl Default for AnubisathGuardianAi {
    fn default() -> Self {
        AnubisathGuardianAi {
            damage_spell: coin(SPELL_ANUB_METEOR, SPELL_ANUB_PLAGUE),
            aoe_spell: coin(SPELL_ANUB_SHADOW_STORM, SPELL_ANUB_THUNDER_CLAP),
            reflect_spell: coin(SPELL_ANUB_REFLECT_ARFR, SPELL_ANUB_REFLECT_FSSH),
            death_throe: coin(SPELL_ANUB_ENRAGE, SPELL_ANUB_EXPLODE),
            summon_spell: coin(SPELL_ANUB_SUMMON_SWARMGUARD, SPELL_ANUB_SUMMON_WARRIOR),
            damage_ms: 10_000,
            aoe_ms: 20_000,
            summon_ms: 10_000,
            summons: 0,
            low_triggered: false,
        }
    }
}

impl CreatureScript for AnubisathGuardianAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Re-roll the whole loadout on respawn. upstream: `Reset`.
        *self = AnubisathGuardianAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // The reflection shield goes up the moment it engages. upstream: `Aggro`.
        let me = ctx.me();
        ctx.cast(me, self.reflect_spell);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Throw the new add at the guardian's current target and count it. upstream: `JustSummoned`.
        if let Some(victim) = ctx.victim() {
            ctx.start_attack(summon, victim);
        }
        self.summons = self.summons.saturating_add(1);
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // A fallen add frees a summon slot. upstream: `SummonedCreatureDespawn` (death is the despawn
        // path for these temp adds).
        self.summons = self.summons.saturating_sub(1);
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, _amount: &mut u32) {
        // Below 10 % health it either enrages (once) or explodes. The health read is the PRE-hit
        // pool, as upstream's — `DealDamageMods` runs before `DealDamage` writes it — so the
        // threshold trips on the swing AFTER the one that crossed it. upstream: `DamageTaken` —
        // only the Enrage branch sets the guard, so a rolled Explode keeps detonating as it is hit.
        if self.low_triggered || ctx.health_pct() >= 0.10 {
            return;
        }
        if self.death_throe == SPELL_ANUB_ENRAGE {
            ctx.script_text(EMOTE_ANUB_FRENZY, None);
            let me = ctx.me();
            ctx.cast(me, self.death_throe);
            self.low_triggered = true;
        } else if let Some(victim) = ctx.victim() {
            ctx.cast(victim, self.death_throe);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        // Meteor or Plague. upstream: the `m_uiSpell1` timer.
        if self.damage_ms <= diff {
            if ctx.cast(victim, self.damage_spell) {
                self.damage_ms = 15_000;
            }
        } else {
            self.damage_ms -= diff;
        }
        // Shadow Storm or Thunder Clap. upstream: the `m_uiSpell2` timer.
        if self.aoe_ms <= diff {
            if ctx.cast(victim, self.aoe_spell) {
                self.aoe_ms = 15_000;
            }
        } else {
            self.aoe_ms -= diff;
        }
        // Summon another add while under the cap. upstream: the `m_uiSpell5` timer + count gate.
        if self.summon_ms <= diff {
            if self.summons < ANUB_MAX_SUMMONS {
                ctx.cast(victim, self.summon_spell);
            }
            self.summon_ms = 15_000;
        } else {
            self.summon_ms -= diff;
        }
    }
}

/// upstream: `instance_ruins_of_ahnqiraj` (`InstanceData` for map 509).
#[derive(Default)]
pub struct InstanceRuinsOfAhnqiraj {
    encounter: [u32; AQ20_MAX_ENCOUNTER],
    /// Stored boss / Rajaxx-army guids, by entry. upstream: `m_npcEntryGuidStore`.
    bosses: HashMap<u32, ObjectGuid>,
    /// The ring of Ossirian crystal-weakness triggers (a collection, not a single guid). upstream:
    /// `m_npcEntryGuidCollection[NPC_OSSIRIAN_TRIGGER]`.
    ossirian_triggers: Vec<ObjectGuid>,
    /// The next army wave to send (0..7; 7 is Rajaxx himself). upstream: `m_currentArmyWave`.
    army_wave: u8,
    /// Countdown to the next wave while the Rajaxx event runs (0 = no wave pending). upstream:
    /// `m_armyDelayTimer`.
    army_delay_ms: u32,
    /// Whether the General Andorov escort is currently fielded (summon queued or the General
    /// standing on the map) — cleared when he dies, so a later map entry can field the escort
    /// again. upstream: the `GetSingleCreatureFromStorage(NPC_GENERAL_ANDOROV)` liveness guard in
    /// `DoSpawnAndorovIfCan` (he is a `TEMPSPAWN_DEAD_DESPAWN` summon, so death removes him).
    andorov_present: bool,
    /// The live Buru Eggs, for the transform hatch relay. upstream: the eggs hearing the area
    /// `SPELL_BURU_TRANSFORM` via `SpellHit`.
    buru_eggs: Vec<ObjectGuid>,
    /// Wave-activation / yell effects queued for the map. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl InstanceRuinsOfAhnqiraj {
    /// Summons General Andorov and his four Kaldorei at the entrance — when Kurinnaxx falls, and
    /// again on any later map entry while no Andorov stands (a saved raid re-entered after a
    /// restart, or the General dead before the event started). upstream: `DoSpawnAndorovIfCan`.
    fn spawn_andorov(&mut self) {
        if self.andorov_present {
            return;
        }
        self.andorov_present = true;
        let summon = |entry: u32, (x, y, z, o): (f32, f32, f32, f32)| MapEffect::SummonCreatureAt {
            entry,
            position: Position {
                map: 509,
                zone: 0,
                x,
                y,
                z,
                orientation: o,
            },
            // Persistent (manual-despawn) — the escort stays through the event. upstream:
            // `TEMPSPAWN_DEAD_DESPAWN`.
            despawn_ms: 0,
        };
        self.pending
            .push(summon(NPC_GENERAL_ANDOROV, ANDOROV_SPAWN));
        for &loc in &KALDOREI_SPAWNS {
            self.pending.push(summon(NPC_KALDOREI_ELITE, loc));
        }
    }

    /// Sends the next Qiraji army wave into battle — or, once the seven captains have marched,
    /// Rajaxx himself. upstream: `DoSendNextArmyWave`.
    fn send_next_army_wave(&mut self) {
        if let Some(&(group_id, yell)) = AQ20_ARMY_WAVES.get(self.army_wave as usize) {
            self.pending
                .push(MapEffect::SetSpawnGroupInCombat { group_id });
            if yell != 0 {
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: NPC_RAJAXX,
                    text_id: yell,
                });
            }
            self.army_delay_ms = AQ20_ARMY_WAVE_DELAY_MS;
        } else {
            // Past the last captain wave: the General charges in, and the wave clock stops.
            self.pending.push(MapEffect::SetSpawnGroupInCombat {
                group_id: AQ20_RAJAXX_GROUP,
            });
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_RAJAXX,
                text_id: SAY_RAJAXX_INTRO,
            });
            self.army_delay_ms = 0;
        }
        self.army_wave = self.army_wave.saturating_add(1);
    }
}

impl MapScript for InstanceRuinsOfAhnqiraj {
    /// upstream: `instance_ruins_of_ahnqiraj::IsEncounterInProgress` — any slot `IN_PROGRESS`. (The
    /// declaration in `ruins_of_ahnqiraj.h` carries a stale "not active in AQ20" comment; the
    /// definition overrides and walks the array like every other raid, so it is ported as written.)
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter.contains(&ENCOUNTER_IN_PROGRESS)
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
        // Andorov's signal that the Qiraji army should march starts the wave clock and sends the
        // first wave at once. upstream: `SetData(TYPE_RAJAXX, IN_PROGRESS)` → `DoSortArmyWaves`.
        if kind == TYPE_RAJAXX && value == ENCOUNTER_IN_PROGRESS {
            self.army_wave = 0;
            self.send_next_army_wave();
        }
        // Kurinnaxx's fall summons the General Andorov escort to rally the assault, and Ossirian
        // yells across the ruins. upstream: `SetData(TYPE_KURINNAXX, DONE)` →
        // `DoSpawnAndorovIfCan` + `DoScriptText(SAY_OSSIRIAN_INTRO, ossirian)`.
        if kind == TYPE_KURINNAXX && value == ENCOUNTER_DONE {
            self.spawn_andorov();
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_OSSIRIAN,
                text_id: SAY_OSSIRIAN_INTRO,
            });
        }
        // An Ossirian wipe sweeps the crystals his fight bloomed, so a re-pull does not bloom on
        // top of them. Upstream gates this sweep on `type == FAIL` rather than `data == FAIL`, so
        // it never runs; fixed here, see UPSTREAM_BUGS.md (An Ossirian wipe never clears his
        // crystals). Upstream keeps the first stored crystal, the pre-pull one; the port blooms
        // all of them in combat, so all go. upstream: `SetData`'s `TYPE_OSSIRIAN` arm (:222-237).
        if kind == TYPE_OSSIRIAN && value == ENCOUNTER_FAIL {
            self.pending.push(MapEffect::DespawnGameObject {
                entry: GO_OSSIRIAN_CRYSTAL,
            });
        }
        // Buru's 20% transform hatches every remaining egg: relay it to each live egg. upstream:
        // the `SPELL_BURU_TRANSFORM` area cast heard by `npc_buru_eggAI::SpellHit`.
        if kind == DATA_BURU_TRANSFORMED {
            for &egg in &self.buru_eggs {
                self.pending.push(MapEffect::NotifyCreature {
                    target: egg,
                    sender: ObjectGuid::EMPTY,
                    event: EVENT_BURU_EGG_HATCH,
                });
            }
        }
    }

    fn update(&mut self, diff: u32) {
        // While the army marches, send the next wave when its timer runs out. upstream:
        // `instance::Update` ticking `m_armyDelayTimer`.
        if self.encounter.get(TYPE_RAJAXX as usize).copied() == Some(ENCOUNTER_IN_PROGRESS)
            && self.army_delay_ms > 0
        {
            if self.army_delay_ms <= diff {
                self.send_next_army_wave();
            } else {
                self.army_delay_ms -= diff;
            }
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        if entry == NPC_OSSIRIAN_TRIGGER {
            self.ossirian_triggers.push(guid);
        } else if entry == NPC_BURU_EGG {
            self.buru_eggs.push(guid);
        } else if AQ20_STORED_NPCS.contains(&entry) {
            if entry == NPC_GENERAL_ANDOROV {
                self.andorov_present = true;
            }
            self.bosses.insert(entry, guid);
        }
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {
        // Re-field the General Andorov escort whenever a player enters with Kurinnaxx down and no
        // Andorov standing — a saved raid re-entered after a restart, or the General dead before
        // the event started. upstream: `OnPlayerEnter` → `DoSpawnAndorovIfCan`.
        if self.get_data(TYPE_KURINNAXX) == ENCOUNTER_DONE {
            self.spawn_andorov();
        }
    }

    /// A boss that evades fails its encounter, and so does Rajaxx or any of his captains: the army
    /// event stops and Andorov offers to start it again. upstream: `OnCreatureEvade`.
    fn on_creature_evade(&mut self, entry: u32, _guid: ObjectGuid) {
        let kind = match entry {
            NPC_KURINNAXX => TYPE_KURINNAXX,
            NPC_MOAM => TYPE_MOAM,
            NPC_BURU => TYPE_BURU,
            NPC_AYAMISS => TYPE_AYAMISS,
            NPC_OSSIRIAN => TYPE_OSSIRIAN,
            NPC_RAJAXX | NPC_COLONEL_ZERRAN | NPC_MAJOR_PAKKON | NPC_MAJOR_YEGGETH
            | NPC_CAPTAIN_XURREM | NPC_CAPTAIN_DRENN | NPC_CAPTAIN_TUUBID | NPC_CAPTAIN_QEEZ => {
                TYPE_RAJAXX
            }
            _ => return,
        };
        self.set_data(kind, ENCOUNTER_FAIL);
    }

    fn on_creature_group_despawn(&mut self, group_id: u32, _worldstate_condition: u32) {
        // Wiping the last (Zerran) wave sends Rajaxx charging in at once — the 3-min wave clock
        // collapses. upstream: `OnCreatureGroupDespawn` (`AQ20_ZERRAN`) → `m_armyDelayTimer = 1`.
        if group_id == AQ20_ZERRAN_GROUP && self.get_data(TYPE_RAJAXX) == ENCOUNTER_IN_PROGRESS {
            self.army_delay_ms = 1;
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // The dead General despawns (`TEMPSPAWN_DEAD_DESPAWN`), so the next map entry may field a
        // fresh escort. upstream: the storage lookup failing once his corpse is gone.
        if entry == NPC_GENERAL_ANDOROV {
            self.andorov_present = false;
        }
        // A dead egg exploded/hatched on its own — it no longer hears the transform. upstream:
        // the dead egg's `ForcedDespawn` removing it from the area cast's reach.
        if entry == NPC_BURU_EGG {
            self.buru_eggs.retain(|&egg| egg != guid);
        }
        // Rajaxx's fall ends the army event and sends Andorov to quartermaster. upstream:
        // `OnCreatureDeath(NPC_RAJAXX)` → `SetData(TYPE_RAJAXX, DONE)` → Andorov `CUSTOM_A`.
        if entry == NPC_RAJAXX {
            if let Some(slot) = self.encounter.get_mut(TYPE_RAJAXX as usize) {
                *slot = ENCOUNTER_DONE;
            }
            self.army_delay_ms = 0;
            if let Some(&andorov) = self.bosses.get(&NPC_GENERAL_ANDOROV) {
                self.pending.push(MapEffect::NotifyCreature {
                    target: andorov,
                    sender: ObjectGuid::EMPTY,
                    event: EVENT_RAJAXX_ARMY_DONE,
                });
            }
        }
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        self.bosses.get(&kind).copied()
    }

    fn select_guids(&self, kind: u32) -> Vec<ObjectGuid> {
        if kind == NPC_OSSIRIAN_TRIGGER {
            self.ossirian_triggers.clone()
        } else {
            Vec::new()
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }

    fn persisted_state(&self) -> Option<Vec<u32>> {
        Some(self.encounter.to_vec())
    }

    fn restore_state(&mut self, slots: &[u32]) {
        for (slot, &value) in self.encounter.iter_mut().zip(slots) {
            *slot = value;
        }
    }
}

#[cfg(test)]
mod aq20_instance_tests {
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};

    use super::{
        AQ20_ARMY_WAVE_DELAY_MS, AQ20_RAJAXX_GROUP, AQ20_ZERRAN_GROUP, BuruAi,
        DATA_BURU_TRANSFORMED, EVENT_BURU_EGG_HATCH, GO_OSSIRIAN_CRYSTAL, InstanceRuinsOfAhnqiraj,
        MoamAi, NPC_BURU, NPC_BURU_EGG, NPC_CAPTAIN_QEEZ, NPC_GENERAL_ANDOROV, NPC_OSSIRIAN,
        NPC_SAND_VORTEX, OssirianAi, SPELL_ARCANE_ERUPTION, SPELL_CREEPING_PLAGUE, TYPE_KURINNAXX,
        TYPE_MOAM, TYPE_OSSIRIAN, TYPE_RAJAXX, andorov_gossip_rows,
    };
    use world_core::scripts::ENCOUNTER_FAIL;

    /// Moam resets to an empty mana pool, and his Arcane Eruption (25672, 25000 mana) only goes off
    /// once he holds the mana for it — then spends it. Before, his Reset left the spawn-time full
    /// pool and creature casts ignored power, so the raid took the eruption on the first combat
    /// tick and every 5 s after.
    /// upstream: `boss_moam.cpp` `Reset` (`SetPower(POWER_MANA, 0)`) and `MOAM_ARCANE_ERUPTION`
    /// (`DoCastSpellIfCan` failing `SPELL_FAILED_NO_POWER` until 25000 mana).
    #[tokio::test]
    async fn moam_erupts_only_once_he_has_the_mana() {
        // Arrange — Moam (max mana 26200) spawns with a full pool.
        let mut eruption = world_core::spells::SpellTemplate::test_zeroed();
        eruption.id = SPELL_ARCANE_ERUPTION;
        eruption.mana_cost = 25_000;
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([eruption]);
        let player = map.spawn_player();
        let moam = map.spawn_scripted(15_340, Box::<MoamAi>::default(), |creature| {
            // `creature_template` 15340: unitclass 2 (paladin), so his pool IS mana.
            creature.unit_class = 2;
            creature.power_type = 0;
            creature.max_mana = 26_200;
            creature.mana = 26_200;
        });
        let mana = |map: &mut world_core::world::testkit::ScriptHarness| {
            map.creature(moam).map_or(u32::MAX, |c| c.mana)
        };
        assert_eq!(mana(&mut map), 0, "Reset empties his pool");
        map.engage(moam, player);

        // Act / Assert — one short of the cost: no eruption.
        if let Some(creature) = map.creature_mut(moam) {
            creature.mana = 24_999;
        }
        map.update(moam, 500);
        assert_eq!(mana(&mut map), 24_999, "no eruption below 25000 mana");

        // Act / Assert — enough mana: he erupts and spends it.
        if let Some(creature) = map.creature_mut(moam) {
            creature.mana = 26_000;
        }
        map.update(moam, 500);
        assert_eq!(mana(&mut map), 1_000, "the eruption spends 25000 mana");
    }

    fn origin() -> Position {
        Position {
            map: 509,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// Counts the creature summons queued by a batch of effects.
    fn summon_count(effects: &[MapEffect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureAt { .. }))
            .count()
    }

    #[test]
    fn a_stored_boss_is_found_by_entry_and_its_slot_round_trips() {
        // Arrange
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        let ossirian = ObjectGuid::from_raw(0x99);

        // Act
        aq.on_creature_create(NPC_OSSIRIAN, ossirian, origin());
        aq.set_data(TYPE_MOAM, ENCOUNTER_DONE);

        // Assert
        assert_eq!(aq.select_guid(NPC_OSSIRIAN), Some(ossirian));
        assert_eq!(aq.get_data(TYPE_MOAM), ENCOUNTER_DONE);
    }

    /// A wipe on the Qiraji army — Rajaxx or any captain evading — fails the event: the wave clock
    /// stops, and Andorov offers to start it again. Left `IN_PROGRESS`, the clock kept zone-pulling
    /// the remaining waves into a raid running back, and Andorov's menu stayed empty.
    /// upstream: `ruins_of_ahnqiraj.cpp` `OnCreatureEvade` (`NPC_RAJAXX` … `NPC_CAPTAIN_QEEZ` →
    /// `SetData(TYPE_RAJAXX, FAIL)`) and `Update` (waves only while `IN_PROGRESS`).
    #[test]
    fn an_army_wipe_fails_the_rajaxx_event_and_stops_the_waves() {
        // Arrange — the army is marching.
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        aq.set_data(TYPE_RAJAXX, ENCOUNTER_IN_PROGRESS);
        let _ = aq.take_effects();

        // Act — the first wave's captain evades home.
        aq.on_creature_evade(NPC_CAPTAIN_QEEZ, ObjectGuid::from_raw(0x51));
        aq.update(AQ20_ARMY_WAVE_DELAY_MS);

        // Assert
        assert_eq!(aq.get_data(TYPE_RAJAXX), ENCOUNTER_FAIL);
        assert!(
            activated_groups(&aq.take_effects()).is_empty(),
            "no wave marches once the event failed"
        );
        assert!(
            andorov_gossip_rows(aq.get_data(TYPE_RAJAXX), 0).is_some(),
            "Andorov offers the start again"
        );
    }

    /// Buru's Creeping Plague is held back until his 20% transform, then fires at once and every
    /// 6 s. upstream: `boss_buru.cpp` `AddCombatAction(BURU_CREEPING_PLAGUE, true)` (added
    /// disabled) and the phase-2 transition's `ResetCombatAction(BURU_CREEPING_PLAGUE, 0)`.
    #[tokio::test]
    async fn buru_spreads_creeping_plague_only_after_his_transform() {
        // Arrange — 20512 as a self-applied marker aura, so a landed cast shows on him.
        let mut plague = world_core::spells::SpellTemplate::test_zeroed();
        plague.id = SPELL_CREEPING_PLAGUE;
        plague.effect = [6, 0, 0];
        plague.implicit_target_a = [1, 0, 0];
        plague.apply_aura = [22, 0, 0];
        plague.misc_value = [1, 0, 0];
        plague.base_dice = [1, 0, 0];
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([plague]);
        let player = map.spawn_player();
        let buru = map.spawn_scripted(NPC_BURU, Box::<BuruAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        map.engage(buru, player);

        // Act / Assert — the egg phase: no plague however long it runs.
        for _ in 0..4 {
            map.update(buru, 6_000);
        }
        assert!(
            map.aura_casters(buru, SPELL_CREEPING_PLAGUE).is_empty(),
            "no plague before the transform"
        );

        // Act / Assert — below 20% he transforms and the plague starts at once.
        if let Some(creature) = map.creature_mut(buru) {
            creature.health = creature.max_health / 10;
        }
        map.update(buru, 100);
        assert_eq!(map.aura_casters(buru, SPELL_CREEPING_PLAGUE), vec![buru]);
    }

    /// Buru calls out every prey he fixes on — the pull's attacker, then each fresh random target —
    /// and swings at it at once. upstream: `boss_buru.cpp` `Aggro` (`DoScriptText(EMOTE_TARGET,
    /// m_creature, who)`) and `DoAttackNewTarget` (`AddThreat(1e6)` + `AttackStart(target)` +
    /// `DoScriptText(EMOTE_TARGET, m_creature, target)`).
    #[tokio::test]
    async fn buru_announces_and_attacks_each_new_prey() {
        /// `SMSG_MESSAGECHAT`.
        const SMSG_MESSAGECHAT: u16 = 0x0096;
        let chats = |map: &mut world_core::world::testkit::ScriptHarness, who| {
            map.sent_opcodes(who)
                .into_iter()
                .filter(|&opcode| opcode == SMSG_MESSAGECHAT)
                .count()
        };
        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(509, 1)
            .with_script_texts([(super::EMOTE_BURU_TARGET, "%s sets eyes on $n!")]);
        let player = map.spawn_player();
        let buru = map.spawn_scripted(NPC_BURU, Box::<BuruAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        let _ = map.sent_opcodes(player);

        // Act — the pull.
        map.engage(buru, player);

        // Assert — the aggro emote at the puller, then the one at the locked prey.
        assert_eq!(chats(&mut map, player), 2, "two emotes on the pull");
        assert_eq!(map.victim(buru), Some(player));

        // Act — an egg bursts beside him.
        map.dispatch(buru, |script, ctx| {
            script.on_notify(ctx, ObjectGuid::EMPTY, super::EVENT_BURU_NEW_TARGET);
        });

        // Assert
        assert_eq!(chats(&mut map, player), 1, "the new prey is announced");
        assert_eq!(map.victim(buru), Some(player));
    }

    /// Each Sand Vortex Ossirian summons roams within 100 yd of the crystal centre, carrying its
    /// Sand Storm through the arena. upstream: `boss_ossirian.cpp` `JustSummoned(NPC_SAND_VORTEX)`
    /// (`CastSpell(SPELL_SAND_STORM)` + `MoveRandomAroundPoint(aCrystalSpawnPos, 100.0f)`).
    #[tokio::test]
    async fn ossirians_sand_vortices_roam_the_arena() {
        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new().with_map_id(509, 1);
        let ossirian = map.spawn_scripted(NPC_OSSIRIAN, Box::<OssirianAi>::default(), |_| {});
        let vortex = map.spawn_creature(NPC_SAND_VORTEX, |_| {});

        // Act
        map.dispatch(ossirian, |script, ctx| {
            script.on_summoned(ctx, vortex, NPC_SAND_VORTEX);
        });

        // Assert
        assert_eq!(
            map.wander_area(vortex),
            Some((-9_355.75, 1_905.43, 85.55, 100.0))
        );
    }

    /// Collects the spawn groups driven into combat by a batch of effects, in order.
    fn activated_groups(effects: &[MapEffect]) -> Vec<u32> {
        effects
            .iter()
            .filter_map(|effect| {
                if let MapEffect::SetSpawnGroupInCombat { group_id } = effect {
                    Some(*group_id)
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn the_rajaxx_event_marches_seven_waves_then_the_general() {
        // Arrange
        let mut aq = InstanceRuinsOfAhnqiraj::default();

        // Act: starting the event sends the first captain wave at once.
        aq.set_data(TYPE_RAJAXX, ENCOUNTER_IN_PROGRESS);
        let first = activated_groups(&aq.take_effects());

        // Assert: Qeez's group marches first.
        assert_eq!(first, vec![5_090_005]);

        // Act: each elapsed wave timer sends the next group; the eighth is Rajaxx himself.
        let mut groups = Vec::new();
        for _ in 0..7 {
            aq.update(AQ20_ARMY_WAVE_DELAY_MS);
            groups.extend(activated_groups(&aq.take_effects()));
        }

        // Assert: the six remaining captains, then the General; the clock then stops.
        assert_eq!(
            groups,
            vec![
                5_090_006,
                5_090_007,
                5_090_008,
                5_090_009,
                5_090_010,
                5_090_011,
                AQ20_RAJAXX_GROUP,
            ]
        );
        aq.update(AQ20_ARMY_WAVE_DELAY_MS);
        assert!(activated_groups(&aq.take_effects()).is_empty());
    }

    #[test]
    fn a_restarted_raid_re_fields_andorov_on_the_next_player_entry() {
        // Arrange — a saved raid with Kurinnaxx down, freshly restored after a restart.
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        aq.restore_state(&[ENCOUNTER_DONE, 0, 0, 0, 0, 0]);

        // Act — a player enters the instance.
        aq.on_player_enter(ObjectGuid::from_raw(1), &|_| 0);

        // Assert — the General and his four Kaldorei are summoned.
        assert_eq!(summon_count(&aq.take_effects()), 5);
    }

    /// Kurinnaxx's fall makes Ossirian yell across the ruins, alongside fielding Andorov.
    /// upstream: `ruins_of_ahnqiraj.cpp` `SetData(TYPE_KURINNAXX, DONE)` →
    /// `DoScriptText(SAY_OSSIRIAN_INTRO, ossirian)`.
    #[test]
    fn ossirian_yells_when_kurinnaxx_falls() {
        // Arrange
        let mut aq = InstanceRuinsOfAhnqiraj::default();

        // Act
        aq.set_data(TYPE_KURINNAXX, ENCOUNTER_DONE);

        // Assert
        assert!(aq.take_effects().contains(&MapEffect::MonsterScriptText {
            entry: NPC_OSSIRIAN,
            text_id: super::SAY_OSSIRIAN_INTRO,
        }));
    }

    /// An Ossirian wipe clears the crystals his fight bloomed, so a re-pull does not bloom its
    /// five on top of the last attempt's. Upstream means to (its `TYPE_OSSIRIAN` arm sweeps the
    /// crystal store on FAIL) but gates the sweep on `type == FAIL` instead of `data == FAIL`, so it
    /// never runs; fixed here, see `UPSTREAM_BUGS.md` (An Ossirian wipe never clears his crystals).
    /// upstream: `ruins_of_ahnqiraj.cpp` `instance_ruins_of_ahnqiraj::SetData` (:222-237)
    #[test]
    fn an_ossirian_wipe_sweeps_his_crystals() {
        // Arrange
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        aq.set_data(TYPE_OSSIRIAN, ENCOUNTER_IN_PROGRESS);
        let _ = aq.take_effects();

        // Act
        aq.set_data(TYPE_OSSIRIAN, ENCOUNTER_FAIL);

        // Assert
        assert!(
            aq.take_effects().contains(&MapEffect::DespawnGameObject {
                entry: GO_OSSIRIAN_CRYSTAL
            }),
            "the wipe must sweep the bloomed crystals"
        );
    }

    #[test]
    fn andorov_is_not_duplicated_while_he_stands_but_returns_after_he_dies() {
        // Arrange — Kurinnaxx falls with the raid inside: the escort is fielded once and lands.
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        aq.set_data(TYPE_KURINNAXX, ENCOUNTER_DONE);
        assert_eq!(summon_count(&aq.take_effects()), 5);
        let andorov = ObjectGuid::from_raw(0x42);
        aq.on_creature_create(NPC_GENERAL_ANDOROV, andorov, origin());

        // Act / Assert — a player entering while he stands summons nothing.
        aq.on_player_enter(ObjectGuid::from_raw(1), &|_| 0);
        assert_eq!(summon_count(&aq.take_effects()), 0);

        // Act / Assert — after he dies, the next entry fields the escort again.
        aq.on_creature_death(NPC_GENERAL_ANDOROV, andorov);
        aq.on_player_enter(ObjectGuid::from_raw(1), &|_| 0);
        assert_eq!(summon_count(&aq.take_effects()), 5);
    }

    #[test]
    fn wiping_the_last_wave_sends_rajaxx_immediately() {
        // Arrange — march all seven captain waves out (the last is Zerran's).
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        aq.set_data(TYPE_RAJAXX, ENCOUNTER_IN_PROGRESS);
        for _ in 0..6 {
            aq.update(AQ20_ARMY_WAVE_DELAY_MS);
        }
        let _ = aq.take_effects();

        // Act — the Zerran wave empties; the collapsed clock elapses on the next tick.
        aq.on_creature_group_despawn(AQ20_ZERRAN_GROUP, 0);
        aq.update(1);

        // Assert — Rajaxx's own group charges without waiting out the 3-minute clock.
        assert_eq!(
            activated_groups(&aq.take_effects()),
            vec![AQ20_RAJAXX_GROUP]
        );
    }

    #[test]
    fn kurinnaxx_sand_trap_chain_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — 26524's script effect must chain into the trap summon (25648); without it
        // the whole ability is a no-op cast. The landed trap GO (180647) has no AI of its own:
        // Kurinnaxx springs it.
        assert!(
            registry.spell_script(super::SPELL_SANDTRAP).is_some(),
            "Sand Trap (26524) must make its target summon the trap GO"
        );
        assert!(
            registry.gameobject_script(180_647).is_none(),
            "the landed Sand Trap (180647) does not fire itself; Kurinnaxx springs it"
        );
    }

    #[test]
    fn moam_mana_fiend_fanout_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — 25684 is script-effect-only; unbound, Moam summons zero Mana Fiends and
        // the Energize counterplay is dead.
        assert!(
            registry
                .spell_script(super::SPELL_SUMMON_MANAFIENDS)
                .is_some(),
            "Summon Mana Fiends (25684) must fan out 25681/25682/25683"
        );
    }

    #[test]
    fn ossirian_crystal_weakness_chain_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — the crystal click drives the trigger's random weakness cast; unbound,
        // Supreme can never be stripped.
        assert!(
            registry.go_use_script(180_619).is_some(),
            "the Ossirian Crystal (180619) must have its trigger cast a weakness"
        );
    }

    #[test]
    fn burus_transform_hatches_only_the_remaining_eggs() {
        // Arrange — two eggs stand; one is destroyed during the egg phase.
        let mut aq = InstanceRuinsOfAhnqiraj::default();
        let broken = ObjectGuid::from_raw(0x10);
        let intact = ObjectGuid::from_raw(0x11);
        aq.on_creature_create(NPC_BURU_EGG, broken, origin());
        aq.on_creature_create(NPC_BURU_EGG, intact, origin());
        aq.on_creature_death(NPC_BURU_EGG, broken);

        // Act — Buru transforms at 20%.
        aq.set_data(DATA_BURU_TRANSFORMED, 1);

        // Assert — only the still-standing egg is told to hatch.
        let hatched: Vec<ObjectGuid> = aq
            .take_effects()
            .iter()
            .filter_map(|e| match e {
                MapEffect::NotifyCreature { target, event, .. }
                    if *event == EVENT_BURU_EGG_HATCH =>
                {
                    Some(*target)
                }
                _ => None,
            })
            .collect();
        assert_eq!(hatched, vec![intact]);
    }
}

#[cfg(test)]
mod andorov_gossip_tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
        gossip_action, gossip_icon, gossip_sender,
    };

    use super::{
        GOSSIP_ITEM_ANDOROV_START, GOSSIP_ITEM_ANDOROV_TRADE, UNIT_NPC_FLAG_GOSSIP,
        UNIT_NPC_FLAG_VENDOR, andorov_gossip_rows,
    };

    /// The quartermaster row is a *second* row, not a replacement: with the vendor flag set he
    /// offers both, without it only the parley.
    ///
    /// Mutation: deleting the `npc_flags & UNIT_NPC_FLAG_VENDOR` arm from `andorov_gossip_rows`
    /// fails this test, `the_quartermaster_row_is_a_vendor_row_not_a_chat_row`,
    /// `the_quartermaster_row_survives_the_parley_rows_absence` and
    /// `a_withheld_parley_row_does_not_renumber_the_shop` — and nothing else in the workspace.
    ///
    /// upstream: `GossipHello_npc_general_andorov`'s two `ADD_GOSSIP_ITEM_ID`s
    /// (`boss_rajaxx.cpp:287`, `:290`).
    #[test]
    fn the_vendor_flag_adds_a_second_row_beside_the_parley() {
        // Arrange / Act — the shop row appears only once he flips to a vendor.
        let before = andorov_gossip_rows(ENCOUNTER_NOT_STARTED, UNIT_NPC_FLAG_GOSSIP)
            .expect("a menu is sent while the army has not marched");
        let after = andorov_gossip_rows(
            ENCOUNTER_NOT_STARTED,
            UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_VENDOR,
        )
        .expect("a menu is sent while the army has not marched");

        // Assert
        assert_eq!(
            before.iter().map(|row| row.text_id).collect::<Vec<_>>(),
            vec![GOSSIP_ITEM_ANDOROV_START],
            "without the vendor flag he offers only the charge",
        );
        assert_eq!(
            after.iter().map(|row| row.text_id).collect::<Vec<_>>(),
            vec![GOSSIP_ITEM_ANDOROV_START, GOSSIP_ITEM_ANDOROV_TRADE],
            "with it, the shop row joins the charge — it does not replace it",
        );
    }

    /// The shop row is a *shop* row: it wears the brown bag and routes to `GOSSIP_ACTION_TRADE`, so
    /// the client draws it as merchandise and the select handler opens the vendor window instead of
    /// mistaking it for one more line of dialogue.
    ///
    /// Mutation: changing `gossip_icon::VENDOR` to `gossip_icon::CHAT` in `andorov_gossip_rows`
    /// fails this test and only this test — which is why the icon is asserted here rather than the
    /// row's mere presence.
    ///
    /// upstream: `ADD_GOSSIP_ITEM_ID(GOSSIP_ICON_VENDOR, GOSSIP_ITEM_TRADE, GOSSIP_SENDER_MAIN,
    /// GOSSIP_ACTION_TRADE)` (`boss_rajaxx.cpp:290`).
    #[test]
    fn the_quartermaster_row_is_a_vendor_row_not_a_chat_row() {
        // Arrange / Act
        let rows = andorov_gossip_rows(ENCOUNTER_DONE, UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_VENDOR)
            .expect("a beaten army still leaves him standing as quartermaster");

        // Assert
        let shop = rows
            .iter()
            .find(|row| row.text_id == GOSSIP_ITEM_ANDOROV_TRADE)
            .expect("the shop row is offered");
        assert_eq!(shop.icon, gossip_icon::VENDOR, "brown bag, not chat bubble");
        assert_eq!(shop.action, gossip_action::TRADE);
        assert_eq!(shop.sender, gossip_sender::MAIN);
    }

    /// Once the charge is over the parley row is gone but the shop row stays — and lands in the slot
    /// the parley row used to hold. A handler that read the *index* would take that click for "lead
    /// us to battle"; the row's action is what says otherwise.
    ///
    /// Mutation: gating the whole menu on the parley condition (the divergence this change removed)
    /// fails this test, `a_withheld_parley_row_does_not_renumber_the_shop` and
    /// `the_quartermaster_row_is_a_vendor_row_not_a_chat_row` — three tests, nothing else.
    #[test]
    fn the_quartermaster_row_survives_the_parley_rows_absence() {
        // Arrange / Act — DONE is neither NOT_STARTED nor FAIL, so the charge row is withheld.
        let rows = andorov_gossip_rows(ENCOUNTER_DONE, UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_VENDOR)
            .expect("the menu is still sent");

        // Assert
        assert_eq!(rows.len(), 1, "only the shop row is offered");
        assert_eq!(
            rows.first().map(|row| row.text_id),
            Some(GOSSIP_ITEM_ANDOROV_TRADE),
        );
    }

    /// The same row, at two different wire slots, keeps one action. This is the shape that makes
    /// index-routing wrong rather than merely inelegant.
    #[test]
    fn a_withheld_parley_row_does_not_renumber_the_shop() {
        // Arrange / Act
        let flags = UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_VENDOR;
        let with_parley = andorov_gossip_rows(ENCOUNTER_FAIL, flags).expect("menu sent");
        let without_parley = andorov_gossip_rows(ENCOUNTER_DONE, flags).expect("menu sent");

        // Assert — slot 1 in one menu, slot 0 in the other, the same action either way.
        let shop_at_1 = with_parley
            .get(1)
            .expect("the shop row follows the parley row");
        let shop_at_0 = without_parley
            .first()
            .expect("the shop row stands alone once the parley row is withheld");
        assert_eq!(shop_at_1.text_id, GOSSIP_ITEM_ANDOROV_TRADE);
        assert_eq!(shop_at_0.text_id, GOSSIP_ITEM_ANDOROV_TRADE);
        assert_eq!(shop_at_1.action, shop_at_0.action);
        assert_eq!(shop_at_1.action, gossip_action::TRADE);
    }

    /// An army already on the march gets no menu at all — upstream returns before adding a single
    /// row, so not even the quartermaster line is offered mid-charge.
    ///
    /// Mutation: dropping the `ENCOUNTER_IN_PROGRESS` early return fails this test alone.
    ///
    /// upstream: `if (instance->GetData(TYPE_RAJAXX) == IN_PROGRESS) return true;`
    /// (`boss_rajaxx.cpp:283`).
    #[test]
    fn a_marching_army_suppresses_the_whole_menu() {
        // Arrange / Act / Assert
        assert!(
            andorov_gossip_rows(
                ENCOUNTER_IN_PROGRESS,
                UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_VENDOR,
            )
            .is_none(),
            "mid-charge he shows nothing, vendor flag or not",
        );
    }
}

#[cfg(test)]
mod larva_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{AyamissAi, NPC_AYAMISS_LARVA};

    /// Ayamiss the Hunter.
    const NPC_AYAMISS: u32 = 15_369;

    /// A Larva is fixated on the paralyzed raider it is sent to feed on, and its body lingers only
    /// five seconds. upstream: `boss_ayamiss.cpp` `JustSummoned` (`NPC_LARVA`) —
    /// `SetCorpseDelay(5)`, `SetWalk(false)`, `AttackStart(target)` + `FixateTarget(target)`.
    #[tokio::test]
    async fn a_larva_fixates_on_the_paralyzed_raider() {
        // Arrange — Ayamiss has paralyzed a raider.
        let mut map = ScriptHarness::new();
        let raider = map.spawn_player();
        let ayamiss = map.spawn_creature(NPC_AYAMISS, |_| {});
        map.attach_script(
            ayamiss,
            Box::new(AyamissAi {
                paralyze_target: Some(raider),
                ..AyamissAi::default()
            }),
        );
        let larva = map.spawn_creature(NPC_AYAMISS_LARVA, |c| c.faction = 14);

        // Act — the larva lands.
        map.dispatch(ayamiss, |script, ctx| {
            script.on_summoned(ctx, larva, NPC_AYAMISS_LARVA);
        });

        // Assert
        assert_eq!(map.fixated_target(larva), Some(raider));
        assert_eq!(map.corpse_delay_override(larva), Some(5));
    }
}

#[cfg(test)]
mod ayamiss_walk_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::AyamissAi;

    /// Ayamiss the Hunter.
    const NPC_AYAMISS: u32 = 15_369;

    /// Ayamiss runs. upstream: `boss_ayamiss.cpp` `boss_ayamissAI` constructor —
    /// `m_creature->SetWalk(false)`.
    #[tokio::test]
    async fn ayamiss_runs() {
        let mut map = ScriptHarness::new();
        let ayamiss = map.spawn_scripted(NPC_AYAMISS, Box::<AyamissAi>::default(), |_| {});
        assert!(map.runs_by_default(ayamiss));
    }
}

#[cfg(test)]
mod andorov_follow_tests {
    use shared::ObjectGuid;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        AndorovAi, InstanceRuinsOfAhnqiraj, KaldoreiEliteAi, NPC_GENERAL_ANDOROV,
        NPC_KALDOREI_ELITE,
    };

    /// The follow `(dist, angle)` Kaldorei `k` should take on Andorov `a` standing at the origin:
    /// the gap between their bounding radii, and the bearing from it to him.
    fn expected_follow(map: &mut ScriptHarness, k: ObjectGuid, a: ObjectGuid) -> (f32, f32) {
        let kp = map.creature(k).expect("kaldorei").position;
        let radii = map.ctx(k).unit_bounding_radius(k) + map.ctx(a).unit_bounding_radius(a);
        let dist = (kp.x.hypot(kp.y) - radii).max(0.0);
        let angle = (-kp.y).atan2(-kp.x).rem_euclid(std::f32::consts::TAU);
        (dist, angle)
    }

    /// As he marches off, General Andorov gathers his Kaldorei where they stand: each follows him
    /// at its current distance and bearing. upstream: `boss_rajaxx.cpp`
    /// `npc_general_andorovAI::HandleMove` → `DoInitializeFollowers` — `MoveFollow(m_creature,
    /// kaldorei->GetDistance(m_creature), kaldorei->GetAngle(m_creature))`.
    #[tokio::test]
    async fn andorov_gathers_his_kaldorei_where_they_stand_as_he_marches() {
        // Arrange — the General at the origin, two of his guard around him.
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_map_script(Box::<InstanceRuinsOfAhnqiraj>::default());
        let andorov = map.spawn_scripted(NPC_GENERAL_ANDOROV, Box::<AndorovAi>::default(), |_| {});
        map.announce_creature(andorov);
        let left = map.spawn_scripted(NPC_KALDOREI_ELITE, Box::<KaldoreiEliteAi>::default(), |c| {
            c.position.x = 3.0;
            c.position.y = 4.0;
        });
        let right =
            map.spawn_scripted(NPC_KALDOREI_ELITE, Box::<KaldoreiEliteAi>::default(), |c| {
                c.position.x = -6.0;
                c.position.y = 0.5;
            });
        for k in [left, right] {
            map.update(k, 100);
        }

        // Act — the march kicks off five seconds after he arrives.
        map.update(andorov, 5_000);

        // Assert
        for k in [left, right] {
            let (dist, angle) = expected_follow(&mut map, k, andorov);
            let (leader, d, a) = map.follow_params(k).expect("the Kaldorei follows");
            assert_eq!(leader, andorov);
            assert!(
                (d - dist).abs() < 1e-3 && (a - angle).abs() < 1e-3,
                "{d} {a} vs {dist} {angle}"
            );
        }
    }

    /// A Kaldorei leaving a fight falls back in on the General from where it stands. upstream:
    /// `npc_kaldorei_eliteAI::EnterEvadeMode` — `MoveFollow(andorov, GetDistance(andorov),
    /// GetAngle(andorov))` while he lives.
    #[tokio::test]
    async fn an_evading_kaldorei_falls_in_from_where_it_stands() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_map_script(Box::<InstanceRuinsOfAhnqiraj>::default());
        let andorov = map.spawn_scripted(NPC_GENERAL_ANDOROV, Box::<AndorovAi>::default(), |_| {});
        map.announce_creature(andorov);
        let guard =
            map.spawn_scripted(NPC_KALDOREI_ELITE, Box::<KaldoreiEliteAi>::default(), |c| {
                c.position.x = 10.0;
                c.position.y = -2.0;
            });
        let foe = map.spawn_creature(15_387, |c| c.faction = 14);
        map.engage(guard, foe);

        // Act
        map.evade(guard);

        // Assert
        let (dist, angle) = expected_follow(&mut map, guard, andorov);
        let (leader, d, a) = map.follow_params(guard).expect("the Kaldorei follows");
        assert_eq!(leader, andorov);
        assert!(
            (d - dist).abs() < 1e-3 && (a - angle).abs() < 1e-3,
            "{d} {a} vs {dist} {angle}"
        );
    }
}

#[cfg(test)]
mod cast_target_tests {
    use shared::ObjectGuid;
    use world_core::scripts::{CreatureScript, SpellScript};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT};
    use world_core::world::ScriptCtx;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        KurinnaxxAi, NPC_OSSIRIAN, OssirianAi, SPELL_SUMMON_SAND_TRAP, SPELL_SUPREME, SandTrap,
    };

    /// A marker aura on `target` standing in for `id`, so the unit it lands on shows.
    fn marker(id: u32, target: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        // `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE`.
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [target, 0, 0];
        spell.apply_aura = [22, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell
    }

    /// The raider Sand Trap strikes casts the trap summon NAMING itself: an exclude-caster
    /// stand-in aimed at its caster that way is refused. upstream: classic/src/game/Spells/
    /// SpellEffects.cpp `Spell::EffectDummy` case 26524 — `unitTarget->CastSpell(unitTarget, 25648,
    /// TRIGGERED_OLD_TRIGGERED, nullptr, nullptr, m_caster->GetObjectGuid())` → classic/src/game/
    /// Spells/Spell.cpp `Spell::CheckCast` (:4902-4908).
    #[tokio::test]
    async fn the_sand_trap_summon_names_the_struck_raider() {
        let mut summon = marker(SPELL_SUMMON_SAND_TRAP, 1);
        summon.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([summon]);
        let raider = map.spawn_player();
        let kurinnaxx = map.spawn_creature(15_348, |_| {});

        SandTrap.on_effect(&mut map.ctx(raider), kurinnaxx);

        assert!(
            map.aura_casters(raider, SPELL_SUMMON_SAND_TRAP).is_empty(),
            "CastSpell(unitTarget) of an exclude-caster spell is refused"
        );
    }

    /// The raider casts the trap summon on Kurinnaxx's behalf: Kurinnaxx is its original caster,
    /// so it is his AI that hears the Sand Trap land (upstream arms the trap from there). A
    /// recorder standing in for his AI marks itself when it hears the trap.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` case 26524 (:3994,
    /// `m_caster->GetObjectGuid()` as `originalCaster`) → `Spell::EffectSummonObjectWild`
    /// (:3651-3654, `m_originalCaster->AI()->JustSummoned(pGameObj)`).
    #[tokio::test]
    async fn kurinnaxx_hears_the_sand_trap_his_victim_drops() {
        /// `SPELL_EFFECT_SUMMON_OBJECT_WILD`.
        const SUMMON_OBJECT_WILD: i32 = 76;
        /// The Sand Trap gameobject. upstream: `GO_SAND_TRAP`.
        const GO_SAND_TRAP: u32 = 180_647;
        const HEARD: u32 = 905_311;
        struct Recorder;
        impl CreatureScript for Recorder {
            fn just_summoned_gameobject(
                &mut self,
                ctx: &mut ScriptCtx<'_>,
                _object: ObjectGuid,
                entry: u32,
            ) {
                if entry == GO_SAND_TRAP {
                    ctx.cast_triggered_at_self(HEARD);
                }
            }
        }
        let mut summon = SpellTemplate::test_zeroed();
        summon.id = SPELL_SUMMON_SAND_TRAP;
        summon.effect = [SUMMON_OBJECT_WILD, 0, 0];
        summon.implicit_target_a = [1, 0, 0];
        summon.misc_value = [i32::try_from(GO_SAND_TRAP).expect("entry fits"), 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([summon, marker(HEARD, 1)]);
        let raider = map.spawn_player();
        let kurinnaxx = map.spawn_scripted(15_348, Box::new(Recorder), |_| {});
        let trap = map.next_summoned_object_guid(GO_SAND_TRAP);

        SandTrap.on_effect(&mut map.ctx(raider), kurinnaxx);
        map.land_summoned_object(trap, raider);

        assert_eq!(
            map.aura_casters(kurinnaxx, HEARD),
            vec![kurinnaxx],
            "Kurinnaxx, the original caster, hears the trap land"
        );
    }

    /// Kurinnaxx springs only the LATEST Sand Trap, 4 s after it landed: each new trap restarts
    /// his one `KURINNAXX_TRAP_TRIGGER` and replaces the guid it fires, so a trap overtaken by a
    /// newer one never goes off. The timer is his, not the trap's. Each trap stand-in carries its
    /// own marker spell, so the one that fires shows.
    /// upstream: `boss_kurinnaxx.cpp` `boss_kurinnaxxAI::JustSummoned(GameObject*)` (:62-69,
    /// `ResetTimer(KURINNAXX_TRAP_TRIGGER, 4000)` + `m_sandtrapGuid`) and `TriggerTrap` (:71-75,
    /// `trap->Use(m_creature)`)
    #[tokio::test]
    async fn kurinnaxx_springs_only_his_latest_sand_trap_four_seconds_after_it_lands() {
        /// The Sand Trap gameobject. upstream: `GO_SAND_TRAP`.
        const GO_SAND_TRAP: u32 = 180_647;
        /// `GAMEOBJECT_TYPE_TRAP`.
        const TRAP: u8 = 6;
        const FIRST_TRAP_SPELL: u32 = 905_321;
        const SECOND_TRAP_SPELL: u32 = 905_322;
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([marker(FIRST_TRAP_SPELL, 1), marker(SECOND_TRAP_SPELL, 1)]);
        let kurinnaxx = map.spawn_creature(15_348, |_| {});
        let trap_with = |spell: u32| {
            move |object: &mut world_core::entities::GameObject| {
                object.go_type = TRAP;
                object.data[3] = spell;
            }
        };
        let first = map.spawn_gameobject(GO_SAND_TRAP, trap_with(FIRST_TRAP_SPELL));
        let second = map.spawn_gameobject(GO_SAND_TRAP, trap_with(SECOND_TRAP_SPELL));
        let mut ai = KurinnaxxAi::default();

        ai.just_summoned_gameobject(&mut map.ctx(kurinnaxx), first, GO_SAND_TRAP);
        ai.update(&mut map.ctx(kurinnaxx), 3_000);
        assert!(
            map.aura_casters(kurinnaxx, FIRST_TRAP_SPELL).is_empty(),
            "nothing fires before 4 s"
        );
        ai.just_summoned_gameobject(&mut map.ctx(kurinnaxx), second, GO_SAND_TRAP);
        ai.update(&mut map.ctx(kurinnaxx), 2_000);
        assert!(
            map.aura_casters(kurinnaxx, FIRST_TRAP_SPELL).is_empty()
                && map.aura_casters(kurinnaxx, SECOND_TRAP_SPELL).is_empty(),
            "the second trap restarted the 4 s trigger"
        );
        ai.update(&mut map.ctx(kurinnaxx), 2_000);
        assert!(
            !map.aura_casters(kurinnaxx, SECOND_TRAP_SPELL).is_empty(),
            "the latest trap springs 4 s after it landed"
        );
        assert!(
            map.aura_casters(kurinnaxx, FIRST_TRAP_SPELL).is_empty(),
            "the overtaken trap never does"
        );
    }

    /// Ossirian's reset buffs are cast at NO unit: a unit-target stand-in for Strength of Ossirian
    /// has nothing to land on. upstream: `boss_ossirian.cpp` `boss_ossirianAI::Reset` (:117,
    /// `DoCastSpellIfCan(nullptr, SPELL_SUPREME, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`) →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (check targets, :5076-5079).
    #[tokio::test]
    async fn ossirians_reset_buffs_name_no_unit() {
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells([marker(SPELL_SUPREME, TARGET_UNIT)]);
        let ossirian = map.spawn_creature(NPC_OSSIRIAN, |_| {});

        OssirianAi::default().reset(&mut map.ctx(ossirian));

        assert!(
            map.aura_casters(ossirian, SPELL_SUPREME).is_empty(),
            "CastSpell(nullptr) names no unit for a unit-target spell"
        );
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

    /// A self aura with a visual, so any cast of it that goes off is seen (`SMSG_SPELL_GO`).
    fn visible_self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.spell_visual = 1;
        spell
    }

    /// Buru at `health` of 1000 in a fight with one raider, with `spells` castable.
    fn buru_fighting(spells: &[u32], health: u32) -> (ScriptHarness, ObjectGuid, ObjectGuid) {
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells(spells.iter().map(|&id| visible_self_aura(id)));
        let player = map.spawn_player();
        let buru = map.spawn_creature(NPC_BURU, |creature| {
            creature.faction = 14;
            creature.max_health = 1_000;
            creature.health = health;
        });
        map.engage(buru, player);
        let _ = map.sent_opcodes(player);
        (map, player, buru)
    }

    /// Buru's Thorns and transform are untriggered casts, and his Full Speed goes out only while he
    /// lacks it; an Ossirian Crystal's trigger casts its weakness untriggered.
    /// upstream: `boss_buru.cpp` `Aggro` (`DoCastSpellIfCan(nullptr, SPELL_THORNS)`) /
    /// `HandlePhaseTwo` (`DoCastSpellIfCan(nullptr, SPELL_BURU_TRANSFORM)`, `(nullptr,
    /// SPELL_FULL_SPEED, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`), `boss_ossirian.cpp`
    /// `GOUse_go_ossirian_crystal` (`pOssirianTrigger->CastSpell(nullptr, …, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn ruins_casts_carry_their_trigger_flags() {
        // Thorns on the pull.
        let (mut map, player, buru) = buru_fighting(&[SPELL_BURU_THORNS], 1_000);
        BuruAi::default().aggro(&mut map.ctx(buru), player);
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "Thorns is announced"
        );

        // The transform below 20%.
        let (mut map, player, buru) = buru_fighting(&[SPELL_BURU_TRANSFORM], 100);
        BuruAi::default().update(&mut map.ctx(buru), 100);
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "the transform is announced"
        );

        // Full Speed already up.
        let (mut map, player, buru) = buru_fighting(&[SPELL_FULL_SPEED], 100);
        map.apply_aura(buru, buru, SPELL_FULL_SPEED);
        let _ = map.sent_opcodes(player);
        BuruAi::default().update(&mut map.ctx(buru), 100);
        assert!(
            map.spell_go_targets(player, SPELL_FULL_SPEED).is_empty(),
            "Full Speed already up keeps the cast from going out"
        );

        // An Ossirian Crystal.
        let mut map = ScriptHarness::new()
            .with_map_id(509, 1)
            .with_spells(OSSIRIAN_WEAKNESS_SPELLS.map(visible_self_aura));
        let player = map.spawn_player();
        let trigger = map.spawn_creature(NPC_OSSIRIAN_TRIGGER, |_| {});
        let _ = map.sent_opcodes(player);
        OssirianCrystalGoUse.on_use(&mut map.event_ctx(player, player));
        assert!(
            OSSIRIAN_WEAKNESS_SPELLS
                .iter()
                .any(|&spell| !map.aura_casters(trigger, spell).is_empty()),
            "a weakness goes out"
        );
        assert!(
            map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "the weakness is announced"
        );
    }
}
