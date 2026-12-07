//! Temple of Ahn'Qiraj (AQ40) boss scripts (the C++ `temple_of_ahnqiraj/` tree).
//!
//! Ports **Princess Huhuran** (`boss_huhuran`): Acid Spit on the tank, Noxious Poison on a random
//! foe, Wyvern Sting, a periodic Frenzy, and a Berserk fired either at 30% health or after five
//! minutes (whichever comes first), which then ends the Frenzy. Standalone (only `SetData`
//! coupling, which routes to [`InstanceTempleOfAhnqiraj`]'s `set_data` to record the encounter
//! state).
//!
//! Also ports **Sartura** ([`SarturaAi`]): Sundering Cleave, Whirlwind, an Enrage at 25%, and a
//! ten-minute Berserk; and **Fankriss the Unyielding** ([`FankrissAi`]): Mortal Wound, summoned
//! worm waves, and Entangle.
//!
//! Wyvern Sting's end-of-sleep nature damage is handled by the [`WyvernSting`] aura script (the
//! 500 on-expire hit lands; the larger dispel hit is pending the dispel-mode removal path).
//!
//! The **Anubisath Defender** trash ([`AnubisathDefenderAi`]) is ported too: a randomised loadout
//! per aggro (one reflect / Meteor xor Plague / Shadow Storm xor Thunderclap), Warrior/Swarmguard
//! summons, and a 10%-health enrage-or-explode. And the **Anubisath Sentinel** pack
//! ([`AnubisathSentinelAi`]): the leader shuffles nine abilities across the five packmates, a dying
//! sentinel shares its ability (+ a Heal Brethren) with the survivors, sub-30% enrage, and a wipe
//! respawns the fallen — the buddy coordination riding `notify`.
//!
//! And the **Bug Trio** ([`KriAi`]/[`VemAi`]/[`YaujAi`]) coordinated by **`instance_temple_of_ahnqiraj`**
//! (map 531): all three carry death prevention; "killing" one (the `just_prevented_death` consume —
//! it casts its death ability + Bloody Death and despawns) reports to the instance, which heals the
//! survivors (the heal-together mechanic) and, once two are down, drops the last one's death
//! prevention so it can finally die ([`MapEffect::NotifyCreature`]). Lord Kri adds Cleave / Toxic
//! Volley / Thrash + a Poison Cloud on death; Vem adds Charge / Knock-Away / Knockdown + Vengeance;
//! Princess Yauj adds a self-heal / Fear / Ravage / friendly Dispel + a Yauj Brood summon on death.
//! A wipe (`FAIL`) resets the trio: the death count re-arms, the death-ability spawns despawn, and
//! the consumed bugs are restored (upstream's despawn + creature-linking respawn dance).
//!
//! The instance also drives the three boss doors (Skeram's gate on his fall, the Twins' entrance on
//! Huhuran's, their exit on their own — re-derived from the saved slots as the objects reload) and
//! the two scripted areatriggers: 4047 plays the Masters Eye / Twin Emperors intro cinematic (the
//! kneeling twins rise), 4052 throws Sartura at the players entering her chamber.
//!
//! Ouro's swarm is ported here too: [`OuroScarabAi`] is the scarab his Dirt Mounds spew — defensive
//! for four seconds, then glued to one random raider. And [`EventCthunReset`] is the reset probe
//! (`SEND_EVENT` 9738) that fails C'Thun's encounter when the chamber empties.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/`
//! [`boss_huhuran`], [`boss_sartura`], [`boss_fankriss`], [`bug_trio`], [`instance_temple_of_ahnqiraj`].

use rand::Rng;
use rand::seq::{IndexedRandom, SliceRandom};
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerPlayer, AreaTriggerScript, AuraRemoveMode, AuraScript, CreatureScript,
    ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, EventScript, MapEffect, MapScript, POINT_MOTION_TYPE, ProcInfo, SpellScript,
};
use world_core::world::{EventCtx, RangeModeType, ScriptCtx, TempSpawn};

use crate::base::combat_ai::{KillReaction, OnKillReactions};
use crate::dialogue::{DialogueHelper, DialogueStep};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// A uniformly random line from `lines` (the `switch (urand(0, 3))` aggro-yell idiom). upstream:
/// `DoScriptText(SAY_..._N)` chosen by `urand`.
fn pick(lines: &[i32]) -> i32 {
    lines.choose(&mut rand::rng()).copied().unwrap_or(0)
}

/// upstream: the texts / `SPELL_*` of `boss_huhuran` + its `TYPE_HUHURAN` slot.
const TYPE_HUHURAN: u32 = 5;
const EMOTE_GENERIC_FRENZY_KILL: i32 = -1_000_001;
const EMOTE_GENERIC_BERSERK: i32 = -1_000_004;
const SPELL_FRENZY: u32 = 26_051;
const SPELL_BERSERK: u32 = 26_068;
const SPELL_NOXIOUS_POISON: u32 = 26_053;
const SPELL_WYVERN_STING: u32 = 26_180;
const SPELL_ACID_SPIT: u32 = 26_050;
/// Huhuran berserks once she drops to this health fraction. upstream: the `GetHealthPercent() >
/// 30.0f` early-out in the timerless berserk check.
const HUHURAN_BERSERK_PCT: f32 = 0.30;

/// upstream: `boss_huhuranAI`.
pub struct HuhuranAi {
    /// The five-minute hard-berserk fallback. upstream: the `HUHURAN_BERSERK` timer.
    berserk_ms: u32,
    frenzy_ms: u32,
    spit_ms: u32,
    noxious_poison_ms: u32,
    wyvern_ms: u32,
    /// Whether Huhuran has berserked (ends the Frenzy and further berserks). upstream: the
    /// disabled berserk/frenzy actions.
    berserked: bool,
}

impl Default for HuhuranAi {
    fn default() -> Self {
        HuhuranAi {
            berserk_ms: 5 * 60 * 1_000,
            frenzy_ms: urand(25_000, 35_000),
            spit_ms: 8_000,
            noxious_poison_ms: urand(10_000, 20_000),
            wyvern_ms: urand(35_000, 45_000),
            berserked: false,
        }
    }
}

impl CreatureScript for HuhuranAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = HuhuranAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_HUHURAN, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_HUHURAN, ENCOUNTER_DONE);
    }

    /// A wipe FAILs the encounter once the boss is home. upstream: `boss_huhuran.cpp` `JustReachedHome` →
    /// `SetData(TYPE_HUHURAN, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_HUHURAN, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Berserk at 30% health or after five minutes — whichever first — which also ends Frenzy.
        if !self.berserked {
            let timer_due = self.berserk_ms <= diff;
            if !timer_due {
                self.berserk_ms -= diff;
            }
            if (timer_due || ctx.health_pct() <= HUHURAN_BERSERK_PCT) && ctx.cast(me, SPELL_BERSERK)
            {
                ctx.script_text(EMOTE_GENERIC_BERSERK, None);
                self.berserked = true;
            } else if self.frenzy_ms <= diff {
                if ctx.cast(me, SPELL_FRENZY) {
                    ctx.script_text(EMOTE_GENERIC_FRENZY_KILL, None);
                    self.frenzy_ms = urand(10_000, 20_000);
                }
            } else {
                self.frenzy_ms -= diff;
            }
        }
        // Acid Spit on the tank.
        if self.spit_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_ACID_SPIT)
            {
                self.spit_ms = urand(5_000, 10_000);
            }
        } else {
            self.spit_ms -= diff;
        }
        // Noxious Poison on a random foe.
        if self.noxious_poison_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_NOXIOUS_POISON)
            {
                self.noxious_poison_ms = urand(12_000, 24_000);
            }
        } else {
            self.noxious_poison_ms -= diff;
        }
        // Wyvern Sting (a sleep that bursts for nature damage when it ends).
        if self.wyvern_ms <= diff {
            if ctx.cast(me, SPELL_WYVERN_STING) {
                self.wyvern_ms = urand(25_000, 35_000);
            }
        } else {
            self.wyvern_ms -= diff;
        }
    }
}

/// Nature damage Wyvern Sting deals when it ends: a small hit when it expires naturally, a large
/// one when dispelled early. upstream: the `(removeMode == DISPEL) ? 3000 : 500` in the C++ script.
const WYVERN_EXPIRE_DAMAGE: u32 = 500;
const WYVERN_DISPEL_DAMAGE: u32 = 3_000;

/// upstream: `HuhuranWyvernSting` — the Wyvern Sting (26180) aura script: when the sleep ends it
/// deals nature damage to the slept target, more if it was dispelled early. Both branches are live:
/// `Spell::EffectDispel` / `EffectDispelMechanic` produce [`AuraRemoveMode::Dispel`] on the stack
/// that empties the holder, so dispelling the sting off a raider costs the raid six times the
/// damage that letting it run costs.
pub struct WyvernSting;

impl AuraScript for WyvernSting {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        let me = ctx.me();
        let damage = if mode == AuraRemoveMode::Dispel {
            WYVERN_DISPEL_DAMAGE
        } else {
            WYVERN_EXPIRE_DAMAGE
        };
        ctx.deal_damage(me, damage);
    }
}

/// upstream: the texts / `SPELL_*` of `boss_sartura` + its `TYPE_SARTURA` slot.
const TYPE_SARTURA: u32 = 2;
const SAY_SARTURA_AGGRO: i32 = -1_531_008;
const SAY_SARTURA_DEATH: i32 = -1_531_010;
/// Sartura's slay line is a broadcast-text id (positive), not a `script_texts` entry. upstream:
/// `AddOnKillText(SAY_SLAY)`.
const SAY_SARTURA_SLAY: u32 = 11_443;
const EMOTE_SARTURA_FRENZY: i32 = -1_000_002;
const EMOTE_SARTURA_BERSERK: i32 = -1_000_004;
const SPELL_SARTURA_ENRAGE: u32 = 8_269;
const SPELL_SUNDERING_CLEAVE: u32 = 25_174;
const SPELL_WHIRLWIND: u32 = 26_083;
#[cfg(test)]
const SPELL_WHIRLWIND_TRIGGER: u32 = 26_084;
const SPELL_OTHER_WHIRLWIND_TRIGGER: u32 = 26_686;
const SPELL_SARTURA_BERSERK: u32 = 27_680;
/// Sartura enrages below this health fraction. upstream: the `GetHealthPercent() <= 25.0f` check.
const SARTURA_ENRAGE_PCT: f32 = 0.25;
/// The notify event the instance sends Sartura when players cross her chamber's areatrigger — the
/// engage nudge. upstream: the `AREATRIGGER_SARTURA` arm's direct `SetInCombatWithZone()` call
/// (`instance_temple_of_ahnqiraj::DoHandleTempleAreaTrigger`).
const EVENT_SARTURA_ENGAGE: u32 = 4_052;

/// upstream: `boss_sarturaAI` — Sundering Cleave, Whirlwind, an Enrage at 25% health, and a
/// ten-minute Berserk. Standalone (`SetData`-only coupling).
pub struct SarturaAi {
    whirlwind_ms: u32,
    sundering_cleave_ms: u32,
    berserk_ms: u32,
    /// Whether the 25% Enrage has fired. upstream: the timerless enrage action.
    enraged: bool,
    /// Whether the ten-minute Berserk has fired. upstream: the disabled berserk action.
    berserked: bool,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit`.
    on_kill: OnKillReactions,
}

/// Sartura's on-kill pool. upstream: `boss_sartura.cpp` `AddOnKillText(SAY_SLAY)`.
const SARTURA_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_SARTURA_SLAY)];

impl Default for SarturaAi {
    fn default() -> Self {
        SarturaAi {
            whirlwind_ms: urand(10_000, 20_000),
            sundering_cleave_ms: urand(2_000, 5_000),
            berserk_ms: 10 * 60 * 1_000,
            enraged: false,
            berserked: false,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl CreatureScript for SarturaAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = SarturaAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_SARTURA_AGGRO, None);
        ctx.map_set_data(TYPE_SARTURA, ENCOUNTER_IN_PROGRESS);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &SARTURA_ON_KILL);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The instance pre-engages her when players cross areatrigger 4052 into her chamber.
        // upstream: `DoHandleTempleAreaTrigger`'s `AREATRIGGER_SARTURA` arm
        // (`sartura->SetInCombatWithZone()`).
        if event == EVENT_SARTURA_ENGAGE {
            ctx.set_in_combat_with_zone();
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_SARTURA_DEATH, None);
        ctx.map_set_data(TYPE_SARTURA, ENCOUNTER_DONE);
    }

    /// A wipe FAILs the encounter once the boss is home. upstream: `boss_sartura.cpp` `JustReachedHome` →
    /// `SetData(TYPE_SARTURA, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_SARTURA, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Enrage at 25% health (once).
        if !self.enraged
            && ctx.health_pct() <= SARTURA_ENRAGE_PCT
            && ctx.cast(me, SPELL_SARTURA_ENRAGE)
        {
            ctx.script_text(EMOTE_SARTURA_FRENZY, None);
            self.enraged = true;
        }
        // Whirlwind (a moving PBAoE that also shuffles threat).
        if self.whirlwind_ms <= diff {
            if ctx.cast(me, SPELL_WHIRLWIND) {
                self.whirlwind_ms = urand(20_000, 25_000);
            }
        } else {
            self.whirlwind_ms -= diff;
        }
        // Sundering Cleave on the tank.
        if self.sundering_cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SUNDERING_CLEAVE)
            {
                self.sundering_cleave_ms = urand(2_000, 5_000);
            }
        } else {
            self.sundering_cleave_ms -= diff;
        }
        // The ten-minute hard Berserk (once).
        if !self.berserked {
            if self.berserk_ms <= diff {
                if ctx.cast(me, SPELL_SARTURA_BERSERK) {
                    ctx.script_text(EMOTE_SARTURA_BERSERK, None);
                    self.berserked = true;
                }
            } else {
                self.berserk_ms -= diff;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AqWhirlwindThreatAction {
    None,
    Wipe,
    WipeAndRepick,
}

/// The threat operation for one AQ Whirlwind trigger. The alternate trigger repicks only one third
/// of its intermediate ticks; both triggers wipe without repicking on the final tick.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_sartura.cpp`
/// [`AQWhirlwind::OnEffectExecute`].
fn aq_whirlwind_threat_action(
    spell: u32,
    tick: u32,
    max_ticks: u32,
    alternate_roll: u32,
) -> AqWhirlwindThreatAction {
    if tick == max_ticks {
        AqWhirlwindThreatAction::Wipe
    } else if spell == SPELL_OTHER_WHIRLWIND_TRIGGER && alternate_roll != 0 {
        AqWhirlwindThreatAction::None
    } else {
        AqWhirlwindThreatAction::WipeAndRepick
    }
}

/// AQ Whirlwind's periodic threat shuffle for Sartura and her Royal Guards.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_sartura.cpp`
/// [`AQWhirlwind`].
pub struct AqWhirlwind;

impl SpellScript for AqWhirlwind {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let aura = ctx.triggered_by_aura_spell();
        let Some((tick, max_ticks)) = ctx.unit_aura_tick_progress(caster, aura) else {
            return;
        };
        let action =
            aq_whirlwind_threat_action(ctx.current_script_spell(), tick, max_ticks, urand(0, 2));
        if action == AqWhirlwindThreatAction::None {
            return;
        }
        ctx.reset_threat_for(caster);
        if action == AqWhirlwindThreatAction::WipeAndRepick
            && let Some(target) = ctx.random_player_attacker_of(caster)
        {
            ctx.add_threat_from(caster, target, 100_000.0);
        }
    }
}

/// upstream: the `SPELL_*` / `NPC_*` of `boss_fankriss` + its `TYPE_FANKRISS` slot.
const TYPE_FANKRISS: u32 = 3;
const SPELL_MORTAL_WOUND: u32 = 25_646;
/// The three Spawn-of-Fankriss worm summons, cycled across a wave. upstream: `SPELL_SUMMON_WORM_*`.
const WORM_SPELLS: [u32; 3] = [518, 25_831, 25_832];
/// The three Entangle variants (web a player in place). upstream: `aEntangleSpells`.
const ENTANGLE_SPELLS: [u32; 3] = [720, 731, 1_121];
/// The three Vekniss Hatchling spawn spells, two fired on the first Entangle. upstream:
/// `aSpawnHatchlingsSpells`.
const HATCHLING_SPELLS: [u32; 3] = [26_630, 26_631, 26_632];

/// Each Entangle (720 / 731 / 1121) also spawns Vekniss Hatchlings in the alcove it webs its
/// victim into: the caster casts that alcove's Spawn Vekniss Hatchling (26630 / 26631 / 26632).
/// upstream: `boss_fankriss.cpp` `EntangleFankriss::OnEffectExecute` (`EFFECT_INDEX_0`), bound to
/// the three Entangles by `spell_scripts` (`spell_entangle_fankriss`). Its effect 0 is the
/// teleport into the alcove, so it runs on the struck victim (`on_hit`).
pub struct EntangleFankriss {
    /// The Spawn Vekniss Hatchling spell of this Entangle's alcove.
    hatchlings: u32,
}

impl EntangleFankriss {
    /// The script for Entangle `entangle`: 720 → 26630, 731 → 26631, 1121 → 26632. upstream: the
    /// `switch (spell->m_spellInfo->Id)`, whose `default:` arm shares Entangle 1's hatchlings.
    #[must_use]
    pub fn for_entangle(entangle: u32) -> Self {
        let hatchlings = ENTANGLE_SPELLS
            .iter()
            .position(|&spell| spell == entangle)
            .and_then(|alcove| HATCHLING_SPELLS.get(alcove))
            .copied()
            .unwrap_or(HATCHLING_SPELLS[0]);
        EntangleFankriss { hatchlings }
    }
}

impl SpellScript for EntangleFankriss {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.creature_cast_triggered_untargeted(caster, self.hatchlings);
    }
}

/// upstream: `boss_fankrissAI` — Mortal Wound on the tank, waves of summoned worms, and Entangle on
/// a random non-tank foe (the first Entangle also seeds two Vekniss Hatchling waves). Standalone
/// (`SetData`-only coupling). The worm spells cycle deterministically rather than shuffled.
pub struct FankrissAi {
    mortal_wound_ms: u32,
    summon_worm_ms: u32,
    entangle_ms: u32,
    /// Worms left to summon in the current wave (1–3). upstream: `m_wormsSpawnPerWave`.
    worms_remaining: u32,
    /// Whether the first Entangle's bonus Hatchling waves have fired. upstream:
    /// `m_isInitialEntangleDone`.
    initial_entangle_done: bool,
}

impl Default for FankrissAi {
    fn default() -> Self {
        FankrissAi {
            mortal_wound_ms: urand(10_000, 15_000),
            summon_worm_ms: urand(30_000, 50_000),
            entangle_ms: urand(15_000, 20_000),
            worms_remaining: urand(1, 3),
            initial_entangle_done: false,
        }
    }
}

impl CreatureScript for FankrissAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = FankrissAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_FANKRISS, ENCOUNTER_IN_PROGRESS);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_FANKRISS, ENCOUNTER_DONE);
    }

    /// A wipe FAILs the encounter once the boss is home. upstream: `boss_fankriss.cpp` `JustReachedHome` →
    /// `SetData(TYPE_FANKRISS, FAIL)`.
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_FANKRISS, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Each spawn joins on a random foe. upstream: `JustSummoned` → `AttackStart`.
        if let Some(target) = ctx.random_attacker() {
            ctx.start_attack(summon, target);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Mortal Wound on the tank.
        if self.mortal_wound_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_MORTAL_WOUND)
            {
                self.mortal_wound_ms = urand(7_000, 14_000);
            }
        } else {
            self.mortal_wound_ms -= diff;
        }
        // Summon a worm; a wave is 1–3 of them in quick succession, then a long pause.
        if self.summon_worm_ms <= diff {
            let idx = self.worms_remaining.saturating_sub(1) as usize;
            let spell = WORM_SPELLS.get(idx).copied().unwrap_or(0);
            if ctx.cast(me, spell) {
                self.worms_remaining = self.worms_remaining.saturating_sub(1);
                if self.worms_remaining == 0 {
                    self.worms_remaining = urand(1, 3);
                    self.summon_worm_ms = urand(22_000, 70_000);
                } else {
                    self.summon_worm_ms = urand(5_000, 7_000);
                }
            }
        } else {
            self.summon_worm_ms -= diff;
        }
        // Entangle a random foe; the first one also seeds two Hatchling waves.
        if self.entangle_ms <= diff {
            let idx = urand(0, 2) as usize;
            if let Some(target) = ctx.random_player_attacker_skip_top()
                && let Some(&spell) = ENTANGLE_SPELLS.get(idx)
                && ctx.cast(target, spell)
            {
                self.entangle_ms = urand(25_000, 55_000);
            }
            if !self.initial_entangle_done {
                if let Some(&first) = HATCHLING_SPELLS.get((idx + 1) % 3) {
                    ctx.cast_triggered_untargeted(first);
                }
                if let Some(&second) = HATCHLING_SPELLS.get((idx + 2) % 3) {
                    ctx.cast_triggered_untargeted(second);
                }
                self.initial_entangle_done = true;
            }
        } else {
            self.entangle_ms -= diff;
        }
    }
}

// ── Prophet Skeram (boss_skeram) ────────────────────────────────────────────────────────────────
// upstream: boss_skeram.cpp.

/// The Skeram encounter slot. upstream: `TYPE_SKERAM`.
const TYPE_SKERAM: u32 = 0;
/// Prophet Skeram (also the entry his split images spawn as). upstream: `NPC_SKERAM`.
const NPC_SKERAM: u32 = 15_263;

const SAY_SKERAM_AGGRO: i32 = -1_531_000;
/// The on-kill line (a `broadcast_text` id, spoken as the slain player). upstream: `SAY_SLAY`.
const SAY_SKERAM_SLAY: u32 = 11_446;
const SAY_SKERAM_DEATH: i32 = -1_531_002;

const SPELL_ARCANE_EXPLOSION: u32 = 26_192;
const SPELL_EARTH_SHOCK: u32 = 26_194;
/// True Fulfillment — the mind-control that turns a player on the raid. upstream:
/// `SPELL_TRUE_FULFILLMENT` (its `TrueFulfillment` aura script then layers `SPELL_TRUE_FULFILLMENT_2`).
const SPELL_TRUE_FULFILLMENT: u32 = 785;
const SPELL_TRUE_FULFILLMENT_2: u32 = 2_313;
/// The birth visual an image plays as it appears. upstream: `SPELL_BIRTH`.
const SPELL_SKERAM_BIRTH: u32 = 26_262;

/// The three platform teleport spells; their destinations live in `spell_target_position` (map 531).
/// Shuffled each blink so the boss and his two images always land on distinct platforms. upstream:
/// `SPELL_TELEPORT_1/2/3`.
const SKERAM_TELEPORTS: [u32; 3] = [4_801, 8_195, 20_449];

/// A flat melee reach for the Arcane Explosion crowd check (the engine has no per-pair combined
/// combat reach to hand here). upstream: `GetCombinedCombatReach(victim, true)`.
const SKERAM_MELEE_RANGE: f32 = 5.0;
/// The delay between summoning the images and initialising them (health + teleport), letting the
/// summons finish loading first. upstream: `ResetTimer(SKERAM_INIT_IMAGES, 1500)`.
const SKERAM_INIT_IMAGES_MS: u32 = 1_500;
/// How long the boss stays suspended after a blink before re-engaging. upstream:
/// `ResetTimer(SKERAM_BLINK_DELAY, 2000)`.
const SKERAM_BLINK_DELAY_MS: u32 = 2_000;

/// upstream: `boss_skeramAI`. One script type drives both the Prophet and his split images; an image
/// is told apart at spawn by having a summoner. The teleport dance is centralised here on the boss
/// (which owns its image guids) rather than via the upstream `Initialize Images`/`Teleport Image`
/// spell-script relay — the same outcome: distinct platforms and fraction-scaled image health.
pub struct SkeramAi {
    /// Whether this instance is a summoned image (no split, no blink, despawns on death/evade).
    /// upstream: `m_isImage`.
    is_image: bool,
    /// The next health fraction that triggers a split (75% → 50% → 25%). upstream: `m_hpCheck`.
    hp_check: f32,
    /// Time to the next blink. upstream: the `SKERAM_BLINK` combat action.
    blink_ms: u32,
    arcane_ms: u32,
    fulfillment_ms: u32,
    earth_shock_ms: u32,
    /// Pending one-shot to initialise freshly-summoned images. upstream: `SKERAM_INIT_IMAGES`.
    init_images_ms: Option<u32>,
    /// Pending one-shot to re-engage after a blink. upstream: `SKERAM_BLINK_DELAY`.
    blink_delay_ms: Option<u32>,
    /// How many melee players Arcane Explosion needs (raid size / 10 + 1). upstream:
    /// `m_maxMeleeAllowed`.
    max_melee_allowed: usize,
    /// Earth Shock's range gate: counts consecutive out-of-melee ticks. upstream: `m_rangeCheckState`.
    range_check_state: i32,
    /// The live image guids (despawned on a new split or on death). upstream: `m_images`.
    images: Vec<ObjectGuid>,
    /// upstream: `AddOnKillText(SAY_SLAY)` → `CombatAI::KilledUnit` (images included).
    on_kill: OnKillReactions,
}

/// Skeram's on-kill pool. upstream: `boss_skeram.cpp` `AddOnKillText(SAY_SLAY)`.
const SKERAM_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_SKERAM_SLAY)];

impl Default for SkeramAi {
    fn default() -> Self {
        SkeramAi {
            is_image: false,
            hp_check: 0.75,
            blink_ms: urand(30_000, 45_000),
            arcane_ms: urand(6_000, 12_000),
            fulfillment_ms: 15_000,
            earth_shock_ms: 1_200,
            init_images_ms: None,
            blink_delay_ms: None,
            max_melee_allowed: 0,
            range_check_state: 0,
            images: Vec::new(),
            on_kill: OnKillReactions::default(),
        }
    }
}

impl SkeramAi {
    /// Suspends the boss's own combat AI (no swing, no chase, no target) while a teleport plays out.
    /// upstream: `StopAttacking`.
    fn stop_attacking(ctx: &mut ScriptCtx<'_>) {
        ctx.set_combat_script(true);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
    }

    /// The image max-health fraction for the current split, keyed off the boss's health percent at
    /// the moment of the split. upstream: `InitializeImage::OnEffectExecute`.
    fn image_health_factor(boss_pct: f32) -> f32 {
        if boss_pct < 0.25 {
            0.50
        } else if boss_pct < 0.50 {
            0.20
        } else {
            0.10
        }
    }

    /// Splits off two images at the current platform: each takes a fraction of the Prophet's full
    /// pool and is teleported to its own platform alongside him. upstream: `SKERAM_SPLIT` +
    /// `HandleInitImages`.
    fn initialise_images(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        let full_max = ctx.creature_max_health(me);
        let boss_pct = ctx.health_pct();
        let factor = Self::image_health_factor(boss_pct);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a u32 health pool stays in range"
        )]
        let image_max = (f64::from(full_max) * f64::from(factor)).round() as u32;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a u32 health pool stays in range"
        )]
        let image_health = (f64::from(image_max) * f64::from(boss_pct)).round() as u32;
        for &image in &self.images {
            ctx.set_creature_max_health(image, image_max);
            ctx.set_creature_health(image, image_health.max(1));
        }
        // Distinct platforms: shuffle the three teleports, the boss takes the first, each image the
        // next. upstream: the shuffle + `m_teleportCounter` hand-out.
        let mut order = SKERAM_TELEPORTS;
        order.shuffle(&mut rand::rng());
        Self::teleport_set(ctx, &self.images, order);
        ctx.reset_threat();
        self.blink_ms = urand(30_000, 40_000);
        self.blink_delay_ms = Some(SKERAM_BLINK_DELAY_MS);
    }

    /// The boss takes the first of `order`'s teleports and each image the next, every one an
    /// untriggered cast of its own. upstream: `DoTeleport` (`DoCastSpellIfCan(nullptr,
    /// teleportSpellID)` in the boss's and each image's AI).
    fn teleport_set(ctx: &mut ScriptCtx<'_>, images: &[ObjectGuid], order: [u32; 3]) {
        ctx.cast_with_flags(None, order[0], 0);
        for (&image, &teleport) in images.iter().zip(order.iter().skip(1)) {
            ctx.creature_cast_with_flags(image, None, teleport, 0);
        }
    }

    /// Blinks the whole set (boss + images) to fresh platforms and wipes threat. upstream:
    /// `SKERAM_BLINK`.
    fn blink(&mut self, ctx: &mut ScriptCtx<'_>) {
        let mut order = SKERAM_TELEPORTS;
        order.shuffle(&mut rand::rng());
        Self::teleport_set(ctx, &self.images, order);
        ctx.reset_threat();
        Self::stop_attacking(ctx);
        self.blink_delay_ms = Some(SKERAM_BLINK_DELAY_MS);
        self.blink_ms = urand(10_000, 30_000);
    }
}

impl CreatureScript for SkeramAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        let is_image = ctx.summoner().is_some();
        *self = SkeramAi::default();
        self.is_image = is_image;
    }

    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The Prophet and each image birth in once per life, not on every wipe's reset. upstream:
        // `JustRespawned` (`DoCastSpellIfCan(nullptr, SPELL_BIRTH)`, untriggered, whether or not
        // `m_isImage`).
        ctx.cast_with_flags(None, SPELL_SKERAM_BIRTH, 0);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // Arcane Explosion's melee threshold scales with raid size (≈ players / 10 + 1). upstream:
        // `GetPlayers().getSize() / 10 + 1`.
        self.max_melee_allowed = ctx.map_player_count() / 10 + 1;
        if self.is_image {
            return;
        }
        ctx.script_text(SAY_SKERAM_AGGRO, None);
        ctx.map_set_data(TYPE_SKERAM, ENCOUNTER_IN_PROGRESS);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &SKERAM_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        if self.is_image {
            // Despawn shortly so the image leaves no lootable corpse. upstream: `ForcedDespawn(1)`.
            let me = ctx.me();
            ctx.despawn_creature_after(me, 1);
            return;
        }
        ctx.script_text(SAY_SKERAM_DEATH, None);
        ctx.map_set_data(TYPE_SKERAM, ENCOUNTER_DONE);
        for &image in &self.images {
            ctx.despawn_creature_after(image, 1);
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.is_image {
            let me = ctx.me();
            ctx.despawn_creature_after(me, 1);
        } else {
            ctx.map_set_data(TYPE_SKERAM, ENCOUNTER_FAIL);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        // The post-blink re-engage fires even while combat is scripted-suspended. upstream:
        // `HandleBlinkDelay` (a `TIMER_COMBAT_COMBAT` custom action).
        if let Some(remaining) = self.blink_delay_ms {
            if remaining <= diff {
                self.blink_delay_ms = None;
                ctx.set_combat_script(false);
                ctx.set_melee_enabled(true);
                ctx.set_combat_movement(true);
            } else {
                self.blink_delay_ms = Some(remaining - diff);
            }
        }
        // The delayed image initialisation likewise runs while the boss is suspended.
        if let Some(remaining) = self.init_images_ms {
            if remaining <= diff {
                self.init_images_ms = None;
                self.initialise_images(ctx);
            } else {
                self.init_images_ms = Some(remaining - diff);
            }
        }

        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();

        // Boss-only: split at 75% / 50% / 25%, and blink between platforms.
        if !self.is_image {
            if self.init_images_ms.is_none() && ctx.health_pct() < self.hp_check {
                // Despawn the previous wave, summon two fresh images at the current spot, then
                // initialise them after a short delay. upstream: `SKERAM_SPLIT` (`SPELL_SUMMON_IMAGES`).
                for &image in &self.images {
                    ctx.despawn_creature_after(image, 1);
                }
                self.images.clear();
                let (x, y, z, o) = ctx.position();
                let engage = ctx.random_attacker();
                for _ in 0..2 {
                    let image =
                        ctx.summon_at(NPC_SKERAM, (x, y, z, o), TempSpawn::dead(), engage, None);
                    self.images.push(image);
                }
                self.hp_check -= 0.25;
                Self::stop_attacking(ctx);
                self.init_images_ms = Some(SKERAM_INIT_IMAGES_MS);
            }
            if self.blink_ms <= diff {
                self.blink(ctx);
            } else {
                self.blink_ms -= diff;
            }
        }

        // Arcane Explosion when enough players crowd melee range, else recheck soon. upstream:
        // `SKERAM_ARCANE_EXPLOSION`.
        if self.arcane_ms <= diff {
            if ctx.players_within(SKERAM_MELEE_RANGE) >= self.max_melee_allowed {
                if ctx.cast(me, SPELL_ARCANE_EXPLOSION) {
                    self.arcane_ms = urand(8_000, 18_000);
                }
            } else {
                self.arcane_ms = 1_000;
            }
        } else {
            self.arcane_ms -= diff;
        }

        // True Fulfillment — mind-control a player (the aura then layers its secondary buff).
        // upstream: `SKERAM_TRUE_FULFILMENT`. We lack a nearest-non-tank player selector, so a random
        // player off the threat list stands in.
        if self.fulfillment_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_TRUE_FULFILLMENT)
            {
                self.fulfillment_ms = urand(20_000, 30_000);
            }
        } else {
            self.fulfillment_ms -= diff;
        }

        // Earth Shock: spammed at a target the boss cannot reach in melee (after two such ticks).
        // upstream: `SKERAM_EARTH_SHOCK`.
        if self.earth_shock_ms <= diff {
            let mut timer = 500;
            if let Some(victim) = ctx.victim() {
                if ctx.can_reach_melee(victim) {
                    self.range_check_state = -1;
                } else {
                    self.range_check_state += 1;
                    if self.range_check_state > 1 && ctx.cast(victim, SPELL_EARTH_SHOCK) {
                        timer = 2_500;
                    }
                }
            }
            self.earth_shock_ms = timer;
        } else {
            self.earth_shock_ms -= diff;
        }
    }
}

/// True Fulfillment layers a secondary buff on the mind-controlled target as it lands. upstream:
/// the `TrueFulfillment` aura script (`OnApply` → `SPELL_TRUE_FULFILLMENT_2`).
#[derive(Default)]
pub struct TrueFulfillment;

impl AuraScript for TrueFulfillment {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        ctx.cast_triggered_at_self(SPELL_TRUE_FULFILLMENT_2);
    }
}

// ── Viscidus (boss_viscidus) ────────────────────────────────────────────────────────────────────
// upstream: boss_viscidus.cpp.

/// The Viscidus encounter slot. upstream: `TYPE_VISCIDUS`.
const TYPE_VISCIDUS: u32 = 4;
/// A glob of Viscidus, summoned when he shatters. upstream: `NPC_GLOB_OF_VISCIDUS`.
const NPC_GLOB_OF_VISCIDUS: u32 = 15_667;

const EMOTE_SLOW: i32 = -1_531_041;
const EMOTE_FREEZE: i32 = -1_531_042;
const EMOTE_FROZEN: i32 = -1_531_043;
const EMOTE_CRACK: i32 = -1_531_044;
const EMOTE_SHATTER: i32 = -1_531_045;
const EMOTE_EXPLODE: i32 = -1_531_046;

const SPELL_POISON_SHOCK: u32 = 25_993;
const SPELL_POISONBOLT_VOLLEY: u32 = 25_991;
const SPELL_SUMMON_TOXIC_SLIME: u32 = 26_584;
const SPELL_VISCIDUS_SLOWED: u32 = 26_034;
const SPELL_VISCIDUS_SLOWED_MORE: u32 = 26_036;
const SPELL_VISCIDUS_FREEZE: u32 = 25_937;
const SPELL_MEMBRANE_VISCIDUS: u32 = 25_994;
const SPELL_VISCIDUS_WEAKNESS: u32 = 25_926;
/// The area threat wipe he casts on returning to his normal phase. upstream: `SPELL_HATE_TO_ZERO`.
const SPELL_HATE_TO_ZERO: u32 = 20_538;

/// `SPELL_SCHOOL_MASK_FROST` (`1 << SPELL_SCHOOL_FROST`). upstream: SharedDefines.h.
const SCHOOL_MASK_FROST: u32 = 1 << 4;

/// Frost-hit milestones in the soft phases. upstream: `HITCOUNT_SLOW` / `_SLOW_MORE` / `_FREEZE`.
const HITCOUNT_SLOW: u32 = 100;
const HITCOUNT_SLOW_MORE: u32 = 150;
const HITCOUNT_FREEZE: u32 = 200;
/// Melee-hit milestones while frozen. upstream: `HITCOUNT_CRACK` / `_SHATTER` / `_EXPLODE`.
const HITCOUNT_CRACK: u32 = 50;
const HITCOUNT_SHATTER: u32 = 100;
const HITCOUNT_EXPLODE: u32 = 150;
/// At most twenty globs, each worth 5% of the pool. upstream: `MAX_VISCIDUS_GLOBS`.
const MAX_VISCIDUS_GLOBS: u32 = 20;
/// Below this health at the shatter, Viscidus suicides instead of exploding. upstream: the
/// `GetHealthPercent() <= 10.0f` branch.
const VISCIDUS_SUICIDE_PCT: f32 = 0.10;
/// Each glob is worth this fraction of Viscidus's max health (lost on explode, regained on rejoin).
const GLOB_HEALTH_FRACTION: f32 = 0.05;

/// Viscidus's home / the point his globs converge on. upstream: `resetPoint`.
const VISCIDUS_CENTER: (f32, f32, f32) = (-7992.0, 1041.0, -23.84);

/// Notify codes the proc auras and globs raise into the Viscidus AI. upstream: the `AI_EVENT_CUSTOM_*`
/// channels (`B` frost hit, `C` melee hit, `A` freeze faded) plus the glob-reached signal.
const EVENT_FROST_HIT: u32 = 1;
const EVENT_MELEE_HIT: u32 = 2;
const EVENT_FREEZE_FADED: u32 = 3;
const EVENT_GLOB_REACHED: u32 = 4;

/// upstream: the `PHASE_*` enum. Ordered so the soft phases (`Normal`..`Frozen`) compare below the
/// hard ones, matching the reference's numeric `m_phase` gates.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ViscidusPhase {
    Normal,
    Slowed,
    SlowedMore,
    Frozen,
    Exploded,
    Rejoin,
    Suicide,
}

/// upstream: `boss_viscidusAI`. Two stacked hit counters drive his phases: frost spells slow then
/// freeze him (100 / 150 / 200), and once frozen melee swings crack, shatter, then shatter him into
/// globs (50 / 100 / 150). The globs converge on his corpse; those the raid fails to kill rejoin and
/// heal him 5% each, while every glob lost is 5% gone for good.
pub struct ViscidusAi {
    phase: ViscidusPhase,
    hit_count: u32,
    /// The live glob guids (drained as they die or reach the centre). upstream: `m_lGlobesGuidList`.
    globs: Vec<ObjectGuid>,
    /// Globs still standing — those that rejoin heal him. upstream: `m_aliveGlobs`.
    alive_globs: u32,
    /// Pending one-shot to resolve a rejoin a beat after the last glob settles. upstream:
    /// `VISCIDUS_REJOIN`.
    rejoin_ms: Option<u32>,
    toxin_ms: u32,
    poison_shock_ms: u32,
    poison_bolt_ms: u32,
}

impl Default for ViscidusAi {
    fn default() -> Self {
        ViscidusAi {
            phase: ViscidusPhase::Normal,
            hit_count: 0,
            globs: Vec::new(),
            alive_globs: 0,
            rejoin_ms: None,
            toxin_ms: 30_000,
            poison_shock_ms: urand(7_000, 12_000),
            poison_bolt_ms: urand(10_000, 15_000),
        }
    }
}

impl ViscidusAi {
    /// His Toxin membrane and frost weakness, each cast only while he lacks it. upstream: `Aggro` /
    /// `SetPhase(PHASE_NORMAL)` (`DoCastSpellIfCan(nullptr, SPELL_MEMBRANE_VISCIDUS` /
    /// `SPELL_VISCIDUS_WEAKNESS, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`).
    fn cast_membrane(ctx: &mut ScriptCtx<'_>) {
        ctx.cast_with_flags(
            None,
            SPELL_MEMBRANE_VISCIDUS,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
        ctx.cast_with_flags(
            None,
            SPELL_VISCIDUS_WEAKNESS,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    /// Enters `phase`, clearing any prior slow/freeze aura and running its entry effects. upstream:
    /// `SetPhase`.
    fn set_phase(&mut self, ctx: &mut ScriptCtx<'_>, phase: ViscidusPhase) {
        let me = ctx.me();
        ctx.creature_remove_aura(me, SPELL_VISCIDUS_SLOWED);
        ctx.creature_remove_aura(me, SPELL_VISCIDUS_SLOWED_MORE);
        ctx.creature_remove_aura(me, SPELL_VISCIDUS_FREEZE);
        match phase {
            // Each phase's aura goes out only while he lacks it. upstream: `SetPhase`
            // (`DoCastSpellIfCan(…, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`).
            ViscidusPhase::Normal => {
                self.hit_count = 0;
                Self::cast_membrane(ctx);
                // An untriggered area dummy zeroing his threat on the enemies around him (its
                // `spell_hate_to_zero` script), not a wipe of his whole list. upstream:
                // `DoCastSpellIfCan(m_creature, SPELL_HATE_TO_ZERO)`.
                ctx.cast(me, SPELL_HATE_TO_ZERO);
            }
            ViscidusPhase::Slowed => {
                ctx.script_text(EMOTE_SLOW, None);
                ctx.cast_with_flags(
                    Some(me),
                    SPELL_VISCIDUS_SLOWED,
                    cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
                );
            }
            ViscidusPhase::SlowedMore => {
                ctx.script_text(EMOTE_FREEZE, None);
                ctx.cast_with_flags(
                    Some(me),
                    SPELL_VISCIDUS_SLOWED_MORE,
                    cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
                );
            }
            ViscidusPhase::Frozen => {
                self.hit_count = 0;
                ctx.script_text(EMOTE_FROZEN, None);
                ctx.cast_with_flags(
                    Some(me),
                    SPELL_VISCIDUS_FREEZE,
                    cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
                );
            }
            ViscidusPhase::Exploded => {
                if ctx.health_pct() <= VISCIDUS_SUICIDE_PCT {
                    self.phase = ViscidusPhase::Suicide;
                    Self::suicide(ctx);
                    return;
                }
                self.handle_explode(ctx);
            }
            ViscidusPhase::Rejoin => {
                ctx.set_invisible(false);
                ctx.set_combat_script(false);
                ctx.set_melee_enabled(true);
                ctx.set_combat_movement(true);
                // Regain 5% per surviving glob. upstream: the `Viscidus Grows` custom heal.
                let max = ctx.creature_max_health(me);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a fraction of a u32 health pool stays in range"
                )]
                let heal = (f64::from(max)
                    * f64::from(GLOB_HEALTH_FRACTION)
                    * f64::from(self.alive_globs))
                .round() as u32;
                let health = ctx.health().saturating_add(heal);
                ctx.set_creature_health(me, health);
                self.rejoin_ms = Some(1_000);
            }
            ViscidusPhase::Suicide => Self::suicide(ctx),
        }
        self.phase = phase;
    }

    /// Shatters into globs: each is 5% of the pool gone, summoned spread around the chamber to
    /// converge on the centre while Viscidus turns invisible and inert. upstream: `HandleExplode` +
    /// the `Viscidus Shrinks` per-glob health loss.
    fn handle_explode(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        ctx.script_text(EMOTE_EXPLODE, None);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "health percent in [0,1] times 20 stays a small count"
        )]
        let glob_count =
            ((ctx.health_pct() * 100.0 / 5.0).floor() as u32).clamp(1, MAX_VISCIDUS_GLOBS);
        let max = ctx.creature_max_health(me);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a u32 health pool stays in range"
        )]
        let per_glob = (f64::from(max) * f64::from(GLOB_HEALTH_FRACTION)).round() as u32;
        self.globs.clear();
        self.alive_globs = glob_count;
        for i in 0..glob_count {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a glob index below 20 is exact in f32"
            )]
            let angle = std::f32::consts::TAU * (i as f32) / (glob_count as f32);
            let (x, y, z) = (
                VISCIDUS_CENTER.0 + 20.0 * angle.cos(),
                VISCIDUS_CENTER.1 + 20.0 * angle.sin(),
                VISCIDUS_CENTER.2,
            );
            let glob = ctx.summon_at(
                NPC_GLOB_OF_VISCIDUS,
                (x, y, z, angle),
                TempSpawn::dead(),
                None,
                None,
            );
            self.globs.push(glob);
            // Each glob shrinks him 5%, never below 1. upstream: `ViscidusShrinks`'s guarded loss.
            let health = ctx.health();
            if health > 1 + per_glob {
                ctx.set_creature_health(me, health - per_glob);
            }
        }
        // Inert and invisible until the globs settle. upstream: `SPELL_INVIS_SELF`/`SPELL_STUN_SELF`.
        ctx.set_invisible(true);
        ctx.set_combat_script(true);
        self.hit_count = 0;
        ctx.creature_remove_aura(me, SPELL_MEMBRANE_VISCIDUS);
        ctx.creature_remove_aura(me, SPELL_VISCIDUS_WEAKNESS);
    }

    /// Counts a hit and steps the phase at the matching milestone. upstream: `IncreaseHitCount`.
    fn increase_hit_count(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.hit_count += 1;
        match self.phase {
            ViscidusPhase::Normal if self.hit_count == HITCOUNT_SLOW => {
                self.set_phase(ctx, ViscidusPhase::Slowed);
            }
            ViscidusPhase::Slowed if self.hit_count == HITCOUNT_SLOW_MORE => {
                self.set_phase(ctx, ViscidusPhase::SlowedMore);
            }
            ViscidusPhase::SlowedMore if self.hit_count == HITCOUNT_FREEZE => {
                self.set_phase(ctx, ViscidusPhase::Frozen);
            }
            ViscidusPhase::Frozen => {
                if self.hit_count == HITCOUNT_CRACK {
                    ctx.script_text(EMOTE_CRACK, None);
                } else if self.hit_count == HITCOUNT_SHATTER {
                    ctx.script_text(EMOTE_SHATTER, None);
                } else if self.hit_count == HITCOUNT_EXPLODE {
                    self.set_phase(ctx, ViscidusPhase::Exploded);
                }
            }
            _ => {}
        }
    }

    /// One glob is gone (killed or rejoined); when none are left, begin the rejoin. upstream: the
    /// `m_lGlobesGuidList` drain in `SummonedCreatureJustDied` / `SummonedMovementInform`.
    fn glob_gone(&mut self, ctx: &mut ScriptCtx<'_>, glob: ObjectGuid, killed: bool) {
        self.globs.retain(|&g| g != glob);
        if killed {
            self.alive_globs = self.alive_globs.saturating_sub(1);
        }
        if self.globs.is_empty() && self.phase != ViscidusPhase::Rejoin {
            self.set_phase(ctx, ViscidusPhase::Rejoin);
        }
    }

    /// Ends the encounter: drops death prevention and deals himself the killing blow. upstream:
    /// `SPELL_VISCIDUS_SUICIDE`.
    fn suicide(ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        ctx.set_death_prevention(false);
        let health = ctx.health();
        ctx.deal_damage(me, health.max(1));
    }
}

impl CreatureScript for ViscidusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = ViscidusAi::default();
        ctx.set_death_prevention(true);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_VISCIDUS, ENCOUNTER_IN_PROGRESS);
        Self::cast_membrane(ctx);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_VISCIDUS, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_VISCIDUS, ENCOUNTER_FAIL);
        for &glob in &self.globs {
            ctx.despawn_creature_after(glob, 1);
        }
        self.globs.clear();
    }

    fn just_prevented_death(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Death prevention just clamps him to 1 HP — he only ever dies through the suicide path
        // (all globs killed, or a shatter below 10%). upstream: `SetDeathPrevention(true)`.
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_GLOB_OF_VISCIDUS {
            self.glob_gone(ctx, summon, true);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        match event {
            // Frost spells count while he is not yet frozen. upstream: `AI_EVENT_CUSTOM_B`.
            EVENT_FROST_HIT
                if matches!(
                    self.phase,
                    ViscidusPhase::Normal | ViscidusPhase::Slowed | ViscidusPhase::SlowedMore
                ) =>
            {
                self.increase_hit_count(ctx);
            }
            // Melee swings count only while frozen. upstream: `AI_EVENT_CUSTOM_C`.
            EVENT_MELEE_HIT if self.phase == ViscidusPhase::Frozen => {
                self.increase_hit_count(ctx);
            }
            // The freeze thawed before shattering — reset to normal (unless he already exploded).
            // upstream: `AI_EVENT_CUSTOM_A`.
            EVENT_FREEZE_FADED if self.phase != ViscidusPhase::Exploded => {
                self.phase = ViscidusPhase::Normal;
                self.hit_count = 0;
            }
            EVENT_GLOB_REACHED => self.glob_gone(ctx, sender, false),
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Resolve a pending rejoin even while inert. upstream: `HandleRejoin`.
        if let Some(remaining) = self.rejoin_ms {
            if remaining <= diff {
                self.rejoin_ms = None;
                if self.alive_globs > 0 {
                    self.set_phase(ctx, ViscidusPhase::Normal);
                } else {
                    self.set_phase(ctx, ViscidusPhase::Suicide);
                }
            } else {
                self.rejoin_ms = Some(remaining - diff);
            }
        }

        if ctx.victim().is_none() {
            return;
        }
        // While shattered (invisible, globs out) or suiciding he runs no abilities.
        if matches!(
            self.phase,
            ViscidusPhase::Exploded | ViscidusPhase::Rejoin | ViscidusPhase::Suicide
        ) {
            return;
        }

        let me = ctx.me();
        // Toxin — a toxic slime cloud under a random player.
        if self.toxin_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_SUMMON_TOXIC_SLIME)
            {
                self.toxin_ms = 30_000;
            }
        } else {
            self.toxin_ms -= diff;
        }
        // Poison Shock.
        if self.poison_shock_ms <= diff {
            if ctx.cast(me, SPELL_POISON_SHOCK) {
                self.poison_shock_ms = urand(7_000, 12_000);
            }
        } else {
            self.poison_shock_ms -= diff;
        }
        // Poisonbolt Volley.
        if self.poison_bolt_ms <= diff {
            if ctx.cast(me, SPELL_POISONBOLT_VOLLEY) {
                self.poison_bolt_ms = urand(10_000, 15_000);
            }
        } else {
            self.poison_bolt_ms -= diff;
        }
    }
}

/// A glob of Viscidus: passive, it crawls to the centre and rejoins him. upstream: the
/// `NPC_GLOB_OF_VISCIDUS` handling in `JustSummoned` / `SummonedMovementInform`.
#[derive(Default)]
pub struct GlobOfViscidusAi;

impl CreatureScript for GlobOfViscidusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Passive: it never attacks, it only crawls home to the centre. upstream: `REACT_PASSIVE` +
        // `MovePoint(1, respawnCoord)`.
        ctx.set_react_state(0);
        ctx.move_to_point(VISCIDUS_CENTER.0, VISCIDUS_CENTER.1, VISCIDUS_CENTER.2, 1);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type == POINT_MOTION_TYPE && point_id == 1 {
            // Reached Viscidus — rejoin him and vanish. upstream: `SPELL_REJOIN_VISCIDUS` + despawn.
            if let Some(viscidus) = ctx.summoner() {
                ctx.notify(viscidus, EVENT_GLOB_REACHED);
            }
            let me = ctx.me();
            ctx.despawn_creature_after(me, 1_000);
        }
    }
}

/// Viscidus's Frost Weakness procs on frost spell damage — each frost hit counts toward the freeze.
/// upstream: `ViscidusFrostWeakness::OnProc` (`SPELL_SCHOOL_MASK_FROST` → `AI_EVENT_CUSTOM_B`).
#[derive(Default)]
pub struct ViscidusFrostWeakness;

impl AuraScript for ViscidusFrostWeakness {
    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, _other: ObjectGuid, info: ProcInfo) -> bool {
        if info.school_mask & SCHOOL_MASK_FROST != 0 {
            let me = ctx.me();
            ctx.notify(me, EVENT_FROST_HIT);
        }
        // upstream: `return SPELL_AURA_PROC_OK;` (frost or not).
        true
    }
}

/// Viscidus's Freeze procs on melee swings while he is frozen (each cracks him further), and signals
/// a reset when it thaws. upstream: `ViscidusFreeze` (`OnProc` melee → `CUSTOM_C`, `OnApply` expiry →
/// `CUSTOM_A`).
#[derive(Default)]
pub struct ViscidusFreeze;

impl AuraScript for ViscidusFreeze {
    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, _other: ObjectGuid, info: ProcInfo) -> bool {
        if info.is_melee_swing {
            let me = ctx.me();
            ctx.notify(me, EVENT_MELEE_HIT);
        }
        // upstream: `return SPELL_AURA_PROC_OK;` (melee or not).
        true
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        eff_index: usize,
    ) {
        // upstream: `if (aura->GetEffIndex() == EFFECT_INDEX_1 && !apply)` — the thaw is heard
        // once, from the second of Freeze's two auras.
        if eff_index != 1 {
            return;
        }
        let me = ctx.me();
        ctx.notify(me, EVENT_FREEZE_FADED);
    }
}

// ── The Twin Emperors: Vek'lor + Vek'nilash (boss_twinemperors) ─────────────────────────────────
// upstream: boss_twinemperors.cpp.

/// The Twins encounter slot. upstream: `TYPE_TWINS`.
const TYPE_TWINS: u32 = 6;
/// Vek'lor (caster) and Vek'nilash (melee). upstream: `NPC_VEKLOR` / `NPC_VEKNILASH`.
const NPC_VEKLOR: u32 = 15_276;
const NPC_VEKNILASH: u32 = 15_275;

const SAY_VEKLOR_DEATH: i32 = -1_531_024;
/// Vek'lor's on-kill line (a `broadcast_text` id). upstream: `SAY_VEKLOR_SLAY`.
const SAY_VEKLOR_SLAY: u32 = 11_453;
const SAY_VEKNILASH_SLAY: i32 = -1_531_030;
const SAY_VEKNILASH_DEATH: i32 = -1_531_031;

/// Vek'lor's four aggro lines. upstream: `SAY_VEKLOR_AGGRO_1..4`.
const SAY_VEKLOR_AGGRO: [i32; 4] = [-1_531_019, -1_531_020, -1_531_021, -1_531_022];
/// Vek'nilash's four aggro lines. upstream: `SAY_VEKNILASH_AGGRO_1..4`.
const SAY_VEKNILASH_AGGRO: [i32; 4] = [-1_531_026, -1_531_027, -1_531_028, -1_531_029];

const SPELL_HEAL_BROTHER: u32 = 7_393;
const SPELL_TWIN_TELEPORT_VISUAL: u32 = 26_638;
const SPELL_TWIN_TELEPORT_STUN: u32 = 800;
// Vek'lor (caster).
const SPELL_EXPLODE_BUG: u32 = 804;
const SPELL_SHADOW_BOLT: u32 = 26_006;
const SPELL_BLIZZARD: u32 = 26_607;
const SPELL_TWIN_FRENZY: u32 = 27_897;
const SPELL_ARCANE_BURST: u32 = 568;
/// How far from his victim Vek'lor fights. upstream: `boss_veklorAI::Reset` `m_attackDistance`.
const VEKLOR_ATTACK_DISTANCE: f32 = 40.0;
// Vek'nilash (melee).
const SPELL_MUTATE_BUG: u32 = 802;
const SPELL_UPPERCUT: u32 = 26_007;
const SPELL_UNBALANCING_STRIKE: u32 = 26_613;
const SPELL_TWIN_BERSERK: u32 = 27_680;
const SPELL_DOUBLE_ATTACK: u32 = 18_943;
const SPELL_VIRULENT_POISON: u32 = 22_413;

/// The qiraji bugs the Emperors mutate / detonate. upstream: `NPC_QIRAJI_SCARAB`/`_SCORPION`.
const NPC_QIRAJI_SCARAB: u32 = 15_316;
const NPC_QIRAJI_SCORPION: u32 = 15_317;
/// Hostile faction a mutated bug joins. upstream: `FACTION_HOSTILE`.
const FACTION_HOSTILE: u32 = 16;

/// Within this range a Twin heals his brother (so the raid must pull them apart). upstream: the
/// `IsWithinDistInMap(..., 60.0f)` gate in `MoveInLineOfSight`.
const TWIN_HEAL_RANGE: f32 = 60.0;
/// Range to scan for a bug to mutate / detonate. upstream: the spell's own target search.
const TWIN_BUG_RANGE: f32 = 50.0;
/// The brief post-teleport pause before a Twin resumes fighting. upstream: the 2 s
/// `EMPEROR_TELEPORT_DELAY`.
const TWIN_TELEPORT_DELAY_MS: u32 = 2_000;

/// A position-swap just happened — reset threat, play the visual, and pause to re-engage. upstream:
/// the receiving side of `TeleportTwin`.
const EVENT_TWIN_SWAPPED: u32 = 1;

/// State shared by both Emperors: the link to the brother (shared health pool, mutual heal, the
/// position swap) plus the teleport-pause timer. upstream: `boss_twin_emperorsAI`.
struct TwinCommon {
    /// The *other* Emperor's entry, looked up through the instance. upstream: the `GetEntry() ==
    /// NPC_VEKLOR ? NPC_VEKNILASH : NPC_VEKLOR` switch.
    twin_entry: u32,
    /// Throttles the proximity Heal Brother check. upstream: the per-`MoveInLineOfSight` cast.
    heal_check_ms: u32,
    /// Pending re-engage after a teleport. upstream: `EMPEROR_TELEPORT_DELAY`.
    teleport_delay_ms: Option<u32>,
}

impl TwinCommon {
    fn new(twin_entry: u32) -> Self {
        TwinCommon {
            twin_entry,
            heal_check_ms: 0,
            teleport_delay_ms: None,
        }
    }

    /// The brother's guid, via the instance store. upstream: `GetSingleCreatureFromStorage`.
    fn twin(&self, ctx: &mut ScriptCtx<'_>) -> Option<ObjectGuid> {
        ctx.map_select_guid(self.twin_entry)
    }

    /// Mirrors a hit onto the brother (the shared health pool): proportional damage, or — if it
    /// would be lethal — the killing blow so both fall together. The mirror sets the brother's
    /// health directly (never re-entering the damage pipeline), so it cannot recurse. upstream:
    /// `DamageTaken` (`SPELL_TWIN_EMPATHY` / `SPELL_TWIN_SUICIDE`).
    fn mirror_damage(&self, ctx: &mut ScriptCtx<'_>, amount: u32) {
        let me = ctx.me();
        let Some(twin) = self.twin(ctx) else {
            return;
        };
        let twin_health = ctx.unit_health(twin);
        let my_max = ctx.creature_max_health(me);
        if twin_health == 0 || my_max == 0 {
            return;
        }
        let twin_max = ctx.creature_max_health(twin);
        let dam_pct = f64::from(amount) / f64::from(my_max);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a u32 health pool stays in range"
        )]
        let twin_damage = (dam_pct * f64::from(twin_max)).round() as u32;
        if twin_health <= twin_damage {
            // Bring the brother down too — outright, not through the damage pipeline. Upstream
            // casts Twin Suicide (26627, `SPELL_EFFECT_INSTAKILL`), which the reference routes
            // around `DealDamageMods` so the brother's own `DamageTaken` never fires and cannot
            // mirror the death back onto a twin whose killing blow has not landed yet.
            // upstream: `twin->CastSpell(nullptr, SPELL_TWIN_SUICIDE, TRIGGERED_OLD_TRIGGERED)`.
            ctx.instakill(twin);
        } else {
            ctx.set_creature_health(twin, twin_health - twin_damage);
        }
    }

    /// Mirrors a heal onto the living brother (the shared pool rises together) — proportional, and
    /// set directly so it never re-enters the heal pipeline. upstream: `HealedBy`.
    fn mirror_heal(&self, ctx: &mut ScriptCtx<'_>, amount: u32) {
        let me = ctx.me();
        let Some(twin) = self.twin(ctx) else {
            return;
        };
        let twin_health = ctx.unit_health(twin);
        let my_max = ctx.creature_max_health(me);
        if twin_health == 0 || my_max == 0 {
            return;
        }
        let twin_max = ctx.creature_max_health(twin);
        let heal_pct = f64::from(amount) / f64::from(my_max);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a u32 health pool stays in range"
        )]
        let twin_heal = (heal_pct * f64::from(twin_max)).round() as u32;
        let healed = twin_health.saturating_add(twin_heal).min(twin_max);
        ctx.set_creature_health(twin, healed);
    }

    /// Casts Heal Brother while the two stand within 60 yards (the keep-them-apart mechanic).
    /// upstream: the `MoveInLineOfSight` Heal Brother cast, throttled.
    fn heal_brother_tick(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.heal_check_ms > diff {
            self.heal_check_ms -= diff;
            return;
        }
        self.heal_check_ms = 1_000;
        if ctx.map_get_data(TYPE_TWINS) != ENCOUNTER_IN_PROGRESS {
            return;
        }
        if let Some(twin) = self.twin(ctx)
            && ctx.unit_health(twin) > 0
            && ctx.within_dist(twin, TWIN_HEAL_RANGE)
        {
            ctx.cast(twin, SPELL_HEAL_BROTHER);
        }
    }

    /// Counts down the post-teleport pause, re-enabling combat when it ends. upstream:
    /// `HandleDelayedAttack`.
    fn teleport_delay_tick(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if let Some(remaining) = self.teleport_delay_ms {
            if remaining <= diff {
                self.teleport_delay_ms = None;
                ctx.set_combat_script(false);
                ctx.set_melee_enabled(true);
                ctx.set_combat_movement(true);
            } else {
                self.teleport_delay_ms = Some(remaining - diff);
            }
        }
    }

    /// Suspends combat for the teleport pause. upstream: `StartDelayedAttack`.
    fn start_delayed_attack(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_combat_script(true);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
        ctx.reset_threat();
        ctx.cast_triggered_untargeted(SPELL_TWIN_TELEPORT_STUN);
        self.teleport_delay_ms = Some(TWIN_TELEPORT_DELAY_MS);
    }

    /// Whether this Twin's scripted abilities should run (not paused mid-teleport).
    fn ready(&self, ctx: &mut ScriptCtx<'_>) -> bool {
        self.teleport_delay_ms.is_none() && ctx.victim().is_some()
    }
}

/// Vek'nilash — the melee Emperor: Double Attack, Uppercut, Unbalancing Strike, Mutate Bug, and a
/// fifteen-minute Berserk. upstream: `boss_veknilashAI`.
pub struct VeknilashAi {
    common: TwinCommon,
    uppercut_ms: u32,
    unbalancing_ms: u32,
    bug_ms: u32,
    berserk_ms: u32,
    berserked: bool,
}

impl Default for VeknilashAi {
    fn default() -> Self {
        VeknilashAi {
            common: TwinCommon::new(NPC_VEKLOR),
            uppercut_ms: urand(14_000, 29_000),
            unbalancing_ms: urand(8_000, 18_000),
            bug_ms: urand(7_000, 14_000),
            berserk_ms: 15 * 60 * 1_000,
            berserked: false,
        }
    }
}

impl CreatureScript for VeknilashAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VeknilashAi::default();
        // upstream: `Reset` → `DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_DOUBLE_ATTACK,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_IN_PROGRESS);
        ctx.script_text(pick(&SAY_VEKNILASH_AGGRO), None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_VEKNILASH_SLAY, None);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_DONE);
        ctx.script_text(SAY_VEKNILASH_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_FAIL);
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, amount: &mut u32) {
        // Informational: the shared pool mirrors the blow, it never changes it. upstream's
        // `DamageTaken` leaves `damage` untouched too.
        self.common.mirror_damage(ctx, *amount);
    }

    fn healed(&mut self, ctx: &mut ScriptCtx<'_>, _healer: ObjectGuid, amount: u32) {
        self.common.mirror_heal(ctx, amount);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_TWIN_SWAPPED {
            ctx.cast_triggered_untargeted(SPELL_TWIN_TELEPORT_VISUAL);
            self.common.start_delayed_attack(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.common.teleport_delay_tick(ctx, diff);
        self.common.heal_brother_tick(ctx, diff);
        if !self.common.ready(ctx) {
            return;
        }
        let me = ctx.me();
        // Berserk after fifteen minutes.
        if !self.berserked {
            if self.berserk_ms <= diff {
                if ctx.cast(me, SPELL_TWIN_BERSERK) {
                    self.berserked = true;
                }
            } else {
                self.berserk_ms -= diff;
            }
        }
        // Uppercut a random melee target.
        if self.uppercut_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.can_reach_melee(target)
                && ctx.cast(target, SPELL_UPPERCUT)
            {
                self.uppercut_ms = urand(15_000, 30_000);
            }
        } else {
            self.uppercut_ms -= diff;
        }
        // Unbalancing Strike on the tank.
        if self.unbalancing_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_UNBALANCING_STRIKE)
            {
                self.unbalancing_ms = urand(8_000, 20_000);
            }
        } else {
            self.unbalancing_ms -= diff;
        }
        // Mutate a nearby qiraji bug into an ally-turned-foe.
        if self.bug_ms <= diff {
            if let Some(bug) = nearest_bug(ctx) {
                if ctx.cast(bug, SPELL_MUTATE_BUG) {
                    self.bug_ms = urand(10_000, 17_000);
                }
            } else {
                self.bug_ms = urand(10_000, 17_000);
            }
        } else {
            self.bug_ms -= diff;
        }
    }
}

/// Vek'lor — the caster Emperor: Shadow Bolt, Blizzard, Arcane Burst, Explode Bug, the position-swap
/// teleport, and a fifteen-minute Frenzy. He never melees and fights at range. upstream:
/// `boss_veklorAI`.
pub struct VeklorAi {
    common: TwinCommon,
    shadow_bolt_ms: u32,
    blizzard_ms: u32,
    arcane_burst_ms: u32,
    teleport_ms: u32,
    bug_ms: u32,
    berserk_ms: u32,
    berserked: bool,
    /// upstream: `AddOnKillText(SAY_VEKLOR_SLAY)` → `CombatAI::KilledUnit`. (Vek'nilash has no
    /// pool: his `KilledUnit` says his line directly, every kill.)
    on_kill: OnKillReactions,
}

/// Vek'lor's on-kill pool. upstream: `boss_twinemperors.cpp` `AddOnKillText(SAY_VEKLOR_SLAY)`.
const VEKLOR_ON_KILL: [KillReaction; 1] = [KillReaction::Text(SAY_VEKLOR_SLAY)];

impl Default for VeklorAi {
    fn default() -> Self {
        VeklorAi {
            common: TwinCommon::new(NPC_VEKNILASH),
            shadow_bolt_ms: 1_000,
            blizzard_ms: urand(15_000, 20_000),
            arcane_burst_ms: 1_000,
            teleport_ms: 35_000,
            bug_ms: urand(7_000, 14_000),
            berserk_ms: 15 * 60 * 1_000,
            berserked: false,
            on_kill: OnKillReactions::default(),
        }
    }
}

impl VeklorAi {
    /// Swaps places with Vek'nilash, wiping threat on both so the tanks re-acquire. upstream:
    /// `SPELL_TWIN_TELEPORT` → `TeleportTwin`.
    fn do_swap(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(twin) = self.common.twin(ctx) else {
            return;
        };
        let (mx, my, mz, mo) = ctx.position();
        let Some((tx, ty, tz, to)) = ctx.unit_position(twin) else {
            return;
        };
        ctx.near_teleport(tx, ty, tz, to);
        ctx.teleport_creature(twin, mx, my, mz, mo);
        ctx.cast_triggered_untargeted(SPELL_TWIN_TELEPORT_VISUAL);
        self.common.start_delayed_attack(ctx);
        // The brother resets threat, plays the visual, and pauses too.
        ctx.notify(twin, EVENT_TWIN_SWAPPED);
    }
}

impl CreatureScript for VeklorAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VeklorAi::default();
        // Vek'lor never melees — he stays at range and casts. upstream: `m_meleeEnabled = false`.
        ctx.set_melee_enabled(false);
        // He chases his victim to 40 yd, never into melee. upstream: `m_attackDistance = 40.f`
        // (the `MoveChase` offset), held here as a stance that never drops to melee.
        ctx.set_ranged_mode(true, VEKLOR_ATTACK_DISTANCE, RangeModeType::NoMeleeMode);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_IN_PROGRESS);
        ctx.script_text(pick(&SAY_VEKLOR_AGGRO), None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        self.on_kill.killed_unit(ctx, victim, &VEKLOR_ON_KILL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_DONE);
        ctx.script_text(SAY_VEKLOR_DEATH, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_TWINS, ENCOUNTER_FAIL);
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, amount: &mut u32) {
        // Informational: the shared pool mirrors the blow, it never changes it. upstream's
        // `DamageTaken` leaves `damage` untouched too.
        self.common.mirror_damage(ctx, *amount);
    }

    fn healed(&mut self, ctx: &mut ScriptCtx<'_>, _healer: ObjectGuid, amount: u32) {
        self.common.mirror_heal(ctx, amount);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_TWIN_SWAPPED {
            ctx.cast_triggered_untargeted(SPELL_TWIN_TELEPORT_VISUAL);
            self.common.start_delayed_attack(ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.on_kill.update(diff);
        self.common.teleport_delay_tick(ctx, diff);
        self.common.heal_brother_tick(ctx, diff);
        if !self.common.ready(ctx) {
            return;
        }
        let me = ctx.me();
        // Frenzy after fifteen minutes.
        if !self.berserked {
            if self.berserk_ms <= diff {
                if ctx.cast(me, SPELL_TWIN_FRENZY) {
                    self.berserked = true;
                }
            } else {
                self.berserk_ms -= diff;
            }
        }
        // Shadow Bolt on the current target (his bread and butter).
        if self.shadow_bolt_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_SHADOW_BOLT)
            {
                self.shadow_bolt_ms = 2_000;
            }
        } else {
            self.shadow_bolt_ms -= diff;
        }
        // Blizzard on a random player.
        if self.blizzard_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_BLIZZARD)
            {
                self.blizzard_ms = urand(15_000, 30_000);
            }
        } else {
            self.blizzard_ms -= diff;
        }
        // Arcane Burst — a self-centred nova, only when his top-aggro player is inside its radius.
        // upstream: the `SELECT_FLAG_PLAYER | SELECT_FLAG_USE_EFFECT_RADIUS` top-aggro gate.
        if self.arcane_burst_ms <= diff {
            if ctx
                .top_aggro_player_in_effect_radius(SPELL_ARCANE_BURST)
                .is_some()
                && ctx.cast(me, SPELL_ARCANE_BURST)
            {
                self.arcane_burst_ms = 5_000;
            }
        } else {
            self.arcane_burst_ms -= diff;
        }
        // The position swap.
        if self.teleport_ms <= diff {
            self.do_swap(ctx);
            self.teleport_ms = 35_000;
        } else {
            self.teleport_ms -= diff;
        }
        // Detonate a nearby qiraji bug.
        if self.bug_ms <= diff {
            if let Some(bug) = nearest_bug(ctx) {
                if ctx.cast(bug, SPELL_EXPLODE_BUG) {
                    self.bug_ms = urand(10_000, 17_000);
                }
            } else {
                self.bug_ms = urand(10_000, 17_000);
            }
        } else {
            self.bug_ms -= diff;
        }
    }
}

/// The nearest qiraji scarab or scorpion the Emperors prey on. upstream: the bug spells' target search.
fn nearest_bug(ctx: &mut ScriptCtx<'_>) -> Option<ObjectGuid> {
    ctx.nearest_creature(NPC_QIRAJI_SCARAB, TWIN_BUG_RANGE)
        .or_else(|| ctx.nearest_creature(NPC_QIRAJI_SCORPION, TWIN_BUG_RANGE))
}

/// Mutate Bug turns a qiraji bug hostile, poisons it, and sets it on the raid. upstream: the
/// `MutateBug` aura script (`OnApply` → faction swap + Virulent Poison + attack).
#[derive(Default)]
pub struct MutateBug;

impl AuraScript for MutateBug {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
        // upstream: `if (aura->GetEffIndex() == EFFECT_INDEX_0 && apply)` — 802 carries three
        // auras, and only the first one mutates the bug.
        if eff_index != 0 {
            return;
        }
        let bug = ctx.me();
        // `DoCastSpellIfCan(nullptr, SPELL_VIRULENT_POISON, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        if !ctx.unit_has_aura(bug, SPELL_VIRULENT_POISON) {
            ctx.cast_triggered_untargeted(SPELL_VIRULENT_POISON);
        }
        // `if (aura->GetTarget()->IsCreature())` — the turn and the charge are a creature's.
        if !bug.is_creature() {
            return;
        }
        ctx.set_creature_faction(bug, FACTION_HOSTILE);
        ctx.set_in_combat_with_zone();
        // upstream: `aura->GetTarget()->AI()->AttackClosestEnemy()`.
        ctx.attack_closest_enemy();
    }
}

// ── Ouro (boss_ouro) ────────────────────────────────────────────────────────────────────────────
// upstream: boss_ouro.cpp.

/// The Ouro encounter slot. upstream: `TYPE_OURO`.
const TYPE_OURO: u32 = 7;
const NPC_OURO: u32 = 15_517;
/// The Dirt Mound placeholder the raid engages to raise Ouro; the instance respawns it on a wipe.
/// upstream: `NPC_OURO_SPAWNER`.
const NPC_OURO_SPAWNER: u32 = 15_957;
/// The dirt mounds Ouro leaves while burrowed. upstream: `NPC_DIRT_MOUND`.
const NPC_DIRT_MOUND: u32 = 15_712;
/// The scarabs the mounds spew (the entry rides on [`SPELL_SUMMON_SCARABS`]). upstream:
/// `NPC_OURO_SCARAB`.
#[cfg(test)]
const NPC_OURO_SCARAB: u32 = 15_718;

const SPELL_OURO_SWEEP: u32 = 26_103;
const SPELL_SANDBLAST: u32 = 26_102;
const SPELL_BOULDER: u32 = 26_616;
const SPELL_OURO_BERSERK: u32 = 26_615;
const SPELL_OURO_DOUBLE_ATTACK: u32 = 18_941;
const SPELL_GROUND_RUPTURE: u32 = 26_100;
const SPELL_SUBMERGE_VISUAL: u32 = 26_063;
/// The mounds' Quake pulser (a periodic-trigger aura casting Quake 26093 every second). upstream:
/// `SPELL_DIRTMOUND_PASSIVE`. The enum's `SPELL_DREAM_FOG` (24780, "on mounds") is never cast by
/// any Ouro script: it is the Emerald Dragons' sleep cloud, cast by the Dream Fog NPC (15224)
/// from its `EventAI` (`creature_ai_scripts` 1522401).
const SPELL_DIRTMOUND_PASSIVE: u32 = 26_092;
/// Ouro raises his Sandworm Base under himself as he spawns. upstream: `SPELL_SUMMON_BASE`.
const SPELL_SUMMON_BASE: u32 = 26_133;
/// The Sandworm Base gameobject [`SPELL_SUMMON_BASE`] summons. upstream: `GO_SANDWORM_BASE`.
const GO_SANDWORM_BASE: u32 = 180_795;

/// The first mound of a burrow wears this: a 30 s periodic summon whose tick (26061, Summon Ouro)
/// raises him at that mound. upstream: `SPELL_SUMMON_OURO_TRIGG`.
const SPELL_SUMMON_OURO_TRIGG: u32 = 26_642;
/// Every other mound wears this: a periodic aura (one tick, 30 s in) its
/// `spell_periodic_scarab_trigger` script turns into [`SPELL_SUMMON_SCARABS`]. upstream:
/// `SPELL_SCARABS_PERIODIC`.
const SPELL_SCARABS_PERIODIC: u32 = 26_619;
/// The scarab summon a mound's [`SPELL_SCARABS_PERIODIC`] tick casts. upstream:
/// `SPELL_SUMMON_SCARABS`.
const SPELL_SUMMON_SCARABS: u32 = 26_060;
/// A mound's threat on the raider it picks to chase. upstream: `PickNewTarget`'s
/// `AddThreat(target, 1000000.f)`.
const DIRT_MOUND_CHASE_THREAT: f32 = 1_000_000.0;
/// The first retarget after a mound appears. upstream: `JustRespawned`'s `ResetTimer(1, 1000)`.
const DIRT_MOUND_FIRST_TARGET_MS: u32 = 1_000;
/// First mound → Ouro: its [`SPELL_SUMMON_OURO_TRIGG`] tick has come — rise here.
const EVENT_OURO_RISE_AT_MOUND: u32 = 1;
/// First mound → Ouro: the raid wiped while he was under — the encounter is over.
const EVENT_OURO_MOUND_WIPED: u32 = 2;
/// [`SPELL_SUMMON_OURO_TRIGG`] → its mound: you are the one that raises Ouro.
const EVENT_MOUND_RAISES_OURO: u32 = 3;

/// Ouro enrages below this health. upstream: the `GetHealthPercent() < 20.0f` gate.
const OURO_ENRAGE_PCT: f32 = 0.20;
/// He burrows on this cadence. upstream: the `OURO_SUBMERGE` 90 s action.
const OURO_SUBMERGE_MS: u32 = 90_000;
/// Ten seconds (ten 1 s ticks) of no reachable melee target also forces a burrow. upstream:
/// `OURO_NO_MELEE_BURROW`'s `m_burrowCounter >= 10`.
const OURO_NO_MELEE_LIMIT: u32 = 10;
/// How many mounds a burrow leaves behind. upstream: `SPELL_SUMMON_OURO_MOUNDS` (five mounds).
const OURO_MOUND_COUNT: u32 = 5;

/// Whether Ouro is fighting on the surface or burrowed (mounds out, him invisible/inert).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OuroPhase {
    Surface,
    Burrowed,
}

/// upstream: `boss_ouroAI`. An immobile sand worm: he melees what is adjacent, Boulders what is not,
/// Sweeps and Sand Blasts (wiping his own threat on the struck target), and periodically burrows —
/// leaving five Dirt Mounds to chase the raid — before re-emerging with Ground Rupture. Below 20% he
/// enrages and stops burrowing. The burrow is modelled as an invisible/inert phase on the same
/// creature, so his health simply carries across it.
pub struct OuroAi {
    phase: OuroPhase,
    sweep_ms: u32,
    sandblast_ms: u32,
    boulder_ms: u32,
    /// Countdown to his next Double Attack. upstream: the `OURO_DOUBLE_ATTACK` combat action
    /// (`urand(1000, 10000)`, then `urand(7000, 13000)` after each cast).
    double_attack_ms: u32,
    submerge_ms: u32,
    /// 1 s tick for the "no reachable melee target" burrow counter. upstream: `OURO_NO_MELEE_BURROW`.
    no_melee_ms: u32,
    no_melee_count: u32,
    /// Boulder's range gate (consecutive out-of-melee ticks). upstream: `m_rangeCheckState`.
    range_check_state: i32,
    /// Whether the next Dirt Mound he summons is the burrow's first — the one that raises him.
    /// upstream: `m_firstMound` (true on each freshly summoned Ouro, cleared by the first mound and
    /// by the enrage).
    first_mound: bool,
    enraged: bool,
    /// The live mound guids, despawned when he resurfaces. upstream: the summoned `NPC_DIRT_MOUND`s.
    mounds: Vec<ObjectGuid>,
    /// The Sandworm Base his [`SPELL_SUMMON_BASE`] raised under him, taken down as he burrows or
    /// reaches home. Survives `reset`, as upstream's member does. upstream: `m_base`.
    base: Option<ObjectGuid>,
    /// The base's heave, 300 ms into the fight and again as he resurfaces; `None` once played.
    /// upstream: the `OURO_SPAWN` combat action's `SendGameObjectCustomAnim(m_base)`.
    base_heave_ms: Option<u32>,
}

impl Default for OuroAi {
    fn default() -> Self {
        OuroAi {
            phase: OuroPhase::Surface,
            sweep_ms: 20_000,
            sandblast_ms: 25_000,
            boulder_ms: 500,
            double_attack_ms: urand(1_000, 10_000),
            submerge_ms: OURO_SUBMERGE_MS,
            no_melee_ms: 2_000,
            no_melee_count: 0,
            range_check_state: 0,
            first_mound: true,
            enraged: false,
            mounds: Vec::new(),
            base: None,
            base_heave_ms: Some(OURO_SPAWN_MS),
        }
    }
}

/// How far into the fight his Sandworm Base heaves. upstream: `AddCombatAction(OURO_SPAWN, 300u)`.
const OURO_SPAWN_MS: u32 = 300;

impl OuroAi {
    /// Takes the Sandworm Base down, if it still stands. upstream: `Burrow` / `JustReachedHome`
    /// (`go->SetLootState(GO_JUST_DEACTIVATED)` + `go->SetForcedDespawn()` on `m_base`).
    fn despawn_base(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(base) = self.base.take() {
            ctx.despawn_gameobject(base);
        }
    }

    /// Burrows: submerge visual, turn invisible and inert, leave five mounds, and schedule the
    /// resurface. upstream: `Burrow`.
    fn burrow(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.phase == OuroPhase::Burrowed {
            return;
        }
        // The burrow happens only once the (untriggered) Submerge Visual starts; one refused while
        // he is mid-cast is retried on the next tick. upstream: `Burrow` (`if
        // (DoCastSpellIfCan(nullptr, SPELL_SUBMERGE_VISUAL) == CAST_OK)`).
        if !ctx.cast_with_flags(None, SPELL_SUBMERGE_VISUAL, 0) {
            return;
        }
        ctx.set_invisible(true);
        ctx.set_combat_script(true);
        ctx.set_melee_enabled(false);
        let (x, y, z, _) = ctx.position();
        self.mounds.clear();
        // Upstream burrows by despawning; the Ouro the first mound raises is a fresh one, its
        // `m_firstMound` set again.
        self.first_mound = true;
        for i in 0..OURO_MOUND_COUNT {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a mound index below 5 is exact in f32"
            )]
            let angle = std::f32::consts::TAU * (i as f32) / (OURO_MOUND_COUNT as f32);
            let pos = (x + 15.0 * angle.cos(), y + 15.0 * angle.sin(), z, angle);
            let mound = ctx.summon_at(NPC_DIRT_MOUND, pos, TempSpawn::dead(), None, None);
            self.mounds.push(mound);
        }
        self.despawn_base(ctx);
        self.phase = OuroPhase::Burrowed;
        self.no_melee_count = 0;
    }

    /// Rises into the fight: the whole zone is pulled in, and with nobody left alive to fight
    /// the encounter fails on the spot — the slot goes FAIL and he despawns. Returns whether he is
    /// fighting.
    ///
    /// Upstream casts `SPELL_SUMMON_BASE` before the pull, so on the failing path it raises a base
    /// and takes it straight down again. Here the base lands asynchronously, after the fail would
    /// already have run, so the callers cast it only once the pull has found someone — the same
    /// end state, without a base left standing under nobody.
    ///
    /// upstream: `boss_ouroAI::JustRespawned` (`SetInCombatWithZone()`, then
    /// `if (!m_creature->IsInCombat()) JustReachedHome();`)
    fn rise_into_zone(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        ctx.set_in_combat_with_zone();
        // Fighting means someone living is on his threat list, which is all the zone pull adds:
        // the burrowed Ouro is the same creature the raid fought, so an engine-side combat flag
        // could still name a raider who died under the mounds. upstream: `Unit::IsInCombat` on the
        // freshly summoned Ouro.
        if ctx.random_player_attacker().is_some() {
            return true;
        }
        self.just_reached_home(ctx);
        false
    }

    /// Resurfaces under `mound` (the burrow's first, whose [`SPELL_SUMMON_OURO_TRIGG`] tick has
    /// come): become visible and active again and Ground Rupture the raid — or, when the raid
    /// wiped while he was under, fail the encounter instead. The other mounds are left to spew
    /// their scarabs and go on their own. upstream: the first mound's 26642 tick summoning a
    /// fresh Ouro (26061) at the mound, that Ouro's `JustRespawned` + `OURO_SPAWN` /
    /// `HandleSpawnDelay`.
    fn emerge(&mut self, ctx: &mut ScriptCtx<'_>, mound: Option<ObjectGuid>) {
        if let Some(mound) = mound
            && let Some((x, y, z, o)) = ctx.unit_position(mound)
        {
            ctx.near_teleport(x, y, z, o);
        }
        self.mounds.clear();
        self.phase = OuroPhase::Surface;
        if !self.rise_into_zone(ctx) {
            return;
        }
        // A fresh Sandworm Base under him, heaving as he bursts out of it — what the re-summoned
        // Ouro's own spawn does upstream. upstream: `JustRespawned` (`SPELL_SUMMON_BASE`) +
        // `OURO_SPAWN`.
        ctx.cast_triggered_untargeted(SPELL_SUMMON_BASE);
        self.base_heave_ms = Some(OURO_SPAWN_MS);
        ctx.set_invisible(false);
        ctx.set_combat_script(false);
        ctx.set_melee_enabled(true);
        // He turns on the closest raider and ruptures the ground under THAT one: Ground Rupture is
        // an enemy-target spell (`TARGET_UNIT_ENEMY`), which a cast at himself had refused.
        // upstream: `HandleSpawnDelay` (`AttackClosestEnemy()`, then `if (GetVictim())
        // DoCastSpellIfCan(GetVictim(), SPELL_GROUND_RUPTURE)`).
        ctx.attack_closest_enemy();
        if let Some(victim) = ctx.victim() {
            ctx.cast_with_flags(Some(victim), SPELL_GROUND_RUPTURE, 0);
        }
        self.submerge_ms = OURO_SUBMERGE_MS;
    }
}

impl CreatureScript for OuroAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // `m_base` is not a `Reset` member upstream: a wipe's `JustReachedHome` still takes the
        // base down after the evade's `Reset`.
        let base = self.base;
        *self = OuroAi::default();
        self.base = base;
        // An immobile worm: it never chases, only melees what is adjacent. upstream:
        // `SetImmobilizedState(true)` + `SetCombatMovement(false)`. His Double Attack is a combat
        // action, not a reset buff.
        ctx.set_combat_movement(false);
    }

    /// He bursts out of the sand onto a Sandworm Base and pulls the whole zone in — or, with
    /// nobody left alive to fight, fails the encounter and sinks away. upstream:
    /// `boss_ouroAI::JustRespawned` (`CastSpell(nullptr, SPELL_SUMMON_BASE,
    /// TRIGGERED_OLD_TRIGGERED)`, `SetInCombatWithZone()`, `if (!IsInCombat()) JustReachedHome()`).
    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.rise_into_zone(ctx) {
            ctx.cast_triggered_untargeted(SPELL_SUMMON_BASE);
        }
    }

    /// upstream: `boss_ouroAI::JustSummoned(GameObject*)` (`m_base = go->GetObjectGuid()`).
    fn just_summoned_gameobject(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        object: ObjectGuid,
        entry: u32,
    ) {
        if entry == GO_SANDWORM_BASE {
            self.base = Some(object);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_OURO, ENCOUNTER_IN_PROGRESS);
        ctx.set_in_combat_with_zone();
    }

    /// The burrow's first mound will raise him; every other one spews scarabs. upstream:
    /// `boss_ouroAI::JustSummoned(Creature*)` (`NPC_DIRT_MOUND`: `m_firstMound ?
    /// SPELL_SUMMON_OURO_TRIGG : SPELL_SCARABS_PERIODIC`, cast by the mound,
    /// `TRIGGERED_OLD_TRIGGERED`).
    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry != NPC_DIRT_MOUND {
            return;
        }
        let spell = if self.first_mound {
            SPELL_SUMMON_OURO_TRIGG
        } else {
            SPELL_SCARABS_PERIODIC
        };
        ctx.creature_cast_triggered_at_self(summon, spell);
        self.first_mound = false;
    }

    /// His first mound's signals: rise under it, or — the raid gone while he was under — give
    /// the encounter up. Upstream there is no Ouro to tell at either moment (he despawned as he
    /// burrowed, and the mound's tick summons a fresh one), so these stand in for that summon and
    /// for there being nobody left to raise. upstream: `SPELL_SUMMON_OURO_TRIGG`'s 26061 summon;
    /// `npc_ouro_moundAI::EnterEvadeMode` (`SetData(TYPE_OURO, FAIL)`).
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        if self.phase != OuroPhase::Burrowed {
            return;
        }
        match event {
            EVENT_OURO_RISE_AT_MOUND => self.emerge(ctx, Some(sender)),
            EVENT_OURO_MOUND_WIPED => self.just_reached_home(ctx),
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.map_set_data(TYPE_OURO, ENCOUNTER_DONE);
        for &mound in &self.mounds {
            ctx.despawn_creature_after(mound, 1);
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        for &mound in &self.mounds {
            ctx.despawn_creature_after(mound, 1);
        }
        self.mounds.clear();
    }

    /// A wipe ends with him gone: the slot fails (which respawns the Ouro Spawner for the next
    /// pull), he despawns, and so does his Sandworm Base. upstream:
    /// `boss_ouroAI::JustReachedHome` (`SetData(TYPE_OURO, FAIL)` + `ForcedDespawn()` + the base's
    /// `SetLootState(GO_JUST_DEACTIVATED)` / `SetForcedDespawn()`).
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_OURO, ENCOUNTER_FAIL);
        let me = ctx.me();
        ctx.despawn_creature_after(me, 1);
        self.despawn_base(ctx);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // Sand Blast wipes Ouro's threat on whoever it lands on. upstream: `SpellHitTarget` →
        // `modifyThreatPercent(target, -100)`.
        if spell == SPELL_SANDBLAST {
            ctx.modify_threat_pct(target, -100);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // While burrowed he waits on his first mound to raise him.
        if self.phase == OuroPhase::Burrowed {
            return;
        }

        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();

        // His Sandworm Base heaves as he bursts out of it. upstream: `OURO_SPAWN`'s
        // `go->SendGameObjectCustomAnim(m_base)` (animation 0).
        if let Some(remaining) = self.base_heave_ms {
            if remaining <= diff {
                self.base_heave_ms = None;
                if let Some(base) = self.base {
                    ctx.send_gameobject_custom_anim(base, 0);
                }
            } else {
                self.base_heave_ms = Some(remaining - diff);
            }
        }

        // Enrage below 20% — and stop burrowing for good. upstream: `OURO_ENRAGE`.
        if !self.enraged && ctx.health_pct() < OURO_ENRAGE_PCT && ctx.cast(me, SPELL_OURO_BERSERK) {
            self.enraged = true;
            // upstream: `m_firstMound = false; // in order to avoid spawning more ouros`.
            self.first_mound = false;
        }

        // Burrow on the 90 s cadence (unless enraged). upstream: `OURO_SUBMERGE`.
        if !self.enraged {
            if self.submerge_ms <= diff {
                self.burrow(ctx);
                return;
            }
            self.submerge_ms -= diff;
        }

        // Sweep — a self-centred knockback.
        if self.sweep_ms <= diff {
            if ctx.cast(me, SPELL_OURO_SWEEP) {
                self.sweep_ms = 20_000;
            }
        } else {
            self.sweep_ms -= diff;
        }
        // Sand Blast.
        if self.sandblast_ms <= diff {
            if ctx.cast(me, SPELL_SANDBLAST) {
                self.sandblast_ms = 25_000;
            }
        } else {
            self.sandblast_ms -= diff;
        }
        // Double Attack — an untriggered self-buff, rearmed only once it goes off. upstream:
        // `OURO_DOUBLE_ATTACK` (`if (DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK) == CAST_OK)
        // ResetCombatAction(action, urand(7000, 13000))`).
        if self.double_attack_ms <= diff {
            if ctx.cast_with_flags(None, SPELL_OURO_DOUBLE_ATTACK, 0) {
                self.double_attack_ms = urand(7_000, 13_000);
            }
        } else {
            self.double_attack_ms -= diff;
        }
        // Boulder a ranged target when nothing is in melee (the kite punisher). upstream:
        // `OURO_BOULDER`'s range gate.
        if self.boulder_ms <= diff {
            let mut timer = 500;
            let in_melee = ctx.victim().is_some_and(|v| ctx.can_reach_melee(v));
            if in_melee {
                self.range_check_state = -1;
            } else {
                self.range_check_state += 1;
                if self.range_check_state > 1
                    && let Some(target) = ctx.random_player_attacker()
                    && ctx.cast(target, SPELL_BOULDER)
                {
                    timer = 2_500;
                }
            }
            self.boulder_ms = timer;
        } else {
            self.boulder_ms -= diff;
        }
        // No reachable melee target for ten seconds also forces a burrow. upstream:
        // `OURO_NO_MELEE_BURROW`.
        if !self.enraged {
            if self.no_melee_ms <= diff {
                self.no_melee_ms = 1_000;
                let in_melee = ctx.victim().is_some_and(|v| ctx.can_reach_melee(v));
                if in_melee {
                    self.no_melee_count = 0;
                } else {
                    self.no_melee_count += 1;
                    if self.no_melee_count >= OURO_NO_MELEE_LIMIT {
                        self.burrow(ctx);
                    }
                }
            } else {
                self.no_melee_ms -= diff;
            }
        }
    }
}

/// A Dirt Mound left behind while Ouro is burrowed: it pulses Quake and chases a fresh random
/// raider every 5-10 s. The burrow's first mound raises Ouro at its 30 s [`SPELL_SUMMON_OURO_TRIGG`]
/// tick, every other one spews scarabs at its [`SPELL_SCARABS_PERIODIC`] tick, and each despawns
/// once it has. upstream: `npc_ouro_moundAI`.
#[derive(Default)]
pub struct DirtMoundAi {
    /// Countdown to the next chase. Armed by the spawn, not by a reset. upstream: custom action 1.
    retarget_ms: Option<u32>,
    /// Whether this mound wears [`SPELL_SUMMON_OURO_TRIGG`]. Upstream's `EnterEvadeMode` reads
    /// the aura before its base strips it; here the evade has shed the mound's auras by the time
    /// the script hears it, so the aura's application records it. upstream:
    /// `HasAura(SPELL_SUMMON_OURO_TRIGG)`.
    raises_ouro: bool,
}

impl DirtMoundAi {
    /// Pulls the zone in, forgets everyone, and fixes on a random player with overwhelming threat.
    /// upstream: `PickNewTarget` (`SetInCombatWithZone()`, `DoResetThreat()`,
    /// `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 0, nullptr, SELECT_FLAG_PLAYER)` →
    /// `AddThreat(target, 1000000.f)` + `AttackStart(target)`, `ResetTimer(1, urand(5000, 10000))`).
    fn pick_new_target(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_in_combat_with_zone();
        ctx.reset_threat();
        if let Some(target) = ctx.random_player_attacker() {
            ctx.add_threat(target, DIRT_MOUND_CHASE_THREAT);
            ctx.attack(target);
        }
        self.retarget_ms = Some(urand(5_000, 10_000));
    }
}

impl CreatureScript for DirtMoundAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The Quake pulser, unless it is already on; the mound's Reset casts only the passive.
        // upstream: `npc_ouro_moundAI::Reset` (`DoCastSpellIfCan(nullptr, SPELL_DIRTMOUND_PASSIVE,
        // CAST_AURA_NOT_PRESENT | CAST_TRIGGERED)`).
        ctx.cast_with_flags(
            None,
            SPELL_DIRTMOUND_PASSIVE,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_respawned(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: `JustRespawned` → `ResetTimer(1, 1000)` ("delayed first target").
        self.retarget_ms = Some(DIRT_MOUND_FIRST_TARGET_MS);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        // The mound that would raise Ouro gives the encounter up on a wipe. upstream:
        // `EnterEvadeMode` (`if (HasAura(SPELL_SUMMON_OURO_TRIGG)) SetData(TYPE_OURO, FAIL)`).
        // The burrowed Ouro this port keeps alive (see [`OuroAi::on_notify`]) goes with it.
        if self.raises_ouro {
            ctx.map_set_data(TYPE_OURO, ENCOUNTER_FAIL);
            if let Some(ouro) = ctx.summoner() {
                ctx.notify(ouro, EVENT_OURO_MOUND_WIPED);
            }
        }
        // Despawn on a wipe. upstream: `EnterEvadeMode` → `ForcedDespawn(1000)`.
        ctx.despawn_creature_after(me, 1_000);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == EVENT_MOUND_RAISES_OURO {
            self.raises_ouro = true;
        }
    }

    /// Whatever its periodic aura summoned (scarabs, or Ouro himself), the mound is spent.
    /// upstream: `npc_ouro_moundAI::JustSummoned` (`ForcedDespawn(1)`).
    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        let me = ctx.me();
        ctx.despawn_creature_after(me, 1);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The chase runs in and out of combat alike (upstream's default `TIMER_ALWAYS`).
        match self.retarget_ms {
            Some(remaining) if remaining <= diff => self.pick_new_target(ctx),
            Some(remaining) => self.retarget_ms = Some(remaining - diff),
            None => {}
        }
    }
}

/// Summon Ouro Scarabs Periodic (26619) — the aura carries no trigger spell; its tick has the mound
/// cast the scarab summon itself, naming nothing. upstream: `boss_ouro.cpp` `PeriodicScarabTrigger`
/// (`RegisterSpellScript("spell_periodic_scarab_trigger")`: `data.spellInfo =
/// SPELL_SUMMON_SCARABS`, `data.caster = aura->GetTarget()`, `data.target = nullptr`).
pub struct PeriodicScarabTrigger;

impl AuraScript for PeriodicScarabTrigger {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        ctx.cast_triggered_untargeted(SPELL_SUMMON_SCARABS);
    }
}

/// Summon Ouro (26642) on the burrow's first mound. Its 30 s tick would summon a fresh Ouro
/// (26061) at the mound, which the mound's `JustSummoned` answers by despawning. This port keeps
/// the burrowed Ouro alive and hidden instead of despawning and re-summoning him (his health
/// carries across without upstream's Ouro Trigger relay), so the tick raises *him* at the mound and
/// the mound is spent the same way. upstream: `boss_ouro.cpp` `JustSummoned(NPC_DIRT_MOUND)`
/// (`SPELL_SUMMON_OURO_TRIGG`) and `npc_ouro_moundAI::JustSummoned` (`ForcedDespawn(1)`).
pub struct SummonOuroAtMound;

impl AuraScript for SummonOuroAtMound {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        let mound = ctx.me();
        ctx.notify(mound, EVENT_MOUND_RAISES_OURO);
    }

    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let mound = ctx.me();
        if let Some(ouro) = ctx.summoner() {
            ctx.notify(ouro, EVENT_OURO_RISE_AT_MOUND);
        }
        ctx.despawn_creature_after(mound, 1);
    }
}

/// The spawner that seeds the encounter: when the raid engages it, it summons Ouro and steps aside.
/// upstream: `npc_ouro_spawnerAI`.
#[derive(Default)]
pub struct OuroSpawnerAi {
    summoned: bool,
}

impl CreatureScript for OuroSpawnerAi {
    /// Re-armed on every (re)spawn, so a spawner the instance brings back after a wipe raises Ouro
    /// again. upstream: `npc_ouro_spawnerAI::Reset` (`m_bHasSummoned = false` +
    /// `DoCastSpellIfCan(nullptr, SPELL_DIRTMOUND_PASSIVE, CAST_AURA_NOT_PRESENT | CAST_TRIGGERED)`).
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.summoned = false;
        let me = ctx.me();
        if !ctx.unit_has_aura(me, SPELL_DIRTMOUND_PASSIVE) {
            ctx.cast_triggered_untargeted(SPELL_DIRTMOUND_PASSIVE);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if self.summoned {
            return;
        }
        self.summoned = true;
        let (x, y, z, o) = ctx.position();
        let attack = ctx.random_player_attacker();
        // upstream: `SummonCreature(NPC_OURO, …, TEMPSPAWN_DEAD_DESPAWN, 0, true)` — an active
        // object.
        let ouro = ctx.summon_at(NPC_OURO, (x, y, z, o), TempSpawn::dead(), attack, None);
        ctx.make_active_object(ouro);
    }

    /// Step aside once Ouro has landed, for a week: only the instance's FAIL respawn brings the
    /// spawner back for another pull. upstream: `npc_ouro_spawnerAI::JustSummoned`
    /// (`ForcedDespawn()` + `SetRespawnDelay(604800)`).
    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry == NPC_OURO {
            let me = ctx.me();
            ctx.despawn_creature_after(me, 1);
            ctx.set_respawn_delay(OURO_SPAWNER_RESPAWN_SECS);
        }
    }
}

/// The Ouro Spawner's respawn once it has raised him: a week. upstream: `SetRespawnDelay(604800)`.
const OURO_SPAWNER_RESPAWN_SECS: u32 = 604_800;

// ── C'Thun phase 1: the Eye of C'Thun (boss_eye_of_cthun) ───────────────────────────────────────
// upstream: boss_cthun.cpp (`boss_eye_of_cthunAI`). Phase 2 (the C'Thun body, stomach, flesh/giant
// tentacles, the weaken window) is a separate unit.

/// The C'Thun encounter slot. upstream: `TYPE_CTHUN`.
const TYPE_CTHUN: u32 = 8;
const NPC_EYE_OF_CTHUN: u32 = 15_589;
const NPC_CTHUN: u32 = 15_727;
// The Claw Tentacle (15725) and the Eye Tentacle (15726) are named only by Birth
// ([`BirthTentacles`]): both come from summon spells that carry the entry themselves — the eight
// [`SPELL_SUMMON_EYE_TENTACLE`] and the Claw Tentacle's 26140, cast by the raider
// [`SPELL_SUMMON_HOOK_TENTACLES_1`]'s scan strikes. The Eye's `JustSummoned(NPC_CLAW_TENTACLE)`
// arm is unreachable upstream for that reason (the raider, not the Eye, is the summoner), so it has
// no counterpart.

/// The green chain beam — first three casts always hit the victim, then it leaps to random targets.
/// upstream: `SPELL_EYE_BEAM` / `SPELL_EYE_BEAM_INIT`.
const SPELL_EYE_BEAM: u32 = 26_134;
const SPELL_EYE_BEAM_INIT: u32 = 32_950;
/// The rotating-laser sweep cast through the Dark Glare sub-phase. upstream: `SPELL_DARK_GLARE`.
const SPELL_DARK_GLARE: u32 = 26_029;
/// The invisibility / stealth-detect self-buff the Eye wears. upstream: `SPELL_INVIS_AND_STEALTH_DETECT`.
const SPELL_INVIS_AND_STEALTH_DETECT: u32 = 18_950;

/// How many opening Eye Beams always strike the current victim. upstream: the `m_eyeBeamCount == 3`.
const EYE_BEAM_INIT_COUNT: u8 = 3;
/// The Eye Beam sub-phase length before the Dark Glare sweep. upstream: the rotate cadence.
const EYE_BEAM_PHASE_MS: u32 = 50_000;
/// The Dark Glare sweep length. upstream: the 40 s `ResetTimer(EYECTHUN_END_DARKGLARE, 40000)`.
const DARK_GLARE_PHASE_MS: u32 = 40_000;
/// Radius to scan the chamber for raiders — both halves of the encounter use it, because upstream
/// runs both off the same `SpellRadius.dbc` index 12: wipe detection (`SPELL_CHECK_RESET_AURA`
/// 26255 → `Check Reset` 26256) and, in phase 2, every tentacle spell's victim pick
/// (`SPELL_SUMMON_MOUTH_TENTACLES_2` 26237, `SPELL_SUMMON_GIANT_HOOKS_2` 26217,
/// `SPELL_GIANT_EYE_TENTACLES_2` 26767).
///
/// All four select `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` — an **area** scan around C'Thun, never
/// his threat list. That distinction is the whole of report 88's second half: see
/// [`CthunBodyAi::random_chamber_target`].
///
/// upstream: `SPELL_CHECK_RESET_AURA` / `SummonCThunTentacles`.
const CTHUN_RESET_RANGE: f32 = 120.0;
/// How often the encounter checks whether anyone is left to fight. upstream: the 10 s periodic
/// trigger of `SPELL_CHECK_RESET_AURA` (26255).
const CTHUN_CHECK_RESET_MS: u32 = 10_000;
/// The Eye's comeback clock after a C'Thun wipe (either phase), overriding its 7-day DB respawn so
/// the raid can retry. upstream: `SetRespawnDelay(60, true)` in both `EnterEvadeMode`s and the
/// instance's `GetSpawnManager().RespawnCreature(dbGuid, 60)`.
const EYE_WIPE_RESPAWN_SECS: u32 = 60;
/// The eight `SPELL_SUMMON_EYE_TENTACLE_*` spells, cast as a set each cycle.
///
/// They are NOT interchangeable and must all be cast: each is one `SUMMON_WILD` of Eye Tentacle
/// (15726) at radius index 10, and each carries a DIFFERENT caster-relative implicit target — 47
/// front, 50 right, 48 back, 49 left, then the four diagonals 41/42/43/44 — so together they ring
/// C'Thun. Summoning the count directly instead (on a random attacker, as this did) put all eight on
/// one spot, which with a single player in the room is indistinguishable from one tentacle: in-game
/// report 88, "I only got one tentacle".
///
/// upstream: `boss_cthun.cpp` `PeriodicSummonEyeTrigger::OnPeriodicTrigger` (:597-610) — the
/// `eyeTentaclesSpells[]` loop.
const SPELL_SUMMON_EYE_TENTACLE: [u32; 8] = [
    26_144, 26_145, 26_146, 26_147, 26_148, 26_149, 26_150, 26_151,
];

/// The Eye's 45 s periodic aura whose every tick erupts the Eye Tentacle ring. upstream:
/// `SPELL_SUMMON_EYE_TENTACLES`.
const SPELL_SUMMON_EYE_TENTACLES: u32 = 26_152;
/// The body's 30 s twin of [`SPELL_SUMMON_EYE_TENTACLES`]. upstream: `SPELL_SUMMON_EYE_TENTACLES_P2`.
const SPELL_SUMMON_EYE_TENTACLES_P2: u32 = 26_769;
/// The Eye's 8 s periodic aura whose every tick casts the one-raider Claw Tentacle scan (26398).
/// upstream: `SPELL_SUMMON_HOOK_TENTACLES_1`.
const SPELL_SUMMON_HOOK_TENTACLES_1: u32 = 26_397;
/// The body's 10 s periodic aura whose every tick casts the one-raider Mouth Tentacle scan (26237).
/// upstream: `SPELL_SUMMON_MOUTH_TENTACLES_1`.
const SPELL_SUMMON_MOUTH_TENTACLES_1: u32 = 26_236;

/// The two Eye Tentacle auras, 26152 on the Eye (every 45 s) and 26769 on the body (every 30 s):
/// neither names a trigger spell, so every tick is this script erupting the ring around the aura's
/// caster, by casting the eight real [`SPELL_SUMMON_EYE_TENTACLE`] spells and letting each
/// resolve its own compass destination.
///
/// Both phases share it, as upstream's one script does. Hand-placing eight copies at one raider's
/// feet is how report 88's "I only got one tentacle" came about.
///
/// upstream: `boss_cthun.cpp` `PeriodicSummonEyeTrigger::OnPeriodicTrigger`
/// (`RegisterSpellScript("spell_cthun_periodic_eye_trigger")`).
pub struct PeriodicSummonEyeTrigger;

impl AuraScript for PeriodicSummonEyeTrigger {
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> world_core::scripts::PeriodicTriggerAction {
        world_core::scripts::PeriodicTriggerAction::Suppress
    }

    fn on_periodic_trigger(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        for spell in SPELL_SUMMON_EYE_TENTACLE {
            ctx.creature_cast_triggered_untargeted(caster, spell);
        }
    }
}

/// Puts a periodic tentacle aura on the script's creature unless it already wears it. upstream:
/// `DoCastSpellIfCan(nullptr, spell, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
fn cast_aura_if_absent(ctx: &mut ScriptCtx<'_>, spell: u32) {
    let me = ctx.me();
    if !ctx.unit_has_aura(me, spell) {
        ctx.cast_triggered_untargeted(spell);
    }
}

/// The Eye notifies the body it has fallen — wake C'Thun. upstream: `AI_EVENT_CUSTOM_A` to `NPC_CTHUN`.
const EVENT_EYE_DIED: u32 = 1;

/// The two halves of phase 1. upstream: the Eye Beam targeting vs. the rotation/Dark Glare sub-phase.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EyePhase {
    EyeBeam,
    DarkGlare,
}

/// upstream: `boss_eye_of_cthunAI`. The immobile floating eye: it opens with three Eye Beams on its
/// victim, then alternates a ~50 s Eye-Beam sub-phase (the green chain beam on random raiders) with a
/// ~40 s Dark Glare sweep (it stops targeting and rotates, raking the room), all while erupting Eye
/// and Claw Tentacles through its two periodic auras (26152, 26397). Killing it wakes the C'Thun
/// body. The Dark Glare's exact swept-cone geometry is approximated — the engine has no
/// rotating-cone hit test — so it casts on the rotating facing.
pub struct EyeOfCthunAi {
    phase: EyePhase,
    eye_beam_init_left: u8,
    init_cast_ms: u32,
    /// Time left in the current sub-phase. upstream: the rotate / `EYECTHUN_END_DARKGLARE` timers.
    phase_ms: u32,
    eye_beam_ms: u32,
    dark_glare_ms: u32,
    glare_angle: f32,
    reset_check_ms: u32,
}

impl Default for EyeOfCthunAi {
    fn default() -> Self {
        EyeOfCthunAi {
            phase: EyePhase::EyeBeam,
            eye_beam_init_left: EYE_BEAM_INIT_COUNT,
            init_cast_ms: 1,
            phase_ms: EYE_BEAM_PHASE_MS,
            eye_beam_ms: 3_000,
            dark_glare_ms: 0,
            glare_angle: 0.0,
            reset_check_ms: 5_000,
        }
    }
}

impl EyeOfCthunAi {
    /// The wipe: every tentacle and portal in the chamber is despawned, the tentacle auras come
    /// off, the Eye despawns onto its 60 s comeback clock (not its 7-day DB respawn) and the
    /// encounter fails. upstream: `boss_eye_of_cthunAI::EnterEvadeMode` (`DoCastSpellIfCan(nullptr,
    /// SPELL_DESPAWN_TENTACLES, TRIGGERED_OLD_TRIGGERED)`, `RemoveAurasDueToSpell` of 26397 / 26152,
    /// `SetRespawnDelay(60, true)`, `ForcedDespawn()`, `SetData(TYPE_CTHUN, FAIL)`).
    fn wipe(ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        // Triggered, as upstream means it — see UPSTREAM_BUGS.md (Script casts hand a
        // `TriggerCastFlags` value to `DoCastSpellIfCan`'s `CastFlags`).
        ctx.cast_triggered_untargeted(SPELL_DESPAWN_TENTACLES);
        ctx.remove_unit_aura(me, SPELL_SUMMON_HOOK_TENTACLES_1);
        ctx.remove_unit_aura(me, SPELL_SUMMON_EYE_TENTACLES);
        ctx.set_respawn_delay(EYE_WIPE_RESPAWN_SECS);
        ctx.map_set_data(TYPE_CTHUN, ENCOUNTER_FAIL);
        ctx.despawn_creature_after(me, 1);
    }
}

impl CreatureScript for EyeOfCthunAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = EyeOfCthunAi::default();
        // A floating eye: never moves or melees. upstream: the `SetMeleeEnabled/CombatMovement(false)`.
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_INVIS_AND_STEALTH_DETECT)` — untriggered.
        ctx.cast_with_flags(None, SPELL_INVIS_AND_STEALTH_DETECT, 0);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_CTHUN, ENCOUNTER_IN_PROGRESS);
        ctx.set_in_combat_with_zone();
        // Start periodically summoning Eye and Claw Tentacles: the 45 s ring (26152, through
        // `PeriodicSummonEyeTrigger`) and the 8 s one-raider scan (26397 → 26398, whose struck
        // raider casts 26140 through `SummonCThunTentacles`). upstream: `Aggro`'s
        // `DoCastSpellIfCan(nullptr, SPELL_SUMMON_EYE_TENTACLES / SPELL_SUMMON_HOOK_TENTACLES_1,
        // CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        cast_aura_if_absent(ctx, SPELL_SUMMON_EYE_TENTACLES);
        cast_aura_if_absent(ctx, SPELL_SUMMON_HOOK_TENTACLES_1);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Wake the body; it transforms and takes over after a short delay. The encounter slot stays
        // IN_PROGRESS — only the C'Thun body marks it DONE. upstream: `AI_EVENT_CUSTOM_A` → `NPC_CTHUN`.
        if let Some(cthun) = ctx.map_select_guid(NPC_CTHUN) {
            ctx.notify(cthun, EVENT_EYE_DIED);
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe despawns the Eye, and it returns on a 60 s clock (not its 7-day DB respawn) so
        // the raid can re-pull.
        Self::wipe(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();

        // Wipe detection, only while fighting: upstream applies `SPELL_CHECK_RESET_AURA` on Aggro
        // and removes it on evade, so the "nobody left in the chamber" scan never runs idle. When
        // it trips, the Eye evades. upstream: `CheckReset` → `SPELL_RESET_ENCOUNTER` →
        // `EnterEvadeMode`.
        if self.reset_check_ms <= diff {
            self.reset_check_ms = 5_000;
            if ctx.players_within(CTHUN_RESET_RANGE) == 0 {
                Self::wipe(ctx);
                return;
            }
        } else {
            self.reset_check_ms -= diff;
        }

        // Opening salvo: three Eye Beams glued to the victim, then the phase loop begins.
        if self.eye_beam_init_left > 0 {
            if self.init_cast_ms <= diff {
                if let Some(victim) = ctx.victim()
                    && ctx.cast(victim, SPELL_EYE_BEAM_INIT)
                {
                    self.eye_beam_init_left -= 1;
                    self.init_cast_ms = urand(3_000, 5_000);
                }
            } else {
                self.init_cast_ms -= diff;
            }
            return;
        }

        match self.phase {
            EyePhase::EyeBeam => {
                if self.eye_beam_ms <= diff {
                    if let Some(target) = ctx.random_player_attacker()
                        && ctx.cast(target, SPELL_EYE_BEAM)
                    {
                        self.eye_beam_ms = 3_000;
                    }
                } else {
                    self.eye_beam_ms -= diff;
                }
                if self.phase_ms <= diff {
                    // Begin the Dark Glare sweep: stop targeting and rotate.
                    self.phase = EyePhase::DarkGlare;
                    self.phase_ms = DARK_GLARE_PHASE_MS;
                    self.dark_glare_ms = 0;
                    ctx.set_combat_script(true);
                } else {
                    self.phase_ms -= diff;
                }
            }
            EyePhase::DarkGlare => {
                if self.dark_glare_ms <= diff {
                    self.dark_glare_ms = 1_500;
                    // Rotate a touch and rake the new facing. upstream: the `PeriodicRotate` +
                    // Dark Glare (we lack a swept-cone hit test, so this approximates the sweep).
                    self.glare_angle = (self.glare_angle + std::f32::consts::FRAC_PI_8)
                        .rem_euclid(std::f32::consts::TAU);
                    ctx.set_facing(self.glare_angle);
                    ctx.cast(me, SPELL_DARK_GLARE);
                } else {
                    self.dark_glare_ms -= diff;
                }
                if self.phase_ms <= diff {
                    // Resume Eye Beam targeting.
                    self.phase = EyePhase::EyeBeam;
                    self.phase_ms = EYE_BEAM_PHASE_MS;
                    self.eye_beam_ms = 0;
                    ctx.set_combat_script(false);
                } else {
                    self.phase_ms -= diff;
                }
            }
        }
    }
}

// ── C'Thun phase 2: the body (boss_cthun) + the giant claw tentacle ─────────────────────────────
// upstream: boss_cthun.cpp (`boss_cthunAI`, `npc_giant_claw_tentacleAI`).

/// The stomach / flesh-tentacle locations. upstream: `cthunLocations`.
const FLESH_TENTACLE_POS: [(f32, f32, f32, f32); 2] = [
    (-8571.472, 1990.2048, -98.777_855, 1.012_291),
    (-8525.083, 1994.7125, -98.255_325, 2.583_087),
];
/// Where an ejected raider is flung to. upstream: `cthunLocations[3]`. (Where a swallowed one lands,
/// `cthunLocations[2]`, is the stomach teleport's own `spell_target_position` row.)
const STOMACH_OUT_POS: (f32, f32, f32, f32) = (-8576.06, 1985.8359, 100.220_33, 6.108_652);

const NPC_FLESH_TENTACLE: u32 = 15_802;
/// The invisible World Trigger standing in the stomach (and at C'Thun's foot) that casts the exit
/// chain's spells. Both are ordinary DB spawns. upstream: `NPC_WORLD_TRIGGER`.
const NPC_WORLD_TRIGGER: u32 = 15_384;

const SPELL_CTHUN_TRANSFORM: u32 = 26_232;
const SPELL_CTHUN_VULNERABLE: u32 = 26_235;
/// The stacking stomach damage-over-time. It doubles as the "this raider is digesting" marker —
/// exactly as upstream uses it: the area trigger at C'Thun's foot fires only for a player carrying
/// it, and the eject spell strips it. upstream: `SPELL_DIGESTIVE_ACID`.
const SPELL_DIGESTIVE_ACID: u32 = 26_476;
/// The Mouth Tentacle's swallow: its rider is mounted on the tentacle (effect 0, `MOUNTED` 15778),
/// stunned (effect 1) and the Giant Tentacle Portal (15910) opens under them (effect 2). The ride's
/// end is the port into the stomach — see [`CThunMouthTentacle`].
/// upstream: `SPELL_SUMMON_MOUTH_TENTACLE`.
const SPELL_SUMMON_MOUTH_TENTACLE: u32 = 26_332;
/// The stomach teleport (`spell_target_position` → `cthunLocations[2]`, -8563.56, 2040.69, -97);
/// its effect 1 triggers the
/// 26479 script effect that starts the Digestive Acid. upstream: `SPELL_DIGESTIVE_ACID_TELEPORT`.
const SPELL_DIGESTIVE_ACID_TELEPORT: u32 = 26_220;
/// Summons the Exit Trigger (15800) that knocks a raider standing on the stomach platform clear.
/// upstream: `SPELL_EXIT_STOMACH`.
const SPELL_EXIT_STOMACH: u32 = 26_221;
/// Completes the eject at C'Thun's foot: a knockback into the room, and the effect-1 script arm
/// that strips Digestive Acid. upstream: `SPELL_EXIT_STOMACH_EFFECT` + the `ExitStomach` script.
const SPELL_EXIT_STOMACH_EFFECT: u32 = 26_230;
/// Kills whoever is still digesting when the encounter resets — C'Thun cannot be soloed.
/// upstream: `SPELL_PORT_OUT_STOMACH_EFFECT` (a `SPELL_EFFECT_INSTAKILL`).
const SPELL_PORT_OUT_STOMACH_EFFECT: u32 = 26_648;
const SPELL_GIANT_GROUND_RUPTURE: u32 = 26_478;
const SPELL_GROUND_TREMOR: u32 = 6_524;
/// C'Thun's 60 s periodic aura whose every tick casts 26217 on the chamber. upstream:
/// `SPELL_SUMMON_GIANT_HOOKS_1`.
const SPELL_SUMMON_GIANT_HOOKS_1: u32 = 26_213;
/// The chamber scan 26213 triggers; [`SummonCThunTentacles`] makes its victim cast 26216.
/// upstream: `SPELL_SUMMON_GIANT_HOOKS_2`.
const SPELL_SUMMON_GIANT_HOOKS_2: u32 = 26_217;
/// Erupts a Giant Claw Tentacle (15728) under its caster. upstream: `SPELL_SUMMON_GIANT_HOOK_TENTACLE`.
const SPELL_SUMMON_GIANT_HOOK_TENTACLE: u32 = 26_216;
/// C'Thun's 60 s periodic aura whose every tick casts 26767 on the chamber. upstream:
/// `SPELL_GIANT_EYE_TENTACLES_1`.
const SPELL_GIANT_EYE_TENTACLES_1: u32 = 26_766;
/// The chamber scan 26766 triggers; [`SummonCThunTentacles`] makes its victim cast 26768.
/// upstream: `SPELL_GIANT_EYE_TENTACLES_2`.
const SPELL_GIANT_EYE_TENTACLES_2: u32 = 26_767;
/// Erupts a Giant Eye Tentacle (15334) under its caster. upstream: `SPELL_SUMMON_GIANT_EYE_TENTACLE`.
const SPELL_SUMMON_GIANT_EYE_TENTACLE: u32 = 26_768;
/// The Mouth Tentacle scan. upstream: `SPELL_SUMMON_MOUTH_TENTACLES_2`.
const SPELL_SUMMON_MOUTH_TENTACLES_2: u32 = 26_237;
/// Phase 1's Claw Tentacle scan, and the summon its victim casts. upstream:
/// `SPELL_SUMMON_HOOK_TENTACLES_2` / `SPELL_SUMMON_HOOK_TENTACLE`.
const SPELL_SUMMON_HOOK_TENTACLES_2: u32 = 26_398;
const SPELL_SUMMON_HOOK_TENTACLE: u32 = 26_140;
/// How long a failed first Giant Tentacle cast waits before trying again. upstream: the
/// `ResetCombatAction(action, 30000)` failure arm of `CTHUN_CLAWTENTACLEDELAY` / `CTHUN_EYETENTACLEDELAY`.
const GIANT_TENTACLE_RETRY_MS: u32 = 30_000;
const EMOTE_WEAKENED: u32 = 11_476;

/// Two Flesh Tentacles in the stomach; both dead → he is Weakened. upstream: `MAX_FLESH_TENTACLES`.
const MAX_FLESH_TENTACLES: u32 = 2;
/// The Weakened (vulnerable) window once the Flesh Tentacles fall. upstream: the 45 s timer.
const CTHUN_WEAKENED_MS: u32 = 45_000;
/// How far the stomach area triggers look for their World Trigger. upstream: the `20.0f` of
/// `GetClosestCreatureWithEntry(player, NPC_WORLD_TRIGGER, 20.0f)`.
const STOMACH_TRIGGER_SEARCH_YD: f32 = 20.0;

/// The body's three states. upstream: dormant → armored (`SPELL_CARAPACE_CTHUN`) → weakened
/// (`SPELL_CTHUN_VULNERABLE`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum CthunPhase {
    Dormant,
    Armored,
    Weakened,
}

/// upstream: `boss_cthunAI`. The body sits dormant until the Eye falls, then rises: armored (wholly
/// damage-immune behind its Carapace) it rains Eye / Giant Claw / Giant Eye Tentacles and swallows
/// raiders into its stomach, where two Flesh Tentacles wait. Kill both and it is Weakened for 45 s —
/// the only window it can be hurt — then it re-armors and the cycle repeats.
///
/// The swallow is the real chain: C'Thun's 10 s Mouth Tentacle aura (26236) casts a one-raider
/// scan (26237) whose struck raider rides the Mouth Tentacle (26332, [`SummonCThunTentacles`]),
/// whose end casts the stomach teleport (26220, [`CThunMouthTentacle`]), which starts the
/// Digestive Acid (26479, [`DigestiveAcidEnter`]). The Eye Tentacle ring is his 30 s aura 26769
/// ([`PeriodicSummonEyeTrigger`]). Getting **out** is the real chain too, on the chamber's own area
/// triggers: see [`AtStomachPlatform`], [`AtStomachCeiling`] and [`AtStomachFoot`].
pub struct CthunBodyAi {
    phase: CthunPhase,
    emerge_ms: Option<u32>,
    weaken_ms: Option<u32>,
    flesh_killed: u32,
    /// The single first Giant Claw Tentacle, `None` once C'Thun wears 26213 and its ticks take
    /// over. upstream: the `CTHUN_CLAWTENTACLEDELAY` combat action.
    giant_claw_ms: Option<u32>,
    /// The single first Giant Eye Tentacle, `None` once 26766 has taken over. upstream:
    /// `CTHUN_EYETENTACLEDELAY`.
    giant_eye_ms: Option<u32>,
    /// The wipe probe, or `None` while it is off — upstream removes `SPELL_CHECK_RESET_AURA` for
    /// the whole Weakened window and re-applies it at the end. upstream: `HandleWeaken` /
    /// `HandleEndWeaken`.
    reset_check_ms: Option<u32>,
}

impl Default for CthunBodyAi {
    fn default() -> Self {
        CthunBodyAi {
            phase: CthunPhase::Dormant,
            emerge_ms: None,
            weaken_ms: None,
            flesh_killed: 0,
            giant_claw_ms: Some(10_000),
            giant_eye_ms: Some(40_000),
            reset_check_ms: None,
        }
    }
}

/// One player the chamber scan turned up, with the three facts C'Thun's phase-2 spells sort on.
/// `alive` is `Unit::IsAlive`; `gm_mode` is `Player::IsGameMaster` (the `.gm on` toggle, not a GM
/// account); `digesting` is "carries Digestive Acid", which is what marks a raider as being in the
/// stomach — cmangos reads that same aura at the stomach-foot area trigger, and vmangos keeps an
/// explicit `playersInStomach` roster it seeds by casting the very same aura.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ScannedRaider {
    guid: ObjectGuid,
    alive: bool,
    gm_mode: bool,
    digesting: bool,
}

/// The raiders C'Thun's phase-2 spells may act on, out of one chamber scan: alive, and in the
/// chamber rather than in his stomach.
///
/// That the scan is by **area** at all is the fix for the second half of in-game report 88
/// ("C'Thun … when I got teleported back nothing happened after that"). Every phase-2 arm used to
/// pick off C'Thun's threat list, but the stomach teleport is ~200 yd — past the 100 yd inside
/// which `Unit::NearTeleportTo` asks for `TELE_TO_NOT_LEAVE_COMBAT` — so `Player::TeleportTo` runs
/// `CombatStop()`, which drops the swallowed raider from every threat list in the room. With a
/// small group that empties C'Thun's list outright, and a threat-driven script then has nobody to
/// summon a tentacle on, nobody to swallow, and no way to get anyone back onto the list: the
/// encounter simply stops dead, which is precisely what was reported. Upstream never meets it
/// because it never consults the threat list here — 26237 / 26217 / 26767 (and the 26256 wipe
/// probe) all select `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
///
/// Digesting raiders are dropped because upstream's radius is measured in 3D from C'Thun and the
/// stomach sits ~200 yd below the chamber floor, whereas this scan is horizontal — without the
/// filter they would read as standing in the room. It is the same split upstream relies on when it
/// resets an encounter whose only survivors are in the stomach, and kills them for it.
///
/// A player in GM mode is skipped, which both oracles agree on: cmangos implicitly (a `.gm on`
/// player is not a hostile unit, so no enemy-area scan gathers them and no threat list holds them)
/// and vmangos explicitly, via the `!player->IsGameMaster()` clause of `SelectRandomAliveNotStomach`.
/// It is GM *mode*, not a GM account — an operator soloing the encounter has to be attackable
/// anyway, so `.gm off` leaves them a normal target.
///
/// upstream: `SummonCThunTentacles` (the 26237/26217/26767 target set) + `CheckReset`; vmangos
/// `boss_cthun.cpp` `SelectRandomAliveNotStomach` (:243-269), which walks the map's player list —
/// not a threat list — under exactly these filters.
fn selectable_chamber_targets(scanned: &[ScannedRaider]) -> Vec<ObjectGuid> {
    scanned
        .iter()
        .filter(|raider| raider.alive && !raider.gm_mode && !raider.digesting)
        .map(|raider| raider.guid)
        .collect()
}

/// The complement of [`selectable_chamber_targets`]: whoever is still alive inside the stomach, so
/// a reset can execute them. upstream: the `m_playersInStomachList` walk in `EnterEvadeMode`.
fn digesting_raiders(scanned: &[ScannedRaider]) -> Vec<ObjectGuid> {
    scanned
        .iter()
        .filter(|raider| raider.alive && raider.digesting)
        .map(|raider| raider.guid)
        .collect()
}

/// Advances the wipe probe by `diff`, reporting whether its scan is due this tick. `None` means the
/// probe is off — upstream removes `SPELL_CHECK_RESET_AURA` for the whole Weakened window, so an
/// exposed C'Thun can never reset out from under the raid, and re-applies it in `HandleEndWeaken`.
/// upstream: the 10 s periodic trigger of `SPELL_CHECK_RESET_AURA` (26255).
fn advance_reset_probe(probe: &mut Option<u32>, diff: u32) -> bool {
    let Some(remaining) = *probe else {
        return false;
    };
    if remaining > diff {
        *probe = Some(remaining - diff);
        return false;
    }
    *probe = Some(CTHUN_CHECK_RESET_MS);
    true
}

/// Whether this Flesh Tentacle death is the one that Weakens C'Thun, given the running count
/// *after* it. Exact equality, and no phase gate: upstream weakens on the second death whatever
/// else is going on, and only on that one — a stray third death (a tentacle left standing from the
/// previous armored cycle) must not re-trigger the window.
/// upstream: `SummonedCreatureJustDied`'s `m_fleshTentaclesKilled == MAX_FLESH_TENTACLES`.
const fn flesh_death_weakens(flesh_killed: u32) -> bool {
    flesh_killed == MAX_FLESH_TENTACLES
}

impl CthunBodyAi {
    /// One horizontal sweep of the chamber, resolved into [`ScannedRaider`]s.
    /// upstream: the `SpellRadius.dbc` index-12 area scan every phase-2 spell shares.
    fn scan_chamber(ctx: &ScriptCtx<'_>) -> Vec<ScannedRaider> {
        ctx.players_within_guids(CTHUN_RESET_RANGE)
            .into_iter()
            .map(|guid| ScannedRaider {
                guid,
                alive: ctx.unit_alive(guid),
                gm_mode: ctx.is_gamemaster(guid),
                digesting: ctx.unit_has_aura(guid, SPELL_DIGESTIVE_ACID),
            })
            .collect()
    }

    /// One raider off [`selectable_chamber_targets`], or `None` when the room is empty.
    fn random_chamber_target(ctx: &ScriptCtx<'_>) -> Option<ObjectGuid> {
        selectable_chamber_targets(&Self::scan_chamber(ctx))
            .choose(&mut rand::rng())
            .copied()
    }

    /// Spawns the two stomach Flesh Tentacles; killing both Weakens him. upstream: the
    /// `DoSpawnTentacles` flesh-tentacle loop.
    fn spawn_flesh_tentacles(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.flesh_killed = 0;
        for &(x, y, z, o) in &FLESH_TENTACLE_POS {
            ctx.summon_at(
                NPC_FLESH_TENTACLE,
                (x, y, z, o),
                TempSpawn::dead(),
                None,
                None,
            );
        }
    }

    /// Kills everyone still digesting — the reset path, because C'Thun cannot be soloed. The
    /// roster is the Digestive Acid aura itself, which is what marks a raider as being in the
    /// stomach (the exit chain strips it). upstream: `EnterEvadeMode`'s
    /// `SPELL_PORT_OUT_STOMACH_EFFECT` loop over `m_playersInStomachList`.
    ///
    /// Upstream never actually fires: nothing ever pushes onto that list, which is what its own
    /// "Spell to kill players in stomach on reset needs implementation" header note records. The
    /// intent is unambiguous, so it is implemented here rather than mirrored as a no-op.
    fn port_out_stomach(ctx: &mut ScriptCtx<'_>) {
        for player in digesting_raiders(&Self::scan_chamber(ctx)) {
            // The victim casts it on themselves, exactly as upstream does — 26648 is a
            // self-targeted `SPELL_EFFECT_INSTAKILL`, so there is no range or line-of-sight band
            // to fail against from 200 yd down a hole.
            ctx.creature_cast_triggered_untargeted(player, SPELL_PORT_OUT_STOMACH_EFFECT);
            // Clear the marker with them. The corpse would otherwise still read as digesting, so
            // the raider would come back from their run excluded from every target scan — and
            // wearing an infinite-duration DoT. upstream: vmangos `KillPlayersInStomach`
            // (:661-682), whose kill loop pairs the damage with `RemoveAurasDueToSpell`.
            ctx.remove_unit_aura(player, SPELL_DIGESTIVE_ACID);
        }
    }

    /// Re-armors and reseeds the field: the Eye Tentacle ring (26769) and the Mouth Tentacle
    /// swallow (26236) are periodic auras he takes on, the first Giant Tentacles are re-armed and
    /// the two Flesh Tentacles wait in the stomach. upstream: `HandleEmerge` + `HandleEndWeaken`
    /// (`SPELL_CARAPACE_CTHUN` + `SPELL_CHECK_RESET_AURA` + `DoSpawnTentacles`).
    fn arm_and_spawn(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_damage_immune(true);
        self.phase = CthunPhase::Armored;
        self.reset_check_ms = Some(CTHUN_CHECK_RESET_MS);
        cast_aura_if_absent(ctx, SPELL_SUMMON_EYE_TENTACLES_P2);
        cast_aura_if_absent(ctx, SPELL_SUMMON_MOUTH_TENTACLES_1);
        self.giant_claw_ms = Some(10_000);
        self.giant_eye_ms = Some(40_000);
        self.spawn_flesh_tentacles(ctx);
    }

    /// Drops the Carapace for the 45 s vulnerable window. upstream: `HandleWeaken` — which also
    /// takes `SPELL_CHECK_RESET_AURA` off, so the encounter cannot reset while he is exposed.
    fn weaken(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Nothing changes unless Vulnerable (untriggered, cutting any cast in flight) goes off.
        // upstream: `HandleWeaken` (`if (DoCastSpellIfCan(nullptr, SPELL_CTHUN_VULNERABLE,
        // CAST_INTERRUPT_PREVIOUS) == CAST_OK)`).
        if !ctx.cast_with_flags(None, SPELL_CTHUN_VULNERABLE, cast_flag::INTERRUPT_PREVIOUS) {
            return;
        }
        ctx.set_damage_immune(false);
        ctx.broadcast_text(EMOTE_WEAKENED, None);
        self.phase = CthunPhase::Weakened;
        self.weaken_ms = Some(CTHUN_WEAKENED_MS);
        self.reset_check_ms = None;
        self.stop_spawning_tentacles(ctx);
    }

    /// Ends the tentacle rain: all four periodic auras come off and neither first Giant Tentacle
    /// cast is left pending.
    /// upstream: `StopSpawningTentacles` (`RemoveAurasDueToSpell` of 26766, 26769, 26213, 26236).
    fn stop_spawning_tentacles(&mut self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        ctx.remove_unit_aura(me, SPELL_GIANT_EYE_TENTACLES_1);
        ctx.remove_unit_aura(me, SPELL_SUMMON_EYE_TENTACLES_P2);
        ctx.remove_unit_aura(me, SPELL_SUMMON_GIANT_HOOKS_1);
        ctx.remove_unit_aura(me, SPELL_SUMMON_MOUTH_TENTACLES_1);
        self.giant_claw_ms = None;
        self.giant_eye_ms = None;
    }

    /// The first Giant Tentacle of an Armored cycle: a raider in the chamber casts its summon on
    /// himself (`summon`), then C'Thun takes on the 60 s periodic aura (`periodic`) whose ticks
    /// summon every later one through [`SummonCThunTentacles`]. Returns the action's next state:
    /// `None` once the aura is on, a 30 s retry if C'Thun already wore it, and "now" again while
    /// the room is empty. upstream: `ExecuteAction`'s `CTHUN_CLAWTENTACLEDELAY` /
    /// `CTHUN_EYETENTACLEDELAY` arms (`player->CastSpell(nullptr, summon, TRIGGERED_OLD_TRIGGERED)`
    /// then `DoCastSpellIfCan(nullptr, periodic, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`).
    fn first_giant_tentacle(ctx: &mut ScriptCtx<'_>, summon: u32, periodic: u32) -> Option<u32> {
        let Some(player) = Self::random_chamber_target(ctx) else {
            return Some(0);
        };
        ctx.creature_cast_triggered_untargeted(player, summon);
        let me = ctx.me();
        if ctx.unit_has_aura(me, periodic) {
            return Some(GIANT_TENTACLE_RETRY_MS);
        }
        ctx.cast_triggered_untargeted(periodic);
        None
    }

    /// The wipe probe: while it is armed, a chamber with nobody left alive in it resets the
    /// encounter. Returns whether this tick tripped it. upstream: `SPELL_CHECK_RESET_AURA` (26255)
    /// → `Check Reset` (26256) → `CheckReset` → `SPELL_RESET_ENCOUNTER` (26257) → the
    /// `event_reset_cthun` `SEND_EVENT`.
    fn check_reset_due(&mut self, ctx: &ScriptCtx<'_>, diff: u32) -> bool {
        advance_reset_probe(&mut self.reset_check_ms, diff)
            && selectable_chamber_targets(&Self::scan_chamber(ctx)).is_empty()
    }

    /// The wipe: kill whoever is still digesting, fail the encounter, and go down for 60 s so the
    /// raid can re-pull — the same comeback clock the Eye uses.
    /// upstream: `boss_cthunAI::EnterEvadeMode`.
    fn wipe(&mut self, ctx: &mut ScriptCtx<'_>) {
        Self::port_out_stomach(ctx);
        self.reset_check_ms = None;
        self.stop_spawning_tentacles(ctx);
        let me = ctx.me();
        ctx.set_respawn_delay(EYE_WIPE_RESPAWN_SECS);
        ctx.map_set_data(TYPE_CTHUN, ENCOUNTER_FAIL);
        ctx.despawn_creature_after(me, 1);
    }
}

impl CreatureScript for CthunBodyAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = CthunBodyAi::default();
        // Dormant and untouchable until the Eye falls. upstream: passive + Carapace + uninteractible.
        ctx.set_react_state(0);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
        ctx.set_damage_immune(true);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The Eye has fallen — rise after a short beat. upstream: `AI_EVENT_CUSTOM_A` → 5 s emerge.
        if event == EVENT_EYE_DIED && self.phase == CthunPhase::Dormant && self.emerge_ms.is_none()
        {
            self.emerge_ms = Some(5_000);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Every tentacle and portal in the chamber goes with him — a raider summoned each Claw and
        // Giant Tentacle, so they are not his summons to sweep. upstream: `JustDied`
        // (`SetActiveObjectState(false)` + `DoCastSpellIfCan(nullptr, SPELL_DESPAWN_TENTACLES,
        // TRIGGERED_OLD_TRIGGERED)` + `SetData(TYPE_CTHUN, DONE)`).
        self.reset_check_ms = None;
        // Triggered, as upstream means it — see UPSTREAM_BUGS.md (Script casts hand a
        // `TriggerCastFlags` value to `DoCastSpellIfCan`'s `CastFlags`).
        ctx.cast_triggered_untargeted(SPELL_DESPAWN_TENTACLES);
        ctx.map_set_data(TYPE_CTHUN, ENCOUNTER_DONE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.wipe(ctx);
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        if entry == NPC_FLESH_TENTACLE {
            self.flesh_killed += 1;
            if flesh_death_weakens(self.flesh_killed) {
                self.weaken(ctx);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Dormant: just wait out the emerge beat, then rise.
        if self.phase == CthunPhase::Dormant {
            if let Some(remaining) = self.emerge_ms {
                if remaining <= diff {
                    self.emerge_ms = None;
                    // He rises only once his (untriggered) Transform goes off. upstream:
                    // `HandleEmerge` (`if (DoCastSpellIfCan(nullptr, SPELL_TRANSFORM) == CAST_OK)`).
                    if ctx.cast_with_flags(None, SPELL_CTHUN_TRANSFORM, 0) {
                        ctx.set_react_state(2);
                        ctx.set_in_combat_with_zone();
                        self.arm_and_spawn(ctx);
                    }
                } else {
                    self.emerge_ms = Some(remaining - diff);
                }
            }
            return;
        }

        // The wipe probe runs in both live phases except across the Weakened window, which
        // upstream deliberately shields by removing the aura. Tripping it evades: the encounter
        // fails, whoever is still digesting dies, and C'Thun goes down for 60 s.
        if self.check_reset_due(ctx, diff) {
            self.wipe(ctx);
            return;
        }

        if self.phase == CthunPhase::Weakened {
            if let Some(remaining) = self.weaken_ms {
                if remaining <= diff {
                    self.weaken_ms = None;
                    self.arm_and_spawn(ctx); // re-armor + reseed
                } else {
                    self.weaken_ms = Some(remaining - diff);
                }
            }
            return;
        }

        // Armored (he takes no damage until Weakened): the Eye Tentacle ring and the swallow are
        // his periodic auras' ticks. The first Giant Claw (10 s in) and Giant Eye (40 s in)
        // Tentacles are single casts; every later one comes from the periodic aura each leaves on
        // C'Thun, 30 s apart.
        if let Some(remaining) = self.giant_claw_ms {
            self.giant_claw_ms = if remaining <= diff {
                Self::first_giant_tentacle(
                    ctx,
                    SPELL_SUMMON_GIANT_HOOK_TENTACLE,
                    SPELL_SUMMON_GIANT_HOOKS_1,
                )
            } else {
                Some(remaining - diff)
            };
        }
        if let Some(remaining) = self.giant_eye_ms {
            self.giant_eye_ms = if remaining <= diff {
                Self::first_giant_tentacle(
                    ctx,
                    SPELL_SUMMON_GIANT_EYE_TENTACLE,
                    SPELL_GIANT_EYE_TENTACLES_1,
                )
            } else {
                Some(remaining - diff)
            };
        }
    }
}

// ── at_stomach_cthun: the three stomach area triggers ───────────────────────────────────────────
// upstream: boss_cthun.cpp `AreaTrigger_at_stomach_cthun` (one C++ handler switching on the trigger
// id; the registry here keys by id, so it is three types). Together they are the ONLY way out of
// C'Thun's stomach: walk to the platform, be flung up through the ceiling, land at his foot.
//
// Each handler below opens with upstream's `IsGameMaster() || !IsAlive()` gate.

/// Areatrigger 4033, the platform at the far end of the stomach: standing on it summons the Exit
/// Trigger, whose `EventAI` knocks the raider up and out. upstream: the `AREATRIGGER_STOMACH_1` arm.
pub struct AtStomachPlatform;

impl AreaTriggerScript for AtStomachPlatform {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if ctx.is_gamemaster(player) || !ctx.is_alive(player) {
            return false;
        }
        if let Some(trigger) = ctx.nearest_creature(NPC_WORLD_TRIGGER, STOMACH_TRIGGER_SEARCH_YD) {
            ctx.creature_cast_triggered(trigger, SPELL_EXIT_STOMACH);
        }
        true
    }
}

/// Areatrigger 4034, the stomach ceiling: whichever way the food is going, crossing it puts the
/// raider down beside C'Thun's foot. upstream: the `AREATRIGGER_STOMACH_2` arm's `NearTeleportTo`.
pub struct AtStomachCeiling;

impl AreaTriggerScript for AtStomachCeiling {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if ctx.is_gamemaster(player) || !ctx.is_alive(player) {
            return false;
        }
        ctx.teleport_player(
            player,
            STOMACH_OUT_POS.0,
            STOMACH_OUT_POS.1,
            STOMACH_OUT_POS.2,
            STOMACH_OUT_POS.3,
        );
        true
    }
}

/// Areatrigger 4036, at C'Thun's foot: the last step of the eject — a knockback into the room and
/// the end of the Digestive Acid. Gated on the acid so it only fires for someone coming *out* of
/// the stomach, never for the raid standing in front of him. upstream: the `AREATRIGGER_STOMACH_3`
/// arm + the `ExitStomach` spell script's effect-1 `RemoveAurasDueToSpell` arm.
pub struct AtStomachFoot;

impl AreaTriggerScript for AtStomachFoot {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if ctx.is_gamemaster(player)
            || !ctx.is_alive(player)
            || !ctx.unit_has_aura(player, SPELL_DIGESTIVE_ACID)
        {
            return false;
        }
        if let Some(trigger) = ctx.nearest_creature(NPC_WORLD_TRIGGER, STOMACH_TRIGGER_SEARCH_YD) {
            ctx.creature_cast_triggered_at(trigger, player, SPELL_EXIT_STOMACH_EFFECT);
        }
        // upstream: `ExitStomach::OnEffectExecute(EFFECT_INDEX_1)`. Done here rather than as a
        // spell script because it must happen whether or not the World Trigger was found — the
        // acid is the "still digesting" marker the reset port-out reads, and a raider standing in
        // the chamber wearing it would be executed by a later wipe.
        ctx.remove_unit_aura(player, SPELL_DIGESTIVE_ACID);
        true
    }
}

/// The Mouth Tentacle's ride ending ports its rider into the stomach: the effect-0 (`MOUNTED`)
/// aura of Summon Mouth Tentacle (26332) going away makes the rider cast Digestive Acid Teleport
/// (26220) on themselves. The stun (effect 1) ending does nothing.
/// upstream: `boss_cthun.cpp` `CThunMouthTentacle` (`RegisterSpellScript("spell_cthun_mouth_tentacle")`)
pub struct CThunMouthTentacle;

impl AuraScript for CThunMouthTentacle {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        eff_index: usize,
    ) {
        // upstream: `if (aura->GetEffIndex() == EFFECT_INDEX_0) … if (!apply)
        // target->CastSpell(nullptr, SPELL_DIGESTIVE_ACID_TELEPORT, TRIGGERED_OLD_TRIGGERED)`.
        if eff_index == 0 {
            let rider = ctx.me();
            ctx.creature_cast_triggered_untargeted(rider, SPELL_DIGESTIVE_ACID_TELEPORT);
        }
    }
}

/// The stomach teleport's triggered script effect (26479): its caster — the raider who just landed
/// in the stomach — takes the stacking Digestive Acid (26476). Upstream registers no handler for
/// 26479, so a swallowed raider never digests and the foot-of-C'Thun area trigger (which demands
/// the acid) never completes their eject; fixed here, see `UPSTREAM_BUGS.md` (A swallowed raider
/// never gets Digestive Acid).
/// upstream: `spell_template` row 26479 (`SPELL_EFFECT_SCRIPT_EFFECT`, triggered by 26220's effect 1)
pub struct DigestiveAcidEnter;

impl SpellScript for DigestiveAcidEnter {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.creature_cast_triggered_at_self(caster, SPELL_DIGESTIVE_ACID);
    }
}

/// The stomach damage-over-time: every tick lands another stack, so the stomach is a clock rather
/// than a place to camp. upstream: `DigestiveAcidPeriodic` (26476).
pub struct DigestiveAcidPeriodic;

impl AuraScript for DigestiveAcidPeriodic {
    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let holder = ctx.me();
        ctx.creature_cast_triggered(caster, holder, SPELL_DIGESTIVE_ACID);
    }
}

/// Clears the chamber of tentacles: two dummy effects over the creatures `spell_script_target`
/// lists within 100 yd — the Claw (15725), Eye (15726) and Giant Claw (15728) / Giant Eye (15334)
/// Tentacles and both portals (15904 / 15910). The Eye casts it as it evades and the body as it
/// dies. It has to be a spell, not a sweep of the caster's own summons: a raider, not the boss,
/// summons every Claw and Giant Tentacle (see [`SummonCThunTentacles`]).
/// upstream: `SPELL_DESPAWN_TENTACLES`.
const SPELL_DESPAWN_TENTACLES: u32 = 26_399;
/// A dying Giant Claw Tentacle closes its portal: the nearest Tentacle Portal (15904) or Giant
/// Tentacle Portal (15910) beside it. upstream: `SPELL_DESPAWN_TENT_PORT`.
const SPELL_DESPAWN_TENT_PORT: u32 = 26_404;

/// Despawn Tentacles (26399) — each tentacle or portal it reaches vanishes at once.
/// upstream: `boss_cthun.cpp` `DespawnTentacles::OnEffectExecute`
/// (`RegisterSpellScript("spell_despawn_tentacles")`) — `ForcedDespawn()` on a creature target.
pub struct DespawnTentacles;

impl SpellScript for DespawnTentacles {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        if target.is_creature() {
            ctx.despawn_creature_after(target, 0);
        }
    }
}

/// Despawn Tent Port (26404) — the portal a dead Giant Claw Tentacle leaves behind vanishes.
/// upstream: `boss_cthun.cpp` `DespawnTentPort::OnEffectExecute`
/// (`RegisterSpellScript("spell_despawn_tent_port")`) — `ForcedDespawn()` on a creature target.
pub struct DespawnTentPort;

impl SpellScript for DespawnTentPort {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let target = ctx.me();
        if target.is_creature() {
            ctx.despawn_creature_after(target, 0);
        }
    }
}

/// The Claw Tentacle phase 1's raiders call up. upstream: `temple_of_ahnqiraj.h` `NPC_CLAW_TENTACLE`.
const NPC_CLAW_TENTACLE: u32 = 15_725;
/// The Eye Tentacles ringing C'Thun. upstream: `temple_of_ahnqiraj.h` `NPC_EYE_TENTACLE`.
const NPC_EYE_TENTACLE: u32 = 15_726;
/// upstream: `temple_of_ahnqiraj.h` `NPC_GIANT_CLAW_TENTACLE`.
const NPC_GIANT_CLAW_TENTACLE: u32 = 15_728;
/// upstream: `temple_of_ahnqiraj.h` `NPC_GIANT_EYE_TENTACLE`.
const NPC_GIANT_EYE_TENTACLE: u32 = 15_334;
/// Birth (26586): a fresh tentacle's emergence, which opens its portal. upstream:
/// `temple_of_ahnqiraj.h` `SPELL_BIRTH_TENTACLE`.
const SPELL_BIRTH_TENTACLE: u32 = 26_586;
/// Summons the Tentacle Portal (15904) under a Claw or Eye Tentacle. upstream:
/// `temple_of_ahnqiraj.h` `SPELL_SUMMON_PORTAL`.
const SPELL_SUMMON_PORTAL: u32 = 26_396;
/// Summons the Giant Tentacle Portal (15910) under a Giant Claw or Giant Eye Tentacle. upstream:
/// `temple_of_ahnqiraj.h` `SPELL_SUMMON_GIANT_PORTAL`.
const SPELL_SUMMON_GIANT_PORTAL: u32 = 26_477;
/// The burst of earth a Claw or Eye Tentacle throws up as it breaks the floor: damage and a
/// knockback around it. Ouro's [`SPELL_GROUND_RUPTURE`] (26100) is a different spell.
/// upstream: `boss_cthun.cpp` `SPELL_GROUND_RUPTURE` (the giant claw tentacle's enum).
const SPELL_TENTACLE_GROUND_RUPTURE: u32 = 26_139;

/// Birth (26586) — a tentacle emerging opens its portal: a Claw or Eye Tentacle the Tentacle Portal
/// (15904) and a Ground Rupture around it, a Giant Claw or Giant Eye Tentacle the Giant Tentacle
/// Portal (15910). Any other caster does nothing.
///
/// Birth's one effect (`SPELL_EFFECT_SPAWN`) has no handler of its own for this spell, so the
/// script hooks the effect's execution. The follow-up casts are upstream's
/// `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL`: untriggered (checked and announced) casts that go off
/// beside Birth itself, which is still resolving.
///
/// upstream: `boss_cthun.cpp` `BirthTentacles::OnEffectExecute`
/// (`RegisterSpellScript("spell_birth_tentacles")`)
pub struct BirthTentacles;

impl SpellScript for BirthTentacles {
    fn on_effect_execute(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, _eff_index: usize) {
        // upstream: `if (!caster->IsCreature()) return;`.
        if !caster.is_creature() {
            return;
        }
        match caster.entry() {
            NPC_EYE_TENTACLE | NPC_CLAW_TENTACLE => {
                ctx.creature_cast_ignore_current_casted_spell_untargeted(
                    caster,
                    SPELL_SUMMON_PORTAL,
                );
                ctx.creature_cast_ignore_current_casted_spell_untargeted(
                    caster,
                    SPELL_TENTACLE_GROUND_RUPTURE,
                );
            }
            NPC_GIANT_CLAW_TENTACLE | NPC_GIANT_EYE_TENTACLE => {
                ctx.creature_cast_ignore_current_casted_spell_untargeted(
                    caster,
                    SPELL_SUMMON_GIANT_PORTAL,
                );
            }
            _ => {}
        }
    }
}

/// Summon Hook Tentacle (26140), Summon Giant Hook Tentacles (26216), the eight Summon Eye Tentacle
/// spells (26144-26151) and Summon Giant Eye Tentacles (26768): each tentacle they raise casts
/// Birth (26586, [`BirthTentacles`]) as it lands.
///
/// Upstream writes this hook four times (`SummonHookTentacle`, `SummonGiantHookTentacles`,
/// `SummonEyeTentacle`, `SummonGiantEyeTentacles`, identical bodies) and names only 26150 of the
/// eight Eye Tentacle spells, but none of it ever runs: `Spell::EffectSummonWild`, the effect of
/// every one of these spells, never calls `OnSummon`, and no `spell_scripts` row binds the names.
/// Fixed here, for all eleven spells (the Eye Tentacle ring is one tentacle per spell, and the seven
/// upstream leaves unnamed are the same tentacle) — see `UPSTREAM_BUGS.md` (A wild summon never
/// runs its spell's `OnSummon`).
///
/// upstream: `boss_cthun.cpp` `SummonHookTentacle::OnSummon` / `SummonGiantHookTentacles::OnSummon`
/// / `SummonEyeTentacle::OnSummon` / `SummonGiantEyeTentacles::OnSummon`
/// (`summon->CastSpell(nullptr, SPELL_BIRTH_TENTACLE, TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)`)
pub struct SummonTentacle;

impl SpellScript for SummonTentacle {
    fn on_summon(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, summon: ObjectGuid) {
        ctx.creature_cast_ignore_current_casted_spell_untargeted(summon, SPELL_BIRTH_TENTACLE);
    }
}

/// The four C'Thun tentacle scans — 26217 (Giant Claw), 26767 (Giant Eye), 26237 (Mouth) and 26398
/// (phase 1's Claw) — each make the raider they strike cast the matching summon on himself.
///
/// Each is capped at ONE raider. Upstream's DB caps only 26237 and 26398 (`cmangos_fixes/Spell.sql`
/// `MaxAffectedTargets = 1`), so its 26217 / 26767 — an uncapped enemy area scan of the chamber —
/// erupt a Giant Tentacle under every raider in the room each minute where the encounter has one of
/// each; fixed here, see `UPSTREAM_BUGS.md` (C'Thun's Giant Tentacle scans strike the whole raid).
///
/// upstream: `boss_cthun.cpp` `SummonCThunTentacles` (`RegisterSpellScript("spell_cthun_tentacles_summon")`)
pub struct SummonCThunTentacles;

impl SpellScript for SummonCThunTentacles {
    fn max_affected_targets(&self) -> Option<u32> {
        Some(1)
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let summon = match ctx.current_script_spell() {
            SPELL_SUMMON_MOUTH_TENTACLES_2 => SPELL_SUMMON_MOUTH_TENTACLE,
            SPELL_GIANT_EYE_TENTACLES_2 => SPELL_SUMMON_GIANT_EYE_TENTACLE,
            SPELL_SUMMON_HOOK_TENTACLES_2 => SPELL_SUMMON_HOOK_TENTACLE,
            SPELL_SUMMON_GIANT_HOOKS_2 => SPELL_SUMMON_GIANT_HOOK_TENTACLE,
            _ => return,
        };
        let target = ctx.me();
        ctx.creature_cast_triggered_untargeted(target, summon);
    }
}

/// A Giant Claw Tentacle: an immobile pillar that ruptures the ground and tremors, teleporting to a
/// fresh raider if left untanked. upstream: `npc_giant_claw_tentacleAI`.
#[expect(
    clippy::struct_field_names,
    reason = "every field is a timer; the `_ms` suffix is its unit"
)]
pub struct GiantClawTentacleAi {
    /// The one Giant Ground Rupture after it erupts; `None` once spent. upstream: the
    /// `GIANTCLAW_RUPTURE` custom action, which never re-arms.
    rupture_ms: Option<u32>,
    /// The one Ground Tremor; `None` once spent. upstream: `GIANTCLAW_GROUND_TREMOR`.
    tremor_ms: Option<u32>,
    untanked_ms: u32,
}

impl Default for GiantClawTentacleAi {
    fn default() -> Self {
        GiantClawTentacleAi {
            rupture_ms: Some(2_000),
            tremor_ms: Some(7_000),
            untanked_ms: 5_000,
        }
    }
}

/// Counts a one-shot custom action down; `true` (and spent) on the tick it fires.
fn fire_once(timer: &mut Option<u32>, diff: u32) -> bool {
    match timer {
        Some(remaining) if *remaining <= diff => {
            *timer = None;
            true
        }
        Some(remaining) => {
            *remaining -= diff;
            false
        }
        None => false,
    }
}

impl CreatureScript for GiantClawTentacleAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The one-shot rupture/tremor are armed once, at the summon, and a reset does not re-arm
        // them: its `Reset` never calls `CombatAI::Reset`. upstream: the constructor's
        // `AddCustomAction` pair.
        *self = GiantClawTentacleAi {
            rupture_ms: self.rupture_ms,
            tremor_ms: self.tremor_ms,
            ..GiantClawTentacleAi::default()
        };
        // Rooted in place. upstream: `SetImmobilizedState(true)`.
        ctx.set_combat_movement(false);
    }

    /// Its portal closes behind it. upstream: `npc_giant_claw_tentacleAI::JustDied`
    /// (`m_creature->CastSpell(nullptr, SPELL_DESPAWN_TENT_PORT, TRIGGERED_OLD_TRIGGERED)`).
    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.cast_triggered_untargeted(SPELL_DESPAWN_TENT_PORT);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let me = ctx.me();
        // Each fires once, from the summon, whatever the cast's outcome. upstream: `HandleRupture`
        // / `HandleGroundTremor` (a bare `DoCastSpellIfCan`, no re-arm).
        if fire_once(&mut self.rupture_ms, diff) {
            ctx.cast(me, SPELL_GIANT_GROUND_RUPTURE);
        }
        if fire_once(&mut self.tremor_ms, diff) {
            ctx.cast(me, SPELL_GROUND_TREMOR);
        }
        if ctx.victim().is_none() {
            return;
        }
        // If nobody is tanking it in melee, relocate onto a fresh raider. upstream: the
        // `GIANTCLAW_CHECKTARGET` teleport-to-target.
        let tanked = ctx.victim().is_some_and(|v| ctx.can_reach_melee(v));
        if tanked {
            self.untanked_ms = 5_000;
        } else if self.untanked_ms <= diff {
            self.untanked_ms = 5_000;
            if let Some(target) = ctx.random_player_attacker()
                && let Some((x, y, z, o)) = ctx.unit_position(target)
            {
                ctx.near_teleport(x, y, z, o);
            }
        } else {
            self.untanked_ms -= diff;
        }
    }
}

// ── instance_temple_of_ahnqiraj + the Bug Trio ──────────────────────────────────────────────────
// upstream: temple_of_ahnqiraj.cpp (`instance_temple_of_ahnqiraj`), boss_bug_trio.cpp.

/// The Bug Trio encounter slot. upstream: `temple_of_ahnqiraj.h` `TYPE_BUG_TRIO`.
const TYPE_BUG_TRIO: u32 = 1;
/// The number of AQ40 encounter slots. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 10;

/// The three bugs. upstream: `NPC_KRI`/`NPC_VEM`/`NPC_YAUJ`.
const NPC_KRI: u32 = 15_511;
const NPC_VEM: u32 = 15_544;
const NPC_YAUJ: u32 = 15_543;
/// Yauj's add summoned on her death. upstream: `NPC_YAUJ_BROOD`.
const NPC_YAUJ_BROOD: u32 = 15_621;
/// Kri's death-ability summon, tracked so a wipe can clean it up. upstream: `NPC_POISON_CLOUD`.
const NPC_POISON_CLOUD: u32 = 15_933;
/// Battleguard Sartura, stored for the areatrigger engage. upstream: `NPC_SARTURA`.
const NPC_SARTURA: u32 = 15_516;
/// The Masters Eye — the floating eye narrating the Twin Emperors intro. upstream:
/// `NPC_MASTERS_EYE`.
const NPC_MASTERS_EYE: u32 = 15_963;

/// The three AQ40 boss doors. upstream: `GO_SKERAM_GATE` / `GO_TWINS_ENTER_DOOR` /
/// `GO_TWINS_EXIT_DOOR`.
const GO_SKERAM_GATE: u32 = 180_636;
const GO_TWINS_ENTER_DOOR: u32 = 180_634;
const GO_TWINS_EXIT_DOOR: u32 = 180_635;

/// The Twin Emperors intro slot (saved so the cinematic plays once per instance). upstream:
/// `TYPE_TWINS_INTRO`.
const TYPE_TWINS_INTRO: u32 = 9;

/// The two scripted areatriggers (`at_temple_ahnqiraj`). upstream: `AREATRIGGER_TWIN_EMPERORS` /
/// `AREATRIGGER_SARTURA`.
const AREATRIGGER_TWIN_EMPERORS: u32 = 4_047;
const AREATRIGGER_SARTURA: u32 = 4_052;

/// The Twins-intro dialogue entries. upstream: `EMOTE_EYE_INTRO` (a positive `broadcast_text`),
/// `STAND_EMPERORS_INTRO` (a silent marker), `SAY_EMPERORS_INTRO_1..6` (`script_texts`).
const EMOTE_EYE_INTRO: i32 = 11_700;
const STAND_EMPERORS_INTRO: i32 = 1;
const SAY_EMPERORS_INTRO_1: i32 = -1_531_013;
const SAY_EMPERORS_INTRO_2: i32 = -1_531_014;
const SAY_EMPERORS_INTRO_3: i32 = -1_531_015;
const SAY_EMPERORS_INTRO_4: i32 = -1_531_016;
const SAY_EMPERORS_INTRO_5: i32 = -1_531_017;
const SAY_EMPERORS_INTRO_6: i32 = -1_531_018;

/// How long after its emote the Masters Eye lingers before dissolving. upstream:
/// `JustDidDialogueStep`'s `eye->ForcedDespawn(6000)`.
const EYE_INTRO_DESPAWN_MS: u32 = 6_000;

/// `UNIT_STAND_STATE_STAND` / `UNIT_STAND_STATE_KNEEL`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_KNEEL: u8 = 8;

/// The Twin Emperors intro cinematic: the Masters Eye announces the intruders and dissolves, the
/// kneeling Emperors rise, then trade threats. upstream: `aIntroDialogue`.
const TWINS_INTRO_DIALOGUE: [DialogueStep; 8] = [
    DialogueStep {
        text: EMOTE_EYE_INTRO,
        speaker: NPC_MASTERS_EYE,
        timer_ms: 2_000,
    },
    DialogueStep {
        text: STAND_EMPERORS_INTRO,
        speaker: 0,
        timer_ms: 6_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_1,
        speaker: NPC_VEKLOR,
        timer_ms: 6_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_2,
        speaker: NPC_VEKNILASH,
        timer_ms: 8_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_3,
        speaker: NPC_VEKLOR,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_4,
        speaker: NPC_VEKNILASH,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_5,
        speaker: NPC_VEKLOR,
        timer_ms: 1_000,
    },
    DialogueStep {
        text: SAY_EMPERORS_INTRO_6,
        speaker: NPC_VEKNILASH,
        timer_ms: 0,
    },
];

/// upstream: `instance_temple_of_ahnqiraj`. Tracks the encounter slots, drives the three boss
/// doors, remembers the key actors (the bugs, the Twins, Sartura, the Masters Eye, the C'Thun
/// pair), and plays the Twin Emperors intro cinematic.
pub struct InstanceTempleOfAhnqiraj {
    /// The ten encounter states. upstream: `m_encounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// The three bug guids. upstream: `m_npcEntryGuidStore`.
    kri: Option<ObjectGuid>,
    vem: Option<ObjectGuid>,
    yauj: Option<ObjectGuid>,
    /// The Bug Trio's death-ability spawns (Kri's Poison Clouds; also Yauj's Broods, which
    /// upstream sweeps with the returning bugs' `SPELL_DESPAWN_BROOD` self-cast instead),
    /// despawned on a wipe. upstream: `m_bugTrioSpawns`.
    bug_trio_spawns: Vec<ObjectGuid>,
    /// The Twin Emperors, so each finds the other for the shared health pool / position swap.
    /// upstream: `m_npcEntryGuidStore` (`NPC_VEKLOR` / `NPC_VEKNILASH`).
    veklor: Option<ObjectGuid>,
    veknilash: Option<ObjectGuid>,
    /// Battleguard Sartura, engaged by areatrigger 4052. upstream: `m_npcEntryGuidStore`.
    sartura: Option<ObjectGuid>,
    /// The Masters Eye, the Twins-intro narrator. upstream: `m_npcEntryGuidStore`.
    masters_eye: Option<ObjectGuid>,
    /// The Eye of C'Thun (phase 1) and the C'Thun body (phase 2), so the Eye's death wakes the body.
    /// upstream: `m_npcEntryGuidStore` (`NPC_EYE_OF_CTHUN` / `NPC_CTHUN`).
    eye_of_cthun: Option<ObjectGuid>,
    cthun: Option<ObjectGuid>,
    /// The Ouro Spawner, respawned when Ouro fails. upstream: `m_npcEntryGuidStore`
    /// (`NPC_OURO_SPAWNER`).
    ouro_spawner: Option<ObjectGuid>,
    /// Whether the Eye is currently alive, so a `TYPE_CTHUN` FAIL knows whether the Eye handles its
    /// own comeback (its evade despawns it onto a 60 s clock) or died at the phase transition and
    /// needs the instance to bring it back. upstream: the `TYPE_CTHUN` FAIL arm's live-Eye vs.
    /// spawn-manager split (`temple_of_ahnqiraj.cpp` `SetData`).
    eye_alive: bool,
    /// Countdown to the post-wipe Eye respawn, armed by a phase-2 FAIL. upstream:
    /// `instance->GetSpawnManager().RespawnCreature(dbGuid, 60)`.
    eye_respawn_ms: Option<u32>,
    /// How many of the trio have been consumed. upstream: `m_uiBugTrioDeathCount`.
    bug_deaths: u32,
    /// The Twin Emperors intro cinematic clock. upstream: `DialogueHelper(aIntroDialogue)`.
    intro: DialogueHelper,
    /// Effects queued for the map to drain after a hook.
    pending: Vec<MapEffect>,
}

impl Default for InstanceTempleOfAhnqiraj {
    fn default() -> Self {
        InstanceTempleOfAhnqiraj {
            encounter: [ENCOUNTER_NOT_STARTED; MAX_ENCOUNTER],
            kri: None,
            vem: None,
            yauj: None,
            bug_trio_spawns: Vec::new(),
            veklor: None,
            veknilash: None,
            sartura: None,
            masters_eye: None,
            eye_of_cthun: None,
            cthun: None,
            ouro_spawner: None,
            eye_alive: false,
            eye_respawn_ms: None,
            bug_deaths: 0,
            intro: DialogueHelper::new(&TWINS_INTRO_DIALOGUE),
            pending: Vec::new(),
        }
    }
}

impl InstanceTempleOfAhnqiraj {
    fn slot(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
    }

    /// Swings a boss door (open ↔ closed). upstream: `DoUseDoorOrButton`.
    fn door(&mut self, entry: u32) {
        self.pending.push(MapEffect::UseDoorOrButton(entry));
    }

    /// Plays one fired intro step: the say (a `broadcast_text` for a positive id, a `script_texts`
    /// line for a negative one) plus its per-step side-effect. upstream: `DoNextDialogueStep`'s
    /// say + `JustDidDialogueStep`.
    fn handle_dialogue_step(&mut self, step: DialogueStep) {
        if step.speaker != 0 {
            if step.text < 0 {
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: step.speaker,
                    text_id: step.text,
                });
            } else {
                #[expect(
                    clippy::cast_sign_loss,
                    reason = "positive dialogue ids are broadcast texts"
                )]
                self.pending.push(MapEffect::MonsterBroadcastText {
                    entry: step.speaker,
                    text_id: step.text as u32,
                });
            }
        }
        match step.text {
            EMOTE_EYE_INTRO => {
                // The Eye announces the intruders and dissolves. upstream: the `EMOTE_EYE_INTRO`
                // arm's `eye->ForcedDespawn(6000)`.
                if let Some(eye) = self.masters_eye {
                    self.pending.push(MapEffect::DespawnCreatureAfter {
                        guid: eye,
                        delay_ms: EYE_INTRO_DESPAWN_MS,
                    });
                }
            }
            STAND_EMPERORS_INTRO => {
                // The kneeling Emperors rise. upstream: the `STAND_EMPERORS_INTRO` arm's
                // `SetStandState(UNIT_STAND_STATE_STAND)` pair.
                let effects: Vec<MapEffect> = [self.veklor, self.veknilash]
                    .into_iter()
                    .flatten()
                    .map(|guid| MapEffect::SetCreatureStandState {
                        guid,
                        state: STAND_STATE_STAND,
                    })
                    .collect();
                self.pending.extend(effects);
            }
            SAY_EMPERORS_INTRO_6 => {
                // The intro is saved for the rest of the instance's life span. upstream: the
                // `SAY_EMPERORS_INTRO_6` arm's `SetData(TYPE_TWINS_INTRO, DONE)`.
                self.set_data(TYPE_TWINS_INTRO, ENCOUNTER_DONE);
            }
            _ => {}
        }
    }
}

impl MapScript for InstanceTempleOfAhnqiraj {
    /// upstream: `instance_temple_of_ahnqiraj::IsEncounterInProgress` — any slot `IN_PROGRESS`.
    fn is_encounter_in_progress(&self) -> bool {
        self.encounter.contains(&ENCOUNTER_IN_PROGRESS)
    }

    // A per-slot dispatcher mirroring upstream's `SetData` switch (doors + the trio/C'Thun dances).
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_SKERAM => {
                // Skeram's fall opens his gate into the lower temple. upstream: the `TYPE_SKERAM`
                // arm's `DoUseDoorOrButton(GO_SKERAM_GATE)` on DONE.
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_SKERAM_GATE);
                }
            }
            // A Bug Trio "death" report carries the dead bug's entry (> SPECIAL): count it and
            // rally the living bugs. upstream: `case TYPE_BUG_TRIO: if (data > SPECIAL) { ++count;
            // SendAIEvent... }` — the count is not stored in the slot.
            TYPE_BUG_TRIO if value > ENCOUNTER_SPECIAL => {
                self.bug_deaths += 1;
                let count = self.bug_deaths;
                // The consumed bug is the event's invoker: the survivors run to it. upstream:
                // `GetSingleCreatureFromStorage(data)` passed as `SendAIEvent`'s invoker.
                let consumed = match value {
                    NPC_KRI => self.kri,
                    NPC_VEM => self.vem,
                    NPC_YAUJ => self.yauj,
                    _ => None,
                }
                .unwrap_or(ObjectGuid::EMPTY);
                for bug in [self.kri, self.vem, self.yauj].into_iter().flatten() {
                    self.pending.push(MapEffect::NotifyCreature {
                        target: bug,
                        sender: consumed,
                        event: count,
                    });
                }
            }
            TYPE_BUG_TRIO => {
                if value == ENCOUNTER_FAIL {
                    // Run the wipe dance once — every surviving bug's evade reports FAIL.
                    // upstream: the `if (GetData(TYPE_BUG_TRIO) == FAIL) return;` guard.
                    if self.slot(kind) == ENCOUNTER_FAIL {
                        return;
                    }
                    // Sweep the death-ability spawns. upstream: the `m_bugTrioSpawns` despawn
                    // loop (+ the returning bugs' `SPELL_DESPAWN_BROOD` for Yauj's broods).
                    let spawns: Vec<MapEffect> = self
                        .bug_trio_spawns
                        .drain(..)
                        .map(MapEffect::ForcedDespawnCreature)
                        .collect();
                    self.pending.extend(spawns);
                    // Restore the trio for the next attempt. upstream despawns Vem/Yauj and
                    // evades a live Lord Kri (or respawns a dead one); the `creature_linking`
                    // rows (15543/15544 → 15511, flag 1167) then respawn the pair as Kri comes
                    // home — the net effect (all three fresh at their spawns) rides
                    // `RespawnCreature` here. A consumed (despawned) bug is parked off-map and
                    // the effect no-ops — the same engine seam as the C'Thun corpse-decay
                    // residual (respawn-by-guid does not service parked despawns).
                    for bug in [self.kri, self.vem, self.yauj].into_iter().flatten() {
                        self.pending.push(MapEffect::RespawnCreature(bug));
                    }
                }
                if value == ENCOUNTER_IN_PROGRESS {
                    // A fresh pull starts the consume count over. upstream: the
                    // `m_uiBugTrioDeathCount = 0` on IN_PROGRESS.
                    self.bug_deaths = 0;
                }
                self.store(kind, value);
            }
            TYPE_HUHURAN => {
                // Huhuran's fall opens the way to the Twin Emperors. upstream: the `TYPE_HUHURAN`
                // arm's `DoUseDoorOrButton(GO_TWINS_ENTER_DOOR)` on DONE.
                self.store(kind, value);
                if value == ENCOUNTER_DONE {
                    self.door(GO_TWINS_ENTER_DOOR);
                }
            }
            TYPE_TWINS => {
                // Either twin reports, so ignore a repeat of the same value (the door would
                // double-toggle). upstream: the `if (m_encounter[type] == data) return;` guard.
                if self.slot(kind) == value {
                    return;
                }
                self.store(kind, value);
                // Their entrance seals on the pull and reopens on a wipe or win; the exit toward
                // C'Thun opens on the win. upstream: the `TYPE_TWINS` arm's door pair.
                self.door(GO_TWINS_ENTER_DOOR);
                if value == ENCOUNTER_DONE {
                    self.door(GO_TWINS_EXIT_DOOR);
                }
            }
            TYPE_CTHUN => {
                // A C'Thun wipe: a live Eye evades itself back onto its own 60 s clock
                // (`EyeOfCthunAi::on_evade`), but a phase-2 wipe leaves the Eye dead on its 7-day
                // DB respawn — the instance brings it back after 60 s so the raid can retry.
                // upstream: `case TYPE_CTHUN: if (data == FAIL)` — evade a live in-combat Eye,
                // `GetSpawnManager().RespawnCreature(dbGuid, 60)` a missing one.
                if value == ENCOUNTER_FAIL && !self.eye_alive && self.eye_respawn_ms.is_none() {
                    self.eye_respawn_ms = Some(EYE_WIPE_RESPAWN_SECS * 1_000);
                }
                self.store(kind, value);
            }
            TYPE_OURO => {
                // A wipe brings the spawner back for the next pull (the wiped Ouro despawns
                // himself once home). upstream: the `TYPE_OURO` arm's `case FAIL:`
                // `GetSingleCreatureFromStorage(NPC_OURO_SPAWNER)->Respawn()`.
                if value == ENCOUNTER_FAIL
                    && let Some(spawner) = self.ouro_spawner
                {
                    self.pending.push(MapEffect::RespawnCreature(spawner));
                }
                // Done or failed, his Sandworm Base comes down. upstream: the `FAIL` arm falling
                // through into `case DONE:` →
                // `GetSingleGameObjectFromStorage(GO_SANDWORM_BASE)->SetLootState(GO_JUST_DEACTIVATED)`.
                if value == ENCOUNTER_FAIL || value == ENCOUNTER_DONE {
                    self.pending.push(MapEffect::DespawnGameObject {
                        entry: GO_SANDWORM_BASE,
                    });
                }
                self.store(kind, value);
            }
            _ => self.store(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        match entry {
            NPC_KRI => self.kri = Some(guid),
            NPC_VEM => self.vem = Some(guid),
            NPC_YAUJ => self.yauj = Some(guid),
            NPC_POISON_CLOUD | NPC_YAUJ_BROOD => self.bug_trio_spawns.push(guid),
            NPC_VEKLOR | NPC_VEKNILASH => {
                if entry == NPC_VEKLOR {
                    self.veklor = Some(guid);
                } else {
                    self.veknilash = Some(guid);
                }
                // The Emperors worship on their knees until the intro has played. upstream:
                // `OnCreatureCreate`'s `SetStandState(UNIT_STAND_STATE_KNEEL)` while
                // `TYPE_TWINS_INTRO != DONE`.
                if self.slot(TYPE_TWINS_INTRO) != ENCOUNTER_DONE {
                    self.pending.push(MapEffect::SetCreatureStandState {
                        guid,
                        state: STAND_STATE_KNEEL,
                    });
                }
            }
            NPC_SARTURA => self.sartura = Some(guid),
            NPC_MASTERS_EYE => self.masters_eye = Some(guid),
            NPC_EYE_OF_CTHUN => {
                self.eye_of_cthun = Some(guid);
                // The Eye standing up (initial load or the post-wipe respawn) is alive again; a
                // pending comeback clock is moot. upstream: `OnCreatureCreate`'s not-DONE revive
                // safeguard keeping a created Eye alive while the encounter is retryable.
                self.eye_alive = true;
                self.eye_respawn_ms = None;
            }
            NPC_CTHUN => self.cthun = Some(guid),
            NPC_OURO_SPAWNER => self.ouro_spawner = Some(guid),
            _ => {}
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        // The Eye's death is the phase-1 → phase-2 transition; remember it so a later FAIL knows
        // the Eye needs the instance to respawn it. upstream: the FAIL arm's
        // `GetSingleCreatureFromStorage(NPC_EYE_OF_CTHUN)` liveness split.
        if entry == NPC_EYE_OF_CTHUN {
            self.eye_alive = false;
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // Re-derive a door's state from the restored slots as its object (re)loads, so a saved
        // raid finds its cleared wings open after a restart. upstream: `OnObjectCreate`'s
        // `SetGoState(GO_STATE_ACTIVE)` per DONE slot.
        let open = match entry {
            GO_SKERAM_GATE => self.slot(TYPE_SKERAM) == ENCOUNTER_DONE,
            GO_TWINS_ENTER_DOOR => self.slot(TYPE_HUHURAN) == ENCOUNTER_DONE,
            GO_TWINS_EXIT_DOOR => self.slot(TYPE_TWINS) == ENCOUNTER_DONE,
            _ => return,
        };
        if open {
            self.pending
                .push(MapEffect::SetDoorOpen { entry, open: true });
        }
    }

    fn on_area_trigger(&mut self, trigger: u32, player: AreaTriggerPlayer) {
        // upstream: `AreaTrigger_at_temple_ahnqiraj` — `if (player->IsGameMaster() ||
        // !player->IsAlive()) return false;`.
        if !player.living_non_gm() {
            return;
        }
        // Crossing into the Twin Emperors' room starts the Masters Eye intro, once per instance
        // life span. upstream: `DoHandleTempleAreaTrigger`'s `AREATRIGGER_TWIN_EMPERORS` arm
        // (`StartNextDialogueText(EMOTE_EYE_INTRO)` + `SetData(TYPE_TWINS_INTRO, IN_PROGRESS)`).
        if trigger == AREATRIGGER_TWIN_EMPERORS
            && self.slot(TYPE_TWINS_INTRO) == ENCOUNTER_NOT_STARTED
        {
            self.set_data(TYPE_TWINS_INTRO, ENCOUNTER_IN_PROGRESS);
            if let Some(step) = self.intro.start(EMOTE_EYE_INTRO) {
                self.handle_dialogue_step(step);
            }
        }
        // Sartura charges the players entering her chamber, unless she is already fighting or
        // dead. upstream: the `AREATRIGGER_SARTURA` arm's NOT_STARTED/FAIL-gated
        // `SetInCombatWithZone`.
        if trigger == AREATRIGGER_SARTURA
            && matches!(
                self.slot(TYPE_SARTURA),
                ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL
            )
            && let Some(sartura) = self.sartura
        {
            self.pending.push(MapEffect::NotifyCreature {
                target: sartura,
                sender: ObjectGuid::EMPTY,
                event: EVENT_SARTURA_ENGAGE,
            });
        }
    }

    fn update(&mut self, diff: u32) {
        // Advance the running intro cinematic. upstream: `DialogueUpdate(diff)`.
        if let Some(step) = self.intro.update(diff) {
            self.handle_dialogue_step(step);
        }
        // The post-wipe Eye comeback clock. upstream: the spawn manager's delayed
        // `RespawnCreature(dbGuid, 60)`.
        if let Some(remaining) = self.eye_respawn_ms {
            if remaining <= diff {
                self.eye_respawn_ms = None;
                if let Some(eye) = self.eye_of_cthun {
                    self.pending.push(MapEffect::RespawnCreature(eye));
                    // The dead-corpse respawn path does not re-fire `on_creature_create`, so mark
                    // the Eye live here — a later phase-1 wipe must not re-arm this clock.
                    self.eye_alive = true;
                }
            } else {
                self.eye_respawn_ms = Some(remaining - diff);
            }
        }
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // A boss looks up a sibling by entry. upstream: `GetSingleCreatureFromStorage`.
        match kind {
            NPC_VEKLOR => self.veklor,
            NPC_VEKNILASH => self.veknilash,
            NPC_EYE_OF_CTHUN => self.eye_of_cthun,
            NPC_CTHUN => self.cthun,
            _ => None,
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

// upstream: the `bug_trio` `enum` (emote + shared spells).
const EMOTE_CONSUMED: i32 = -1_531_048;
/// The self-cast that finishes a consumed bug. upstream: `SPELL_BLOODY_DEATH`.
const SPELL_BLOODY_DEATH: u32 = 25_770;
/// The full heal a surviving bug gets when another is consumed. upstream: `SPELL_FULL_HEAL`.
const SPELL_BUG_FULL_HEAL: u32 = 17_683;
/// `UNIT_STAND_STATE_DEAD`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
/// How many of the trio must fall before the last becomes killable. upstream: the `miscValue == 2`.
const BUG_TRIO_KILLABLE_AT: u32 = 2;

/// The shared body of the three bugs (the `boss_silithidRoyaltyAI` consume mechanic). Each bug has
/// death prevention; when "killed" it casts its death ability + Bloody Death and is consumed (the
/// survivors heal, and on the second consume the last bug loses its death prevention).
struct BugCommon {
    /// The ability cast as this bug is consumed. upstream: `m_deathAbility`.
    death_ability: u32,
    /// Whether this bug has been consumed (so its eventual despawn-death is not the encounter's).
    /// upstream: the `if (killer == m_creature) return;` guard.
    consumed: bool,
    /// The pause between healing at a consumed sibling and rejoining the fight. upstream: the
    /// `ROYALTY_DEVOUR_DELAY` custom action.
    devour_delay_ms: Option<u32>,
}

/// The point id of the run to a consumed sibling. upstream: `POINT_CONSUME`.
const POINT_CONSUME: u32 = 0;
/// The sprint to the consumed sibling, then the normal pace again — `rate`× the 7 yd/s base.
/// upstream: the sniffed `SetBaseRunSpeed(45.f/7.f)` / `SetBaseRunSpeed(15.f/7.f)`.
const BUG_DEVOUR_RUN_RATE: f32 = 45.0 / 7.0;
const BUG_RUN_RATE: f32 = 15.0 / 7.0;
/// How long a royal pauses after healing before it fights again. upstream:
/// `ResetTimer(ROYALTY_DEVOUR_DELAY, 2000)`.
const BUG_DEVOUR_DELAY_MS: u32 = 2_000;

impl BugCommon {
    fn new(death_ability: u32) -> Self {
        BugCommon {
            death_ability,
            consumed: false,
            devour_delay_ms: None,
        }
    }

    /// A killing blow was prevented: report to the instance and be consumed. upstream:
    /// `JustPreventedDeath` + `DoDummyConsume`.
    fn consume(&mut self, ctx: &mut ScriptCtx<'_>, my_entry: u32) {
        self.consumed = true;
        ctx.map_set_data(TYPE_BUG_TRIO, my_entry);
        ctx.script_text(EMOTE_CONSUMED, None);
        ctx.set_stand_state(STAND_STATE_DEAD);
        let me = ctx.me();
        self.special_ability(ctx);
        ctx.cast_triggered_untargeted(SPELL_BLOODY_DEATH);
        ctx.despawn_creature_after(me, 3_000);
    }

    /// Casts this bug's death ability, untriggered and naming nothing. upstream:
    /// `DoSpecialAbility` → `DoCastSpellIfCan(nullptr, m_deathAbility)`.
    fn special_ability(&self, ctx: &mut ScriptCtx<'_>) {
        ctx.cast_with_flags(None, self.death_ability, 0);
    }

    /// The bug the raid actually kills (the last, its death prevention gone): the encounter is
    /// done and it casts its death ability as it falls. A consumed bug's own despawn-death is not
    /// the encounter's. upstream: `boss_silithidRoyaltyAI::JustDied` (`if (killer == m_creature)
    /// return;`, `SetData(TYPE_BUG_TRIO, DONE)`, `DoSpecialAbility()`).
    fn died(&self, ctx: &mut ScriptCtx<'_>) {
        if self.consumed {
            return;
        }
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_DONE);
        self.special_ability(ctx);
    }

    /// A sibling (`consumed`) was consumed: once two are down lose death prevention, then break
    /// off the fight and sprint to its body. upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A)`.
    ///
    /// The consumed bug hears the event too (it is still alive behind its death prevention).
    /// Upstream sends it running to its own close point and healing there seconds before it
    /// despawns; here it lies still where it was consumed.
    fn sibling_consumed(&self, ctx: &mut ScriptCtx<'_>, consumed: ObjectGuid, count: u32) {
        if count >= BUG_TRIO_KILLABLE_AT {
            ctx.set_death_prevention(false);
        }
        if self.consumed {
            return;
        }
        let Some((x, y, z)) = ctx.close_point(consumed) else {
            return;
        };
        ctx.set_combat_script(true);
        ctx.set_melee_enabled(false);
        ctx.set_combat_movement(false);
        ctx.set_creature_run_speed(BUG_DEVOUR_RUN_RATE);
        ctx.move_to_point(x, y, z, POINT_CONSUME);
    }

    /// Reached the consumed sibling: back to normal pace, heal to full, and rejoin the fight after
    /// a short pause. upstream: `MovementInform(POINT_MOTION_TYPE, POINT_CONSUME)`.
    fn reached_consumed(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type != POINT_MOTION_TYPE || point_id != POINT_CONSUME || self.consumed {
            return;
        }
        ctx.set_creature_run_speed(BUG_RUN_RATE);
        ctx.cast_triggered_untargeted(SPELL_BUG_FULL_HEAL);
        self.devour_delay_ms = Some(BUG_DEVOUR_DELAY_MS);
    }

    /// The post-heal pause running out: fight again. upstream: `HandleDevourDelay`.
    fn devour_delay_tick(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(remaining) = self.devour_delay_ms else {
            return;
        };
        if remaining > diff {
            self.devour_delay_ms = Some(remaining - diff);
            return;
        }
        self.devour_delay_ms = None;
        ctx.set_combat_script(false);
        ctx.set_melee_enabled(true);
        ctx.set_combat_movement(true);
    }
}

// ── Lord Kri ──
const SPELL_KRI_CLEAVE: u32 = 26_350;
const SPELL_TOXIC_VOLLEY: u32 = 25_812;
const SPELL_KRI_THRASH: u32 = 3_391;
const SPELL_SUMMON_POISON_CLOUD: u32 = 26_590;

/// upstream: `boss_kriAI`.
pub struct KriAi {
    common: BugCommon,
    cleave_ms: u32,
    toxic_volley_ms: u32,
    thrash_ms: u32,
}

impl Default for KriAi {
    fn default() -> Self {
        KriAi {
            common: BugCommon::new(SPELL_SUMMON_POISON_CLOUD),
            cleave_ms: 6_000,
            toxic_volley_ms: 10_000,
            thrash_ms: 6_000,
        }
    }
}

impl CreatureScript for KriAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = KriAi::default();
        ctx.set_death_prevention(true);
        // upstream: Reset — `SetStandState(UNIT_STAND_STATE_STAND)`.
        ctx.set_stand_state(STAND_STATE_STAND);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_IN_PROGRESS);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.common.consume(ctx, NPC_KRI);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        self.common.sibling_consumed(ctx, sender, event);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        self.common.reached_consumed(ctx, move_type, point_id);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        self.common.died(ctx);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The pause after healing at a consumed sibling runs whatever the fight state.
        self.common.devour_delay_tick(ctx, diff);
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_KRI_CLEAVE)
            {
                self.cleave_ms = urand(5_000, 12_000);
            }
        } else {
            self.cleave_ms -= diff;
        }
        if self.toxic_volley_ms <= diff {
            if ctx.cast(me, SPELL_TOXIC_VOLLEY) {
                self.toxic_volley_ms = urand(15_000, 25_000);
            }
        } else {
            self.toxic_volley_ms -= diff;
        }
        if self.thrash_ms <= diff {
            if ctx.cast(me, SPELL_KRI_THRASH) {
                self.thrash_ms = urand(2_000, 6_000);
            }
        } else {
            self.thrash_ms -= diff;
        }
    }
}

// ── Vem ──
const SPELL_VEM_CHARGE: u32 = 26_561;
const SPELL_VEM_KNOCK_AWAY: u32 = 18_670;
const SPELL_VEM_KNOCKDOWN: u32 = 19_128;
const SPELL_VENGEANCE: u32 = 25_790;

/// upstream: `boss_vemAI`.
pub struct VemAi {
    common: BugCommon,
    charge_ms: u32,
    knock_away_ms: u32,
    knockdown_ms: u32,
}

impl Default for VemAi {
    fn default() -> Self {
        VemAi {
            common: BugCommon::new(SPELL_VENGEANCE),
            charge_ms: urand(15_000, 27_000),
            knock_away_ms: urand(10_000, 20_000),
            knockdown_ms: urand(5_000, 8_000),
        }
    }
}

impl CreatureScript for VemAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = VemAi::default();
        ctx.set_death_prevention(true);
        // upstream: Reset — `SetStandState(UNIT_STAND_STATE_STAND)` + `SetWalk(false)`.
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_walk(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_IN_PROGRESS);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.common.consume(ctx, NPC_VEM);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        self.common.sibling_consumed(ctx, sender, event);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        self.common.reached_consumed(ctx, move_type, point_id);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        self.common.died(ctx);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The pause after healing at a consumed sibling runs whatever the fight state.
        self.common.devour_delay_tick(ctx, diff);
        if ctx.victim().is_none() {
            return;
        }
        // Charge a random out-of-melee player.
        if self.charge_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_VEM_CHARGE)
            {
                self.charge_ms = urand(8_000, 16_000);
            }
        } else {
            self.charge_ms -= diff;
        }
        if self.knock_away_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VEM_KNOCK_AWAY)
            {
                self.knock_away_ms = urand(10_000, 20_000);
            }
        } else {
            self.knock_away_ms -= diff;
        }
        if self.knockdown_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VEM_KNOCKDOWN)
            {
                self.knockdown_ms = urand(15_000, 20_000);
            }
        } else {
            self.knockdown_ms -= diff;
        }
    }
}

// ── Princess Yauj ──
const SPELL_YAUJ_HEAL: u32 = 25_807;
const SPELL_YAUJ_FEAR: u32 = 26_580;
const SPELL_YAUJ_RAVAGE: u32 = 3_242;
const SPELL_SUMMON_YAUJ_BROOD: u32 = 25_789;
const SPELL_YAUJ_DISPEL: u32 = 25_808;
/// The radius Yauj heals/dispels her siblings within. upstream: the `DoFindFriendlyEligibleDispel(50)`.
const YAUJ_FRIENDLY_RANGE: f32 = 50.0;

/// upstream: `boss_yaujAI`.
pub struct YaujAi {
    common: BugCommon,
    heal_ms: u32,
    dispel_ms: u32,
    fear_ms: u32,
    ravage_ms: u32,
}

impl Default for YaujAi {
    fn default() -> Self {
        YaujAi {
            common: BugCommon::new(SPELL_SUMMON_YAUJ_BROOD),
            heal_ms: urand(20_000, 30_000),
            dispel_ms: urand(10_000, 30_000),
            fear_ms: urand(12_000, 24_000),
            ravage_ms: 12_000,
        }
    }
}

impl CreatureScript for YaujAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = YaujAi::default();
        ctx.set_death_prevention(true);
        // upstream: Reset — `SetStandState(UNIT_STAND_STATE_STAND)`.
        ctx.set_stand_state(STAND_STATE_STAND);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_IN_PROGRESS);
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.common.consume(ctx, NPC_YAUJ);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        self.common.sibling_consumed(ctx, sender, event);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        self.common.reached_consumed(ctx, move_type, point_id);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        self.common.died(ctx);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.map_set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Her brood (summoned on her consume) charges the raid. upstream: JustSummoned(NPC_YAUJ_BROOD).
        if entry == NPC_YAUJ_BROOD
            && let Some(victim) = ctx.victim()
        {
            ctx.start_attack(summon, victim);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The pause after healing at a consumed sibling runs whatever the fight state.
        self.common.devour_delay_tick(ctx, diff);
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Self-heal when wounded.
        if self.heal_ms <= diff {
            if ctx.health_pct() < 1.0 && ctx.cast(me, SPELL_YAUJ_HEAL) {
                self.heal_ms = urand(10_000, 30_000);
            }
        } else {
            self.heal_ms -= diff;
        }
        // Fear, wiping threat.
        if self.fear_ms <= diff {
            if ctx.cast(me, SPELL_YAUJ_FEAR) {
                ctx.reset_threat();
                self.fear_ms = 20_000;
            }
        } else {
            self.fear_ms -= diff;
        }
        // Ravage on the tank.
        if self.ravage_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_YAUJ_RAVAGE)
            {
                self.ravage_ms = urand(10_000, 15_000);
            }
        } else {
            self.ravage_ms -= diff;
        }
        // Dispel a wounded sibling (a proxy for the eligible-friendly-dispel target).
        if self.dispel_ms <= diff {
            if let Some(friend) = ctx.lowest_hp_friendly(YAUJ_FRIENDLY_RANGE)
                && ctx.cast(friend, SPELL_YAUJ_DISPEL)
            {
                self.dispel_ms = urand(10_000, 15_000);
            }
        } else {
            self.dispel_ms -= diff;
        }
    }
}

// ── Anubisath Defender (mob_anubisath_defender) ──────────────────────────────────────────────────
// upstream: temple_of_ahnqiraj/mob_anubisath_sentinel.cpp npc_anubisath_defender. AQ40 trash that
// randomises a loadout on each aggro — one of the two damage reflects (cast on itself), Meteor xor
// Plague, and Shadow Storm xor Thunderclap — summons an Anubisath Warrior or Swarmguard on a timer,
// and at 10% health either enrages or explodes (a coin flip). Standalone (no instance coupling).

const SPELL_ANUB_FIRE_ARCANE_REFLECT: u32 = 13_022;
const SPELL_ANUB_SHADOW_FROST_REFLECT: u32 = 19_595;
const SPELL_ANUB_SHADOW_STORM: u32 = 26_555;
const SPELL_ANUB_METEOR: u32 = 26_558;
const SPELL_ANUB_ENRAGE: u32 = 8_269;
const SPELL_ANUB_EXPLODE: u32 = 25_698;
const SPELL_ANUB_THUNDERCLAP: u32 = 26_554;
const SPELL_ANUB_PLAGUE: u32 = 26_556;
const SPELL_ANUB_SUMMON_WARRIOR: u32 = 17_431;
const SPELL_ANUB_SUMMON_SWARMGUARD: u32 = 17_430;
/// The generic frenzy emote on the 10% enrage. upstream: `EMOTE_GENERIC_FRENZY`.
const EMOTE_ANUB_FRENZY: i32 = -1_000_002;
/// The health fraction below which the defender enrages or explodes (`health_pct` is 0.0–1.0).
/// upstream: `ANUBDEFENDER_HP_CHECK`'s `GetHealthPercent() < 10.0f`.
const ANUB_DEFENDER_HP_CHECK_PCT: f32 = 0.10;

/// Whether the defender's one-shot 10%-health action (enrage xor explode) is due. Strictly below the
/// threshold: a defender sitting on exactly a tenth of its pool still fights normally.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/mob_anubisath_sentinel.cpp`
/// `npc_anubisath_defenderAI::ExecuteAction`'s `m_creature->GetHealthPercent() < 10.0f`.
fn anub_defender_hp_check_due(health_pct: f32) -> bool {
    health_pct < ANUB_DEFENDER_HP_CHECK_PCT
}

/// upstream: `npc_anubisath_defenderAI`.
#[derive(Default)]
pub struct AnubisathDefenderAi {
    /// Whether the 10%-health enrage/explode has fired. upstream: the disabled `ANUBDEFENDER_HP_CHECK`.
    hp_checked: bool,
    /// Meteor / Plague timers — exactly one is chosen per aggro. upstream: the randomised
    /// `ResetCombatAction`s.
    meteor_ms: Option<u32>,
    plague_ms: Option<u32>,
    /// Shadow Storm / Thunderclap timers — exactly one is chosen per aggro.
    shadow_storm_ms: Option<u32>,
    thunderclap_ms: Option<u32>,
    /// The always-active Warrior/Swarmguard summon timer. upstream: `ANUBDEFENDER_SUMMON`.
    summon_ms: u32,
}

impl CreatureScript for AnubisathDefenderAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = AnubisathDefenderAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // Clear the previous fight's reflect, then pick a fresh reflect/damage/aoe loadout.
        // upstream: RemoveAllAuras + the randomised ResetCombatAction calls.
        ctx.remove_aura(SPELL_ANUB_FIRE_ARCANE_REFLECT);
        ctx.remove_aura(SPELL_ANUB_SHADOW_FROST_REFLECT);
        let reflect = if urand(0, 1) == 0 {
            SPELL_ANUB_FIRE_ARCANE_REFLECT
        } else {
            SPELL_ANUB_SHADOW_FROST_REFLECT
        };
        ctx.cast_triggered_at_self(reflect);
        if urand(0, 1) == 0 {
            self.meteor_ms = Some(urand(6_000, 10_000));
        } else {
            self.plague_ms = Some(urand(6_000, 10_000));
        }
        if urand(0, 1) == 0 {
            self.thunderclap_ms = Some(urand(5_000, 8_000));
        } else {
            self.shadow_storm_ms = Some(urand(5_000, 8_000));
        }
        self.summon_ms = urand(3_000, 5_000);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // At 10% health: enrage or explode (a coin flip), once.
        if !self.hp_checked && anub_defender_hp_check_due(ctx.health_pct()) {
            if urand(0, 1) == 0 {
                if ctx.cast(me, SPELL_ANUB_ENRAGE) {
                    ctx.script_text(EMOTE_ANUB_FRENZY, None);
                    self.hp_checked = true;
                }
            } else if ctx.cast(me, SPELL_ANUB_EXPLODE) {
                self.hp_checked = true;
            }
        }
        // Every ability below is the triggered cast upstream means: its `TRIGGERED_OLD_TRIGGERED`
        // reaches `DoCastSpellIfCan` as `CAST_INTERRUPT_PREVIOUS`, an untriggered cast — fixed
        // here, see UPSTREAM_BUGS.md (Script casts hand a `TriggerCastFlags` value to
        // `DoCastSpellIfCan`'s `CastFlags`).
        // Meteor on a random player.
        if let Some(t) = self.meteor_ms {
            if t > diff {
                self.meteor_ms = Some(t - diff);
            } else if let Some(target) = ctx.random_player_attacker() {
                ctx.cast_triggered(target, SPELL_ANUB_METEOR);
                self.meteor_ms = Some(urand(8_000, 12_000));
            }
        }
        // Plague on a random non-tank. upstream: SELECT_FLAG_SKIP_TANK.
        if let Some(t) = self.plague_ms {
            if t > diff {
                self.plague_ms = Some(t - diff);
            } else if let Some(target) = ctx.random_attacker_skip_top() {
                ctx.cast_triggered(target, SPELL_ANUB_PLAGUE);
                self.plague_ms = Some(urand(8_000, 12_000));
            }
        }
        // Shadow Storm (room-wide).
        if let Some(t) = self.shadow_storm_ms {
            if t > diff {
                self.shadow_storm_ms = Some(t - diff);
            } else {
                ctx.cast_triggered_untargeted(SPELL_ANUB_SHADOW_STORM);
                self.shadow_storm_ms = Some(urand(6_000, 10_000));
            }
        }
        // Thunderclap (room-wide).
        if let Some(t) = self.thunderclap_ms {
            if t > diff {
                self.thunderclap_ms = Some(t - diff);
            } else {
                ctx.cast_triggered_untargeted(SPELL_ANUB_THUNDERCLAP);
                self.thunderclap_ms = Some(urand(6_000, 10_000));
            }
        }
        // Summon an Anubisath Warrior or Swarmguard.
        if self.summon_ms <= diff {
            let summon = if urand(0, 1) == 0 {
                SPELL_ANUB_SUMMON_SWARMGUARD
            } else {
                SPELL_ANUB_SUMMON_WARRIOR
            };
            ctx.cast_triggered_untargeted(summon);
            self.summon_ms = urand(12_000, 16_000);
        } else {
            self.summon_ms -= diff;
        }
    }
}

// ── Anubisath Sentinel (mob_anubisath_sentinel) ──────────────────────────────────────────────────
// upstream: temple_of_ahnqiraj/mob_anubisath_sentinel.cpp npc_anubisath_sentinel + the SharePowers
// spell script. A pack of five: on the first pull the sentinel that gets aggro becomes the leader —
// it finds its four packmates (same entry within 80 yd), shuffles nine abilities, takes the first
// for itself (cast on itself), and hands one each to the four buddies (who cast it on themselves and
// join the fight). When a sentinel dies it shares its ability with every living packmate (they gain
// that ability + a Heal Brethren). Below 30% health it enrages, and a wipe (evade) respawns any
// fallen packmates so the pack always re-forms at full strength.
//
// The leader's initial assignment rides `notify` (synchronous): the assigned ability id travels as
// the notify event, standing in for upstream's direct `SetAbility(true, ability)` call on the
// buddy's AI. A dying sentinel's transfer is upstream's own relay: it casts Transfer Power (2400)
// at each living packmate with its ability as the base points, and [`SharePowers`] — the spell's
// dummy — has the dying sentinel cast that ability and Heal Brethren at the packmate.

/// The nine abilities a sentinel pack draws from (one per member; cast on oneself). upstream:
/// `m_abilities` (Periodic Mana Burn, Mending, Periodic Shadow Storm, Periodic Thunderclap, Mortal
/// Strike, the two reflects, Periodic Knock Away, Thorns).
const ANUB_SENTINEL_ABILITIES: [u32; 9] = [
    812, 2_147, 2_148, 2_834, 9_347, 13_022, 19_595, 21_737, 25_777,
];
/// The Heal Brethren (spell 26565) a transferred ability carries to the surviving packmate.
/// upstream: the heal cast in `SharePowers` (its `SPELL_HEAL_BRETH…` constant, spelt correctly here).
const SPELL_HEAL_BRETHREN: u32 = 26_565;
/// The relay a dying sentinel casts at each living packmate, carrying its ability as base points.
/// upstream: `SPELL_TRANSFER_POWER`.
const SPELL_TRANSFER_POWER: u32 = 2_400;
/// The sentinel's sub-30% enrage and its share-powers emote. upstream: `SPELL_ENRAGE` /
/// `EMOTE_SHARE_POWERS`.
const SPELL_SENTINEL_ENRAGE: u32 = 8_599;
const EMOTE_SHARE_POWERS: i32 = -1_531_047;
/// Packmates are found within this range; the pack enrages below this health fraction. upstream: the
/// 80 yd `GetCreatureListWithEntryInGrid` + the `30.0` health-percent check.
const ANUB_SENTINEL_RANGE: f32 = 80.0;
const ANUB_SENTINEL_ENRAGE_PCT: f32 = 0.30;

/// Whether the sentinel's one-shot soft enrage is due. Strictly below the threshold: a sentinel
/// sitting on exactly 30% of its pool has not enraged yet.
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/mob_anubisath_sentinel.cpp`
/// `npc_anubisath_sentinelAI::ExecuteAction`'s `m_creature->GetHealthPercent() < 30.0f`.
fn anub_sentinel_enrages(health_pct: f32) -> bool {
    health_pct < ANUB_SENTINEL_ENRAGE_PCT
}

/// upstream: `npc_anubisath_sentinelAI`.
#[derive(Default)]
pub struct AnubisathSentinelAi {
    /// This sentinel's own ability (`None` until the leader assigns it). upstream: `m_myAbility`.
    ability: Option<u32>,
    /// The pack (the four packmates), captured on first aggro and kept so a wipe can respawn the
    /// fallen. upstream: `m_assistList`.
    buddies: Vec<ObjectGuid>,
    /// Whether the sub-30% enrage has fired. upstream: the disabled berserk action.
    enraged: bool,
}

impl CreatureScript for AnubisathSentinelAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // The pack identity persists across resets so an evade can respawn it. upstream: Reset only
        // clears `m_myAbility`.
        self.ability = None;
        self.enraged = false;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if self.buddies.is_empty() {
            let entry = ctx.entry();
            self.buddies = ctx.creatures_near(entry, ANUB_SENTINEL_RANGE);
        }
        // Only the first sentinel to aggro (no ability yet) is the leader that assigns the pack.
        // upstream: the `if (!m_myAbility)` guard in Aggro.
        if self.ability.is_some() {
            return;
        }
        let mut abilities = ANUB_SENTINEL_ABILITIES;
        abilities.shuffle(&mut rand::rng());
        let Some(&mine) = abilities.first() else {
            return;
        };
        self.ability = Some(mine);
        ctx.cast_triggered_at_self(mine);
        // Hand the next abilities to the packmates and send them at my target. upstream:
        // InitSentinelsNear (SetAbility(forced) + AttackStart).
        let victim = ctx.victim();
        for (index, &buddy) in self.buddies.iter().enumerate() {
            if let Some(&spell) = abilities.get(index + 1) {
                ctx.notify(buddy, spell);
                if let Some(target) = victim {
                    ctx.start_attack(buddy, target);
                }
            }
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The leader's initial assignment: adopt the ability and cast it on myself — unless I
        // already hold one. upstream: `SetAbility(true, abilityId)` (the `if (m_myAbility) return;`
        // guard).
        if self.ability.is_none() {
            self.ability = Some(event);
            ctx.cast_triggered_at_self(event);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Share my ability with every living packmate. upstream: DoTransferAbility.
        let Some(mine) = self.ability else {
            return;
        };
        let living: Vec<ObjectGuid> = self
            .buddies
            .iter()
            .copied()
            .filter(|&buddy| ctx.unit_alive(buddy))
            .collect();
        if living.is_empty() {
            return;
        }
        ctx.script_text(EMOTE_SHARE_POWERS, None);
        // upstream: `m_creature->CastCustomSpell(buddy, SPELL_TRANSFER_POWER, &m_myAbility,
        // nullptr, nullptr, TRIGGERED_OLD_TRIGGERED, nullptr)`.
        let me = ctx.me();
        let ability = i32::try_from(mine).unwrap_or(0);
        for buddy in living {
            ctx.creature_cast_custom_spell(
                me,
                buddy,
                SPELL_TRANSFER_POWER,
                [Some(ability), None, None],
            );
        }
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // A wipe re-forms the pack: respawn any fallen packmate. upstream: EnterEvadeMode's respawn
        // loop.
        let fallen: Vec<ObjectGuid> = self
            .buddies
            .iter()
            .copied()
            .filter(|&buddy| !ctx.unit_alive(buddy))
            .collect();
        for buddy in fallen {
            ctx.respawn_creature(buddy);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        // Soft enrage below 30% health. upstream: ANUBSENTINEL_BERSERK_HP_CHECK.
        if !self.enraged && anub_sentinel_enrages(ctx.health_pct()) {
            let me = ctx.me();
            if ctx.cast(me, SPELL_SENTINEL_ENRAGE) {
                ctx.script_text(EMOTE_ANUB_FRENZY, None);
                self.enraged = true;
            }
        }
    }
}

/// Transfer Power (2400) — the dying sentinel's relay: its dummy has the caster (the dying
/// sentinel) cast the ability carried in the effect's base points, then Heal Brethren, at the
/// packmate it struck.
///
/// upstream: `mob_anubisath_sentinel.cpp` `SharePowers::OnEffectExecute` (`EFFECT_INDEX_0`:
/// `caster->CastSpell(unitTarget, spellId, TRIGGERED_OLD_TRIGGERED)` and
/// `caster->CastSpell(unitTarget, SPELL_HEAL_BRETH…, TRIGGERED_OLD_TRIGGERED)`, `spellId` being
/// `spell->m_currentBasePoints[EFFECT_INDEX_0]`)
pub struct SharePowers;

impl SpellScript for SharePowers {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let target = ctx.me();
        let ability = u32::try_from(ctx.current_base_points(0)).unwrap_or(0);
        ctx.creature_cast_triggered(caster, target, ability);
        ctx.creature_cast_triggered(caster, target, SPELL_HEAL_BRETHREN);
    }
}

// ── event_cthun_reset ────────────────────────────────────────────────────────────────────────────

/// C'Thun's reset probe (`SEND_EVENT` 9738, the sole effect of spell 26257 "Check Reset"): the
/// chamber's own trigger reports the raid gone, and the encounter fails — which resets the Eye, the
/// tentacles, and the stomach so the next pull starts clean.
///
/// Creature-sourced only: a player can never be the source (the event rides a creature self-cast),
/// and upstream's cast returns without touching the instance when it is.
/// upstream: `temple_of_ahnqiraj.cpp` `ProcessEventId_event_reset_cthun`.
pub struct EventCthunReset;

impl EventScript for EventCthunReset {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: the `source->IsCreature()` gate.
        if !ctx.source().is_any_creature() {
            return;
        }
        ctx.map_set_data(TYPE_CTHUN, ENCOUNTER_FAIL);
    }

    fn suppresses_default(&self) -> bool {
        // upstream returns `true` once the instance took the reset, so the DB event scripts (if any)
        // do not run a second reset behind it.
        true
    }
}

// ── npc_ouro_scarab ──────────────────────────────────────────────────────────────────────────────

/// How long a freshly spewed scarab mills about before it picks a victim. upstream:
/// `OURO_SCARAB_DELAYED_ATTACK`'s 4000 ms custom action.
const OURO_SCARAB_ATTACK_DELAY_MS: u32 = 4_000;
/// The threat a scarab dumps on its chosen victim so nothing pulls it off. upstream: the
/// `AddThreat(target, 1000000.f)`.
const OURO_SCARAB_LOCK_THREAT: f32 = 1_000_000.0;
/// `REACT_DEFENSIVE` / `REACT_AGGRESSIVE`. upstream: CreatureAI.h.
const REACT_DEFENSIVE: u8 = 1;
const REACT_AGGRESSIVE: u8 = 2;

/// A scarab spewed by a Dirt Mound while Ouro is burrowed: it sits defensive for four seconds, then
/// turns aggressive, joins the zone's combat, and glues itself to one random raider. A wipe despawns
/// it. upstream: `OuroScarab`.
///
/// Upstream's `JustRespawned` → `SetCorpseDelay(5)` has no counterpart here and needs none: the
/// mounds summon their scarabs with [`TempSpawn::dead`], so a killed scarab leaves with its corpse
/// rather than lingering — the same "do not carpet the room in bodies" outcome.
pub struct OuroScarabAi {
    /// Countdown to the delayed charge; `None` once it has fired. upstream: the custom action.
    attack_ms: Option<u32>,
}

impl Default for OuroScarabAi {
    fn default() -> Self {
        OuroScarabAi {
            attack_ms: Some(OURO_SCARAB_ATTACK_DELAY_MS),
        }
    }
}

impl CreatureScript for OuroScarabAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = OuroScarabAi::default();
        // Passive until the delay elapses. upstream: the ctor's `SetReactState(REACT_DEFENSIVE)`.
        ctx.set_react_state(REACT_DEFENSIVE);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Despawn on a wipe. upstream: `EnterEvadeMode` → `ForcedDespawn(1000)`.
        let me = ctx.me();
        ctx.despawn_creature_after(me, 1_000);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(remaining) = self.attack_ms else {
            return;
        };
        if remaining > diff {
            self.attack_ms = Some(remaining - diff);
            return;
        }
        self.attack_ms = None;
        // upstream: `HandleDelayedAttack`.
        ctx.set_react_state(REACT_AGGRESSIVE);
        ctx.set_in_combat_with_zone();
        if let Some(target) = ctx.random_attacker() {
            let me = ctx.me();
            ctx.add_threat(target, OURO_SCARAB_LOCK_THREAT);
            ctx.start_attack(me, target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AREATRIGGER_SARTURA, AREATRIGGER_TWIN_EMPERORS, AqWhirlwindThreatAction,
        CTHUN_CHECK_RESET_MS, EMOTE_EYE_INTRO, ENCOUNTER_DONE, ENCOUNTER_FAIL,
        ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, EVENT_SARTURA_ENGAGE, EYE_INTRO_DESPAWN_MS,
        FankrissAi, GO_SKERAM_GATE, GO_TWINS_ENTER_DOOR, GO_TWINS_EXIT_DOOR, HuhuranAi,
        InstanceTempleOfAhnqiraj, MAX_FLESH_TENTACLES, MapEffect, MapScript, NPC_EYE_OF_CTHUN,
        NPC_KRI, NPC_MASTERS_EYE, NPC_POISON_CLOUD, NPC_SARTURA, NPC_SKERAM, NPC_VEKLOR,
        NPC_VEKNILASH, NPC_VEM, NPC_YAUJ, SAY_EMPERORS_INTRO_1, SPELL_OTHER_WHIRLWIND_TRIGGER,
        SPELL_WHIRLWIND_TRIGGER, STAND_STATE_KNEEL, STAND_STATE_STAND, SarturaAi, ScannedRaider,
        SkeramAi, TYPE_BUG_TRIO, TYPE_CTHUN, TYPE_FANKRISS, TYPE_HUHURAN, TYPE_SARTURA,
        TYPE_SKERAM, TYPE_TWINS, TYPE_TWINS_INTRO, advance_reset_probe, anub_defender_hp_check_due,
        anub_sentinel_enrages, aq_whirlwind_threat_action, digesting_raiders, flesh_death_weakens,
        selectable_chamber_targets,
    };
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::CreatureScript;

    /// A raider standing in the chamber: alive, not in GM mode, out of the stomach.
    fn raider(counter: u32) -> ScannedRaider {
        ScannedRaider {
            guid: ObjectGuid::from_high_counter(HighGuid::Player, counter),
            alive: true,
            gm_mode: false,
            digesting: false,
        }
    }

    fn eye_guid() -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_EYE_OF_CTHUN, 1)
    }

    /// A summoned Skeram is an image from its first `Reset`: engaging it neither yells nor starts the
    /// encounter, where the Prophet himself does. Deciding this from a summoner the engine had not
    /// recorded yet made every image a second Prophet — splitting again without bound and marking
    /// the encounter DONE on its own death.
    /// upstream: `boss_skeram.cpp` `m_isImage(!m_creature->GetSpawnerGuid().IsEmpty())` and `Aggro`'s
    /// `if (m_isImage) return;`.
    #[tokio::test]
    async fn a_summoned_skeram_is_an_image_from_its_first_reset() {
        // Arrange — the Prophet, and one image he summoned.
        let mut map = world_core::world::testkit::ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default());
        let player = map.spawn_player();
        let prophet = map.spawn_scripted(NPC_SKERAM, Box::<SkeramAi>::default(), |_| {});
        let image = map.spawn_summoned(NPC_SKERAM, prophet, Box::<SkeramAi>::default());

        // Act — the image is engaged first.
        map.engage(image, player);

        // Assert — an image never starts the encounter; the Prophet does.
        assert_eq!(
            map.map_data(TYPE_SKERAM),
            ENCOUNTER_NOT_STARTED,
            "image engaged"
        );
        map.engage(prophet, player);
        assert_eq!(
            map.map_data(TYPE_SKERAM),
            ENCOUNTER_IN_PROGRESS,
            "prophet engaged"
        );
    }

    /// A wipe on Huhuran, Sartura or Fankriss FAILs the slot once the boss is home. Left
    /// `IN_PROGRESS`, `is_encounter_in_progress` keeps the area lock answering `ZONE_IN_COMBAT` to the
    /// raid walking back from the Silithus graveyard.
    /// upstream: `boss_huhuran.cpp` / `boss_sartura.cpp` / `boss_fankriss.cpp` `JustReachedHome` →
    /// `SetData(TYPE_*, FAIL)`.
    #[tokio::test]
    async fn huhuran_sartura_and_fankriss_fail_their_slot_on_reaching_home() {
        let bosses: [(&str, u32, u32, Box<dyn CreatureScript>); 3] = [
            ("Huhuran", 15_509, TYPE_HUHURAN, Box::<HuhuranAi>::default()),
            (
                "Sartura",
                NPC_SARTURA,
                TYPE_SARTURA,
                Box::<SarturaAi>::default(),
            ),
            (
                "Fankriss",
                15_510,
                TYPE_FANKRISS,
                Box::<FankrissAi>::default(),
            ),
        ];
        for (name, entry, slot, script) in bosses {
            // Arrange — the boss is pulled.
            let mut map = world_core::world::testkit::ScriptHarness::new()
                .with_map_id(531, 1)
                .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default());
            let player = map.spawn_player();
            let boss = map.spawn_scripted(entry, script, |_| {});
            map.engage(boss, player);
            assert_eq!(map.map_data(slot), ENCOUNTER_IN_PROGRESS, "{name} pulled");

            // Act — the raid wipes and the boss walks home.
            map.evade(boss);
            map.reach_home(boss);

            // Assert
            assert_eq!(map.map_data(slot), ENCOUNTER_FAIL, "{name} reached home");
        }
    }

    fn guid_of(entry: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, entry)
    }

    fn chamber() -> Position {
        Position {
            map: 531,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// An instance with the three bugs registered (each test's common arrangement).
    fn with_bug_trio() -> InstanceTempleOfAhnqiraj {
        let mut aq = InstanceTempleOfAhnqiraj::default();
        for entry in [NPC_KRI, NPC_VEM, NPC_YAUJ] {
            aq.on_creature_create(entry, guid_of(entry), chamber());
        }
        aq
    }

    /// The Bug Trio death-count each queued notify carries (all three notifies share it).
    fn notified_counts(effects: &[MapEffect]) -> Vec<u32> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                MapEffect::NotifyCreature { event, .. } => Some(*event),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn phase_two_wipe_respawns_the_eye_after_sixty_seconds() {
        // Arrange — the Eye spawns, dies (the phase-1 → phase-2 transition), then the body wipes.
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.on_creature_create(NPC_EYE_OF_CTHUN, eye_guid(), chamber());
        aq.on_creature_death(NPC_EYE_OF_CTHUN, eye_guid());
        aq.set_data(TYPE_CTHUN, ENCOUNTER_FAIL);

        // Act — one tick short of the 60 s clock, then the tick that crosses it.
        aq.update(59_999);
        let early = aq.take_effects();
        aq.update(1);
        let due = aq.take_effects();

        // Assert
        assert_eq!(
            early,
            vec![],
            "the Eye should stay down until the 60 s clock"
        );
        assert_eq!(
            due,
            vec![MapEffect::RespawnCreature(eye_guid())],
            "a phase-2 wipe should bring the Eye back 60 s later (upstream \
             SpawnManager::RespawnCreature(dbGuid, 60)), not leave it on its 7-day DB clock"
        );
    }

    #[test]
    fn phase_one_wipe_leaves_the_eye_on_its_own_comeback_clock() {
        // Arrange — the Eye is alive; its own evade sets FAIL (and despawns itself onto a 60 s
        // respawn delay, which the map clock — not the instance — services).
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.on_creature_create(NPC_EYE_OF_CTHUN, eye_guid(), chamber());
        aq.set_data(TYPE_CTHUN, ENCOUNTER_FAIL);

        // Act
        aq.update(60_000);

        // Assert — no instance-side respawn: the Eye was alive when the FAIL landed.
        assert_eq!(
            aq.take_effects(),
            vec![],
            "a live Eye's wipe is serviced by its own respawn delay, not the instance"
        );
    }

    #[test]
    fn a_second_phase_two_wipe_rearms_the_eye_respawn() {
        // Arrange — wipe once, let the Eye come back, kill it, wipe again.
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.on_creature_create(NPC_EYE_OF_CTHUN, eye_guid(), chamber());
        aq.on_creature_death(NPC_EYE_OF_CTHUN, eye_guid());
        aq.set_data(TYPE_CTHUN, ENCOUNTER_FAIL);
        aq.update(60_000);
        let first = aq.take_effects();
        aq.on_creature_death(NPC_EYE_OF_CTHUN, eye_guid());
        aq.set_data(TYPE_CTHUN, ENCOUNTER_FAIL);

        // Act
        aq.update(60_000);

        // Assert
        assert_eq!(first, vec![MapEffect::RespawnCreature(eye_guid())]);
        assert_eq!(
            aq.take_effects(),
            vec![MapEffect::RespawnCreature(eye_guid())],
            "every phase-2 wipe should re-arm the 60 s Eye respawn"
        );
    }

    #[test]
    fn skerams_fall_swings_his_gate_open() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();

        // Act
        aq.set_data(TYPE_SKERAM, ENCOUNTER_IN_PROGRESS);
        let mid_fight = aq.take_effects();
        aq.set_data(TYPE_SKERAM, ENCOUNTER_DONE);
        let done = aq.take_effects();

        // Assert
        assert_eq!(mid_fight, vec![], "the gate only moves on DONE");
        assert_eq!(
            done,
            vec![MapEffect::UseDoorOrButton(GO_SKERAM_GATE)],
            "Skeram's death should open his gate (upstream DoUseDoorOrButton on DONE)"
        );
    }

    #[test]
    fn huhurans_fall_opens_the_twins_entrance() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();

        // Act
        aq.set_data(TYPE_HUHURAN, ENCOUNTER_DONE);

        // Assert
        assert_eq!(
            aq.take_effects(),
            vec![MapEffect::UseDoorOrButton(GO_TWINS_ENTER_DOOR)],
            "Huhuran's death should open the way to the Twin Emperors"
        );
    }

    #[test]
    fn the_twins_toggle_their_entrance_per_state_and_open_the_exit_on_done() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();

        // Act / Assert — the pull seals the entrance…
        aq.set_data(TYPE_TWINS, ENCOUNTER_IN_PROGRESS);
        assert_eq!(
            aq.take_effects(),
            vec![MapEffect::UseDoorOrButton(GO_TWINS_ENTER_DOOR)]
        );
        // …the second twin reporting the same value must not double-toggle it…
        aq.set_data(TYPE_TWINS, ENCOUNTER_IN_PROGRESS);
        assert_eq!(
            aq.take_effects(),
            vec![],
            "a repeated TYPE_TWINS value must not re-toggle the door (upstream's early return)"
        );
        // …and the win reopens the entrance and opens the exit toward C'Thun.
        aq.set_data(TYPE_TWINS, ENCOUNTER_DONE);
        assert_eq!(
            aq.take_effects(),
            vec![
                MapEffect::UseDoorOrButton(GO_TWINS_ENTER_DOOR),
                MapEffect::UseDoorOrButton(GO_TWINS_EXIT_DOOR),
            ]
        );
    }

    #[test]
    fn restored_slots_rederive_the_door_states_as_the_objects_reload() {
        // Arrange — a save with Skeram and Huhuran down, the Twins still up.
        let slots: Vec<u32> = (0u32..10)
            .map(|kind| {
                if kind == TYPE_SKERAM || kind == TYPE_HUHURAN {
                    ENCOUNTER_DONE
                } else {
                    ENCOUNTER_NOT_STARTED
                }
            })
            .collect();
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.restore_state(&slots);

        // Act — the three doors spawn back in.
        aq.on_object_create(GO_SKERAM_GATE, guid_of(GO_SKERAM_GATE));
        aq.on_object_create(GO_TWINS_ENTER_DOOR, guid_of(GO_TWINS_ENTER_DOOR));
        aq.on_object_create(GO_TWINS_EXIT_DOOR, guid_of(GO_TWINS_EXIT_DOOR));

        // Assert — the cleared wings' doors are held open, the unbeaten one stays shut.
        assert_eq!(
            aq.take_effects(),
            vec![
                MapEffect::SetDoorOpen {
                    entry: GO_SKERAM_GATE,
                    open: true
                },
                MapEffect::SetDoorOpen {
                    entry: GO_TWINS_ENTER_DOOR,
                    open: true
                },
            ],
            "a restored save should reopen exactly the DONE doors (upstream OnObjectCreate)"
        );
    }

    #[test]
    fn a_fresh_pull_resets_the_bug_death_count() {
        // Arrange — first attempt consumes Vem, then the raid wipes.
        let mut aq = with_bug_trio();
        aq.set_data(TYPE_BUG_TRIO, NPC_VEM);
        let first_attempt = notified_counts(&aq.take_effects());
        aq.set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
        aq.take_effects();

        // Act — the next pull consumes a bug again.
        aq.set_data(TYPE_BUG_TRIO, ENCOUNTER_IN_PROGRESS);
        aq.set_data(TYPE_BUG_TRIO, NPC_YAUJ);
        let second_attempt = notified_counts(&aq.take_effects());

        // Assert — the count restarted at 1; without the IN_PROGRESS reset it would report 2 and
        // drop the last bug's death prevention a kill early.
        assert_eq!(first_attempt, vec![1, 1, 1]);
        assert_eq!(
            second_attempt,
            vec![1, 1, 1],
            "the consume count must restart on IN_PROGRESS (upstream m_uiBugTrioDeathCount = 0)"
        );
    }

    #[test]
    fn a_bug_trio_wipe_sweeps_spawns_and_restores_the_trio_once() {
        // Arrange — a fight that consumed Vem (his Poison-Cloud-style spawn lingers).
        let mut aq = with_bug_trio();
        aq.on_creature_create(NPC_POISON_CLOUD, guid_of(NPC_POISON_CLOUD), chamber());
        aq.set_data(TYPE_BUG_TRIO, ENCOUNTER_IN_PROGRESS);
        aq.set_data(TYPE_BUG_TRIO, NPC_VEM);
        aq.take_effects();

        // Act — the first survivor's evade reports the wipe; the second reports it again.
        aq.set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
        let wipe = aq.take_effects();
        aq.set_data(TYPE_BUG_TRIO, ENCOUNTER_FAIL);
        let repeat = aq.take_effects();

        // Assert — one dance: the death-ability spawn despawns and all three bugs are restored.
        assert_eq!(
            wipe,
            vec![
                MapEffect::ForcedDespawnCreature(guid_of(NPC_POISON_CLOUD)),
                MapEffect::RespawnCreature(guid_of(NPC_KRI)),
                MapEffect::RespawnCreature(guid_of(NPC_VEM)),
                MapEffect::RespawnCreature(guid_of(NPC_YAUJ)),
            ],
            "a wipe should sweep the trio's spawns and reset the three bugs (upstream FAIL arm)"
        );
        assert_eq!(
            repeat,
            vec![],
            "a second FAIL report must not re-run the dance (upstream's already-FAIL guard)"
        );
    }

    #[test]
    fn crossing_sarturas_threshold_engages_her_until_she_is_beaten() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.on_creature_create(NPC_SARTURA, guid_of(NPC_SARTURA), chamber());
        let engage = MapEffect::NotifyCreature {
            target: guid_of(NPC_SARTURA),
            sender: ObjectGuid::EMPTY,
            event: EVENT_SARTURA_ENGAGE,
        };

        // Act / Assert — a fresh instance engages her…
        aq.on_area_trigger(
            AREATRIGGER_SARTURA,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(aq.take_effects(), vec![engage]);
        // …not while she is already fighting…
        aq.set_data(TYPE_SARTURA, ENCOUNTER_IN_PROGRESS);
        aq.on_area_trigger(
            AREATRIGGER_SARTURA,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(
            aq.take_effects(),
            vec![],
            "the trigger is inert mid-fight (upstream's NOT_STARTED/FAIL gate)"
        );
        // …but a wipe re-arms it.
        aq.set_data(TYPE_SARTURA, ENCOUNTER_FAIL);
        aq.on_area_trigger(
            AREATRIGGER_SARTURA,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(aq.take_effects(), vec![engage]);
    }

    #[test]
    fn aq_whirlwind_repicks_on_intermediate_ticks_and_only_wipes_on_the_last() {
        assert_eq!(
            aq_whirlwind_threat_action(SPELL_WHIRLWIND_TRIGGER, 1, 15, 2),
            AqWhirlwindThreatAction::WipeAndRepick,
        );
        assert_eq!(
            aq_whirlwind_threat_action(SPELL_WHIRLWIND_TRIGGER, 15, 15, 0),
            AqWhirlwindThreatAction::Wipe,
        );
    }

    #[test]
    fn alternate_aq_whirlwind_repicks_on_one_of_three_intermediate_rolls() {
        assert_eq!(
            aq_whirlwind_threat_action(SPELL_OTHER_WHIRLWIND_TRIGGER, 4, 15, 0),
            AqWhirlwindThreatAction::WipeAndRepick,
        );
        for skipped_roll in [1, 2] {
            assert_eq!(
                aq_whirlwind_threat_action(SPELL_OTHER_WHIRLWIND_TRIGGER, 4, 15, skipped_roll,),
                AqWhirlwindThreatAction::None,
            );
        }
    }

    #[test]
    fn twins_spawn_kneeling_until_the_intro_is_done() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();

        // Act — Vek'lor spawns pre-intro; Vek'nilash after the intro was saved DONE.
        aq.on_creature_create(NPC_VEKLOR, guid_of(NPC_VEKLOR), chamber());
        let pre_intro = aq.take_effects();
        aq.set_data(TYPE_TWINS_INTRO, ENCOUNTER_DONE);
        aq.on_creature_create(NPC_VEKNILASH, guid_of(NPC_VEKNILASH), chamber());
        let post_intro = aq.take_effects();

        // Assert
        assert_eq!(
            pre_intro,
            vec![MapEffect::SetCreatureStandState {
                guid: guid_of(NPC_VEKLOR),
                state: STAND_STATE_KNEEL,
            }],
            "an Emperor spawning before the intro should kneel (upstream OnCreatureCreate)"
        );
        assert_eq!(
            post_intro,
            vec![],
            "once the intro is DONE the Emperors spawn standing"
        );
    }

    #[test]
    fn the_twins_intro_plays_once_from_the_areatrigger() {
        // Arrange — the narrator and both (kneeling) Emperors are in place.
        let mut aq = InstanceTempleOfAhnqiraj::default();
        aq.on_creature_create(NPC_MASTERS_EYE, guid_of(NPC_MASTERS_EYE), chamber());
        aq.on_creature_create(NPC_VEKLOR, guid_of(NPC_VEKLOR), chamber());
        aq.on_creature_create(NPC_VEKNILASH, guid_of(NPC_VEKNILASH), chamber());
        aq.take_effects();

        // Act / Assert — crossing the trigger fires the Eye's emote and its delayed dissolve…
        aq.on_area_trigger(
            AREATRIGGER_TWIN_EMPERORS,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        let eye_emote = MapEffect::MonsterBroadcastText {
            entry: NPC_MASTERS_EYE,
            text_id: EMOTE_EYE_INTRO as u32,
        };
        assert_eq!(
            aq.take_effects(),
            vec![
                eye_emote,
                MapEffect::DespawnCreatureAfter {
                    guid: guid_of(NPC_MASTERS_EYE),
                    delay_ms: EYE_INTRO_DESPAWN_MS,
                },
            ]
        );
        assert_eq!(aq.get_data(TYPE_TWINS_INTRO), ENCOUNTER_IN_PROGRESS);
        // …two seconds later the Emperors rise…
        aq.update(2_000);
        assert_eq!(
            aq.take_effects(),
            vec![
                MapEffect::SetCreatureStandState {
                    guid: guid_of(NPC_VEKLOR),
                    state: STAND_STATE_STAND,
                },
                MapEffect::SetCreatureStandState {
                    guid: guid_of(NPC_VEKNILASH),
                    state: STAND_STATE_STAND,
                },
            ]
        );
        // …six seconds later Vek'lor opens the exchange…
        aq.update(6_000);
        assert_eq!(
            aq.take_effects(),
            vec![MapEffect::MonsterScriptText {
                entry: NPC_VEKLOR,
                text_id: SAY_EMPERORS_INTRO_1,
            }]
        );
        // …and the remaining five lines (6/8/3/3/1 s) close with the DONE save.
        for step_ms in [6_000, 8_000, 3_000, 3_000, 1_000] {
            aq.update(step_ms);
            assert_eq!(aq.take_effects().len(), 1, "each step speaks one line");
        }
        assert_eq!(
            aq.get_data(TYPE_TWINS_INTRO),
            ENCOUNTER_DONE,
            "the last line saves the intro for the instance's life span"
        );
        // A later crossing is inert.
        aq.on_area_trigger(
            AREATRIGGER_TWIN_EMPERORS,
            world_core::scripts::AreaTriggerPlayer::LIVING,
        );
        assert_eq!(
            aq.take_effects(),
            vec![],
            "the intro plays once (upstream's NOT_STARTED gate)"
        );
    }

    #[test]
    fn skeram_image_health_factor_scales_up_as_the_prophet_weakens() {
        // Arrange / Act / Assert — the three split thresholds map to progressively tankier images.
        // The boundaries are exclusive, matching upstream's `< 25` / `< 50` / else cascade.
        assert!((SkeramAi::image_health_factor(0.75) - 0.10).abs() < f32::EPSILON);
        assert!((SkeramAi::image_health_factor(0.50) - 0.10).abs() < f32::EPSILON);
        assert!((SkeramAi::image_health_factor(0.49) - 0.20).abs() < f32::EPSILON);
        assert!((SkeramAi::image_health_factor(0.25) - 0.20).abs() < f32::EPSILON);
        assert!((SkeramAi::image_health_factor(0.24) - 0.50).abs() < f32::EPSILON);
    }

    /// An Anubisath Sentinel enrages strictly BELOW 30% — a sentinel held on exactly 30% of its pool
    /// has not frenzied. upstream: `npc_anubisath_sentinelAI::ExecuteAction`'s
    /// `m_creature->GetHealthPercent() < 30.0f`.
    #[test]
    fn anubisath_sentinel_enrages_strictly_below_thirty_percent() {
        // A 1000 hp sentinel: 300 hp is exactly the threshold, 299 is under it.
        let pct = |hp: f32| hp / 1000.0;
        assert!(!anub_sentinel_enrages(pct(1000.0)));
        assert!(!anub_sentinel_enrages(pct(301.0)));
        assert!(
            !anub_sentinel_enrages(pct(300.0)),
            "on exactly 30% upstream's `< 30.0f` is false — the sentinel fights on"
        );
        assert!(anub_sentinel_enrages(pct(299.0)));
    }

    /// An Anubisath Defender's coin-flip enrage/explode fires strictly BELOW 10%.
    /// upstream: `npc_anubisath_defenderAI::ExecuteAction`'s
    /// `m_creature->GetHealthPercent() < 10.0f`.
    #[test]
    fn anubisath_defender_hp_check_fires_strictly_below_ten_percent() {
        // A 1000 hp defender: 100 hp is exactly the threshold, 99 is under it.
        let pct = |hp: f32| hp / 1000.0;
        assert!(!anub_defender_hp_check_due(pct(1000.0)));
        assert!(!anub_defender_hp_check_due(pct(101.0)));
        assert!(
            !anub_defender_hp_check_due(pct(100.0)),
            "on exactly 10% upstream's `< 10.0f` is false — no enrage and no explosion"
        );
        assert!(anub_defender_hp_check_due(pct(99.0)));
    }

    /// A raider who was swallowed is STILL a valid target for C'Thun's phase-2 spells once he is
    /// back in the chamber — the encounter must not go quiet around him.
    ///
    /// This is the second half of in-game report 88 ("C'Thun … when I got teleported back nothing
    /// happened after that"). The stomach round trip is ~200 yd each way, so `Player::TeleportTo`
    /// runs `CombatStop()` and the raider is gone from every threat list in the room. When the
    /// phase-2 arms picked their victims off C'Thun's threat list, a small group emptied it the
    /// first time anyone was swallowed and the whole body phase stopped: no tentacles, no further
    /// swallows, no route back onto the list, so no Flesh Tentacle deaths and no Weakened window.
    /// Upstream never reads the threat list here — 26237 / 26217 / 26767 all select
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, an area scan, which is what this models.
    ///
    /// Mutation-checked under nextest: flipping the `!raider.digesting` sense (so the ejected
    /// raider stays excluded and the digesting one is farmed) fails this test alone; so does
    /// dropping the `!raider.gm_mode` clause.
    #[test]
    fn an_ejected_raider_is_selectable_again_while_the_digesting_are_not() {
        // Arrange — three raiders in the chamber: one fighting, one digesting, one dead.
        let fighting = raider(1);
        let digesting = ScannedRaider {
            digesting: true,
            ..raider(2)
        };
        let corpse = ScannedRaider {
            alive: false,
            ..raider(3)
        };
        // A `.gm on` operator is not a target in either oracle — cmangos because they are not a
        // hostile unit for the area scan, vmangos via `SelectRandomAliveNotStomach`'s explicit
        // `!player->IsGameMaster()`.
        let gm = ScannedRaider {
            gm_mode: true,
            ..raider(4)
        };
        let scanned = [fighting, digesting, corpse, gm];

        // Act — the raider in the stomach is spat back out (the exit chain strips the acid).
        let ejected = ScannedRaider {
            digesting: false,
            ..digesting
        };
        let after_eject = [fighting, ejected, corpse, gm];

        // Assert
        assert_eq!(
            selectable_chamber_targets(&scanned),
            vec![fighting.guid],
            "only the raider fighting in the room is a tentacle/swallow target"
        );
        assert_eq!(
            selectable_chamber_targets(&after_eject),
            vec![fighting.guid, ejected.guid],
            "once ejected he is selectable again — the encounter keeps going around him"
        );
        assert_eq!(
            digesting_raiders(&scanned),
            vec![digesting.guid],
            "the reset port-out executes exactly whoever is alive in the stomach"
        );
        assert!(
            digesting_raiders(&after_eject).is_empty(),
            "an ejected raider must not be executed by a later wipe"
        );
    }

    /// The wipe probe runs every 10 s while it is armed, and not at all while it is off — upstream
    /// takes `SPELL_CHECK_RESET_AURA` away for the whole Weakened window so an exposed C'Thun can
    /// never reset out from under the raid, and puts it back in `HandleEndWeaken`.
    ///
    /// Before this the body had no probe at all: a wiped phase-2 attempt left C'Thun standing
    /// forever, `IN_PROGRESS`, doing nothing.
    ///
    /// Mutation-checked under nextest: arming the probe in `weaken` (instead of clearing it) fails
    /// the `None` arm; dropping the `remaining > diff` early return fails the first arm.
    #[test]
    fn the_wipe_probe_ticks_every_ten_seconds_and_is_silent_while_weakened() {
        // Arrange — armed, as `arm_and_spawn` leaves it.
        let mut probe = Some(CTHUN_CHECK_RESET_MS);

        // Act / Assert — one tick short, then the tick that crosses it, then the re-arm.
        assert!(
            !advance_reset_probe(&mut probe, CTHUN_CHECK_RESET_MS - 1),
            "the scan is not due before the 10 s period"
        );
        assert!(advance_reset_probe(&mut probe, 1), "the period elapsed");
        assert_eq!(
            probe,
            Some(CTHUN_CHECK_RESET_MS),
            "a fired probe re-arms for the next period"
        );

        // Act / Assert — the Weakened window turns it off entirely.
        let mut weakened = None;
        assert!(
            !advance_reset_probe(&mut weakened, CTHUN_CHECK_RESET_MS * 10),
            "no amount of time resets the encounter while C'Thun is exposed"
        );
        assert_eq!(weakened, None, "and the probe stays off");
    }

    /// Only the SECOND Flesh Tentacle death weakens C'Thun, and it does so regardless of phase.
    ///
    /// The count used to be gated on the armored phase and compared with `>=`. The gate silently
    /// dropped a kill landing on any other phase edge, and `>=` would have re-fired the 45 s window
    /// on a third death — a tentacle left standing from the previous armored cycle, since
    /// `HandleWeaken` stops spawning but never despawns them.
    ///
    /// Mutation-checked under nextest: relaxing the predicate to `>=` fails this test alone.
    #[test]
    fn the_second_flesh_tentacle_death_weakens_cthun_and_no_other() {
        assert_eq!(MAX_FLESH_TENTACLES, 2, "two Flesh Tentacles wait inside");
        assert!(!flesh_death_weakens(1), "one down is not the window");
        assert!(flesh_death_weakens(2), "both down opens the 45 s window");
        assert!(
            !flesh_death_weakens(3),
            "a stray leftover tentacle must not re-open it"
        );
    }
}

#[cfg(test)]
mod raid_parity_tests {
    use super::*;
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::scripts::POINT_MOTION_TYPE;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// A `MOD_RESISTANCE` marker aura the caster lands on itself, so a self-cast shows on it.
    fn self_marker(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [22, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell
    }

    /// Vek'lor in a fight with one player standing `distance` yards from him on the x axis.
    fn veklor_against_player_at(distance: f32) -> (ScriptHarness, ObjectGuid) {
        // Arcane Burst's effect radius is index 13 (10 yd).
        let mut burst = self_marker(SPELL_ARCANE_BURST);
        burst.radius_index = [13, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spell_radius(13, 10.0)
            .with_spells([burst]);
        let player = map.spawn_player();
        let veklor = map.spawn_scripted(NPC_VEKLOR, Box::<VeklorAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
            creature.position.x = distance;
        });
        map.engage(veklor, player);
        map.ctx(veklor).add_threat(player, 1_000.0);
        (map, veklor)
    }

    /// Vek'lor fights from 40 yd and only Arcane Bursts when his top-aggro player stands inside
    /// the burst's radius. He used to chase into melee and burst his own tank every 5 s.
    /// upstream: `boss_twinemperors.cpp` `boss_veklorAI::Reset` (`m_attackDistance = 40.f`) and
    /// `VEKLOR_ARCANE_BURST` (`SelectAttackingTarget(ATTACKING_TARGET_TOPAGGRO, 0,
    /// SPELL_ARCANE_BURST, SELECT_FLAG_PLAYER | SELECT_FLAG_USE_EFFECT_RADIUS)`).
    #[tokio::test]
    async fn veklor_holds_range_and_bursts_only_a_raider_in_his_face() {
        // Arrange / Act — a ranged tank 30 yd out.
        let (mut map, veklor) = veklor_against_player_at(30.0);
        map.update(veklor, 1_000);

        // Assert
        assert!(map.ctx(veklor).is_ranged_unit(), "he fights at range");
        assert!(
            map.aura_casters(veklor, SPELL_ARCANE_BURST).is_empty(),
            "no burst with nobody inside its radius"
        );

        // Arrange / Act — someone runs into his face.
        let (mut map, veklor) = veklor_against_player_at(2.0);
        map.update(veklor, 1_000);

        // Assert
        assert_eq!(map.aura_casters(veklor, SPELL_ARCANE_BURST), vec![veklor]);
    }

    /// A Giant Claw Tentacle ruptures the ground once 2 s after it erupts and tremors once at
    /// 7 s; neither repeats. upstream: `boss_cthun.cpp` `npc_giant_claw_tentacleAI`
    /// (`AddCustomAction(GIANTCLAW_RUPTURE, 2000u, …)` / `(GIANTCLAW_GROUND_TREMOR, 7000u, …)`,
    /// whose handlers never re-arm).
    #[tokio::test]
    async fn a_giant_claw_tentacle_ruptures_and_tremors_once() {
        // Arrange
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells([
            self_marker(SPELL_GIANT_GROUND_RUPTURE),
            self_marker(SPELL_GROUND_TREMOR),
        ]);
        let player = map.spawn_player();
        // The Giant Claw Tentacle, summoned by 26216. upstream: `NPC_GIANT_CLAW_TENTACLE`.
        let tentacle =
            map.spawn_scripted(15_728, Box::<GiantClawTentacleAi>::default(), |creature| {
                creature.faction = 14;
                creature.level = 63;
            });
        map.engage(tentacle, player);

        // Act / Assert — each fires on its own clock.
        map.update(tentacle, 2_000);
        assert_eq!(
            map.aura_casters(tentacle, SPELL_GIANT_GROUND_RUPTURE),
            vec![tentacle]
        );
        map.update(tentacle, 5_000);
        assert_eq!(
            map.aura_casters(tentacle, SPELL_GROUND_TREMOR),
            vec![tentacle]
        );

        // Act / Assert — and never again.
        map.remove_aura(tentacle, SPELL_GIANT_GROUND_RUPTURE);
        map.remove_aura(tentacle, SPELL_GROUND_TREMOR);
        for _ in 0..10 {
            map.update(tentacle, 2_000);
        }
        assert!(
            map.aura_casters(tentacle, SPELL_GIANT_GROUND_RUPTURE)
                .is_empty()
        );
        assert!(map.aura_casters(tentacle, SPELL_GROUND_TREMOR).is_empty());
    }

    /// The six creatures Despawn Tentacles (26399) reaches, per `spell_script_target`: the Claw
    /// (15725), Eye (15726), Giant Claw (15728) and Giant Eye (15334) Tentacles, the Tentacle
    /// Portal (15904) and the Giant Tentacle Portal (15910).
    const DESPAWNED_BY_26399: [u32; 6] = [15_725, 15_726, 15_728, 15_334, 15_904, 15_910];

    /// The C'Thun chamber with Despawn Tentacles and Despawn Tent Port as the DB carries them —
    /// 26399's two dummy effects gathering its script targets within 100 yd of the caster
    /// (`TARGET_LOCATION_CASTER_SRC` + `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_SRC_LOC`, radius index 12),
    /// 26404's dummy on the nearest portal within 5 yd (`TARGET_UNIT_SCRIPT_NEAR_CASTER`, radius
    /// index 8) — bound to their scripts.
    fn chamber_with_despawn_spells() -> ScriptHarness {
        let mut tentacles = SpellTemplate::test_zeroed();
        tentacles.id = SPELL_DESPAWN_TENTACLES;
        tentacles.effect = [3, 3, 0];
        tentacles.implicit_target_a = [22, 22, 0];
        tentacles.implicit_target_b = [7, 7, 0];
        tentacles.radius_index = [12, 12, 0];
        let mut port = SpellTemplate::test_zeroed();
        port.id = SPELL_DESPAWN_TENT_PORT;
        port.effect = [3, 0, 0];
        port.implicit_target_a = [38, 0, 0];
        port.radius_index = [8, 0, 0];
        let script_targets = DESPAWNED_BY_26399
            .into_iter()
            .map(|entry| (SPELL_DESPAWN_TENTACLES, 1, entry))
            .chain([
                (SPELL_DESPAWN_TENT_PORT, 1, 15_904),
                (SPELL_DESPAWN_TENT_PORT, 1, 15_910),
            ]);
        ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spell_radii([(12, 100.0), (8, 5.0)])
            .with_spells_and_script_targets([tentacles, port], script_targets)
            .with_spell_scripts([
                (
                    SPELL_DESPAWN_TENTACLES,
                    Box::new(DespawnTentacles) as Box<dyn SpellScript>,
                ),
                (
                    SPELL_DESPAWN_TENT_PORT,
                    Box::new(DespawnTentPort) as Box<dyn SpellScript>,
                ),
            ])
    }

    /// One creature of each entry 26399 reaches, standing about the chamber, plus a Flesh
    /// Tentacle it does not list.
    fn tentacles_about_the_chamber(map: &mut ScriptHarness) -> (Vec<ObjectGuid>, ObjectGuid) {
        let tentacles = DESPAWNED_BY_26399
            .into_iter()
            .zip(1_u8..)
            .map(|(entry, i)| {
                map.spawn_creature(entry, |creature| {
                    creature.position.x = 10.0 * f32::from(i);
                })
            })
            .collect();
        let flesh = map.spawn_creature(NPC_FLESH_TENTACLE, |creature| creature.position.y = 5.0);
        (tentacles, flesh)
    }

    /// A wipe in phase 1 clears every tentacle and portal off the floor — including the Claw
    /// Tentacles a raider, not the Eye, summoned. upstream: `boss_cthun.cpp`
    /// `boss_eye_of_cthunAI::EnterEvadeMode` (`DoCastSpellIfCan(nullptr, SPELL_DESPAWN_TENTACLES,
    /// TRIGGERED_OLD_TRIGGERED)`) + `DespawnTentacles`.
    #[tokio::test]
    async fn the_eyes_wipe_despawns_every_tentacle_in_the_chamber() {
        // Arrange
        let mut map = chamber_with_despawn_spells();
        let eye = map.spawn_scripted(
            NPC_EYE_OF_CTHUN,
            Box::<EyeOfCthunAi>::default(),
            |creature| {
                creature.faction = 14;
                creature.level = 63;
            },
        );
        let (tentacles, flesh) = tentacles_about_the_chamber(&mut map);

        // Act
        map.evade(eye);

        // Assert
        for tentacle in tentacles {
            assert!(map.despawn_queued(tentacle), "{tentacle:?} is despawned");
        }
        assert!(!map.despawn_queued(flesh), "26399 does not list it");
    }

    /// C'Thun's death clears every tentacle and portal off the floor, whoever summoned them.
    /// upstream: `boss_cthun.cpp` `boss_cthunAI::JustDied` (`DoCastSpellIfCan(nullptr,
    /// SPELL_DESPAWN_TENTACLES, TRIGGERED_OLD_TRIGGERED)`) + `DespawnTentacles`.
    #[tokio::test]
    async fn cthuns_death_despawns_every_tentacle_in_the_chamber() {
        // Arrange
        let mut map = chamber_with_despawn_spells();
        let raider = map.spawn_player();
        let cthun = map.spawn_scripted(NPC_CTHUN, Box::<CthunBodyAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        let (tentacles, flesh) = tentacles_about_the_chamber(&mut map);

        // Act
        map.kill(cthun, raider);

        // Assert
        for tentacle in tentacles {
            assert!(map.despawn_queued(tentacle), "{tentacle:?} is despawned");
        }
        assert!(!map.despawn_queued(flesh), "26399 does not list it");
    }

    /// A slain Giant Claw Tentacle closes the portal it rose from, and only that one. upstream:
    /// `boss_cthun.cpp` `npc_giant_claw_tentacleAI::JustDied` (`CastSpell(nullptr,
    /// SPELL_DESPAWN_TENT_PORT, TRIGGERED_OLD_TRIGGERED)`) + `DespawnTentPort`.
    #[tokio::test]
    async fn a_slain_giant_claw_tentacle_closes_its_portal() {
        // Arrange
        let mut map = chamber_with_despawn_spells();
        let raider = map.spawn_player();
        let tentacle =
            map.spawn_scripted(15_728, Box::<GiantClawTentacleAi>::default(), |creature| {
                creature.faction = 14;
                creature.level = 63;
            });
        let portal = map.spawn_creature(15_910, |creature| creature.position.x = 1.0);
        let far_portal = map.spawn_creature(15_910, |creature| creature.position.x = 40.0);

        // Act
        map.kill(tentacle, raider);

        // Assert
        assert!(map.despawn_queued(portal), "its own portal closes");
        assert!(
            !map.despawn_queued(far_portal),
            "another tentacle's stays open"
        );
    }

    /// A raider (or, for the Eye Tentacle ring, the Eye) casting `summon` as the DB has it — one
    /// `SUMMON_WILD` of `entry` on the caster — with Birth (26586, `SPELL_EFFECT_SPAWN` on the
    /// caster) bound to [`BirthTentacles`], `summon` bound to [`SummonTentacle`], and the portals
    /// and Ground Rupture self markers. Returns the harness, the summoner and the landed tentacle.
    fn tentacle_emerging(summon: u32, entry: u32) -> (ScriptHarness, ObjectGuid, ObjectGuid) {
        let mut wild = SpellTemplate::test_zeroed();
        wild.id = summon;
        wild.effect = [41, 0, 0];
        wild.implicit_target_a = [18, 0, 0];
        wild.misc_value = [i32::try_from(entry).expect("entry fits"), 0, 0];
        let mut birth = SpellTemplate::test_zeroed();
        birth.id = SPELL_BIRTH_TENTACLE;
        birth.effect = [46, 0, 0];
        birth.implicit_target_a = [1, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([
                wild,
                birth,
                self_marker(SPELL_SUMMON_PORTAL),
                self_marker(SPELL_SUMMON_GIANT_PORTAL),
                self_marker(SPELL_TENTACLE_GROUND_RUPTURE),
            ])
            .with_spell_scripts([
                (summon, Box::new(SummonTentacle) as Box<dyn SpellScript>),
                (
                    SPELL_BIRTH_TENTACLE,
                    Box::new(BirthTentacles) as Box<dyn SpellScript>,
                ),
            ]);
        let raider = map.spawn_player();
        map.ctx(raider)
            .creature_cast_triggered_untargeted(raider, summon);
        let tentacle = map
            .summon_requests()
            .first()
            .map(|request| request.guid)
            .expect("the summon spell asks for its tentacle");
        map.land_summon(tentacle, raider);
        (map, raider, tentacle)
    }

    /// A Claw Tentacle (26140) or any Eye Tentacle of the ring (26144-26151) breaks the floor as it
    /// lands: it casts Birth, which opens the Tentacle Portal (26396 → 15904) under it and throws up
    /// a Ground Rupture (26139) — never the Giant Tentacle Portal. upstream: `boss_cthun.cpp`
    /// `SummonHookTentacle::OnSummon` / `SummonEyeTentacle::OnSummon` + `BirthTentacles` (the
    /// `NPC_EYE_TENTACLE` / `NPC_CLAW_TENTACLE` arm).
    #[tokio::test]
    async fn a_claw_or_eye_tentacle_opens_its_portal_and_ruptures_the_ground() {
        let small = std::iter::once((SPELL_SUMMON_HOOK_TENTACLE, NPC_CLAW_TENTACLE)).chain(
            SPELL_SUMMON_EYE_TENTACLE
                .into_iter()
                .map(|spell| (spell, NPC_EYE_TENTACLE)),
        );
        for (summon, entry) in small {
            // Arrange + Act
            let (mut map, _raider, tentacle) = tentacle_emerging(summon, entry);

            // Assert
            assert_eq!(
                map.aura_casters(tentacle, SPELL_SUMMON_PORTAL),
                vec![tentacle],
                "{summon}'s tentacle opens the Tentacle Portal"
            );
            assert_eq!(
                map.aura_casters(tentacle, SPELL_TENTACLE_GROUND_RUPTURE),
                vec![tentacle],
                "{summon}'s tentacle ruptures the ground"
            );
            assert!(
                map.aura_casters(tentacle, SPELL_SUMMON_GIANT_PORTAL)
                    .is_empty()
            );
        }
    }

    /// A Giant Claw (26216) or Giant Eye (26768) Tentacle opens the Giant Tentacle Portal (26477 →
    /// 15910) as it lands — no small portal, and no Ground Rupture from Birth (the Giant Claw's own
    /// Giant Ground Rupture is its AI's). upstream: `boss_cthun.cpp`
    /// `SummonGiantHookTentacles::OnSummon` / `SummonGiantEyeTentacles::OnSummon` + `BirthTentacles`
    /// (the `NPC_GIANT_CLAW_TENTACLE` / `NPC_GIANT_EYE_TENTACLE` arm).
    #[tokio::test]
    async fn a_giant_tentacle_opens_the_giant_portal() {
        for (summon, entry) in [
            (SPELL_SUMMON_GIANT_HOOK_TENTACLE, NPC_GIANT_CLAW_TENTACLE),
            (SPELL_SUMMON_GIANT_EYE_TENTACLE, NPC_GIANT_EYE_TENTACLE),
        ] {
            // Arrange + Act
            let (mut map, _raider, tentacle) = tentacle_emerging(summon, entry);

            // Assert
            assert_eq!(
                map.aura_casters(tentacle, SPELL_SUMMON_GIANT_PORTAL),
                vec![tentacle],
                "{summon}'s tentacle opens the Giant Tentacle Portal"
            );
            assert!(map.aura_casters(tentacle, SPELL_SUMMON_PORTAL).is_empty());
            assert!(
                map.aura_casters(tentacle, SPELL_TENTACLE_GROUND_RUPTURE)
                    .is_empty()
            );
        }
    }

    /// Birth cast by anything but a tentacle — the raider who summoned it — opens nothing.
    /// upstream: `BirthTentacles::OnEffectExecute` (`if (!caster->IsCreature()) return;` and the
    /// entry switch with no default arm).
    #[tokio::test]
    async fn birth_from_anything_but_a_tentacle_opens_nothing() {
        // Arrange
        let (mut map, raider, _tentacle) =
            tentacle_emerging(SPELL_SUMMON_HOOK_TENTACLE, NPC_CLAW_TENTACLE);
        let flesh = map.spawn_creature(NPC_FLESH_TENTACLE, |_| {});

        // Act
        map.ctx(raider)
            .creature_cast_triggered_untargeted(raider, SPELL_BIRTH_TENTACLE);
        map.ctx(flesh)
            .creature_cast_triggered_untargeted(flesh, SPELL_BIRTH_TENTACLE);

        // Assert
        for caster in [raider, flesh] {
            assert!(map.aura_casters(caster, SPELL_SUMMON_PORTAL).is_empty());
            assert!(
                map.aura_casters(caster, SPELL_SUMMON_GIANT_PORTAL)
                    .is_empty()
            );
            assert!(
                map.aura_casters(caster, SPELL_TENTACLE_GROUND_RUPTURE)
                    .is_empty()
            );
        }
    }

    /// Every Entangle Fankriss lands also spawns Vekniss Hatchlings in that Entangle's alcove.
    /// upstream: `boss_fankriss.cpp` `EntangleFankriss::OnEffectExecute` (Entangle 720 → Spawn
    /// Vekniss Hatchling 26630, 731 → 26631, 1121 → 26632), bound by `spell_scripts`.
    #[tokio::test]
    async fn every_entangle_spawns_its_alcoves_hatchlings() {
        for (entangle, hatchlings) in ENTANGLE_SPELLS.into_iter().zip(HATCHLING_SPELLS) {
            // Arrange — the Entangle roots a player (a marker on the struck enemy).
            let mut web = SpellTemplate::test_zeroed();
            web.id = entangle;
            web.effect = [6, 0, 0];
            web.implicit_target_a = [6, 0, 0];
            web.apply_aura = [22, 0, 0];
            web.misc_value = [1, 0, 0];
            web.base_dice = [1, 0, 0];
            web.attributes_ex3 |= world_core::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
            let mut map = ScriptHarness::new()
                .with_map_id(531, 1)
                .with_spells([web, self_marker(hatchlings)])
                .with_spell_scripts([(
                    entangle,
                    Box::new(EntangleFankriss::for_entangle(entangle))
                        as Box<dyn world_core::scripts::SpellScript>,
                )]);
            let player = map.spawn_player();
            let fankriss = map.spawn_creature(15_510, |creature| {
                creature.faction = 14;
                creature.level = 63;
            });

            // Act
            map.ctx(fankriss).cast_triggered(player, entangle);

            // Assert
            assert_eq!(
                map.aura_casters(fankriss, hatchlings),
                vec![fankriss],
                "Entangle {entangle} spawns its hatchlings ({hatchlings})"
            );
        }
    }

    /// The burrow's first Dirt Mound wears Summon Ouro and every later one Summon Ouro Scarabs
    /// Periodic; the first mound's tick raises Ouro under it — where it has roamed, not where he
    /// went down — and spends that mound, leaving the others to their scarabs.
    /// upstream: `boss_ouro.cpp` `boss_ouroAI::JustSummoned(Creature*)` (`m_firstMound ?
    /// SPELL_SUMMON_OURO_TRIGG : SPELL_SCARABS_PERIODIC`), 26642's 26061 summon at the mound, and
    /// `npc_ouro_moundAI::JustSummoned` (`ForcedDespawn(1)`)
    #[tokio::test]
    async fn ouros_first_mound_raises_him_and_the_rest_spew_scarabs() {
        // Arrange — burrowed at the origin, a raider still alive.
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells([
            self_marker(SPELL_SUMMON_OURO_TRIGG),
            self_marker(SPELL_SCARABS_PERIODIC),
        ]);
        let raider = map.spawn_player();
        let ouro = map.spawn_creature(NPC_OURO, hostile);
        map.attach_script(
            ouro,
            Box::new(OuroAi {
                phase: OuroPhase::Burrowed,
                ..OuroAi::default()
            }),
        );
        map.engage(ouro, raider);

        // Act — his burrow's mounds land.
        let first = map.spawn_summoned(NPC_DIRT_MOUND, ouro, Box::<DirtMoundAi>::default());
        let second = map.spawn_summoned(NPC_DIRT_MOUND, ouro, Box::<DirtMoundAi>::default());

        // Assert
        assert_eq!(
            map.aura_casters(first, SPELL_SUMMON_OURO_TRIGG),
            vec![first]
        );
        assert!(map.aura_casters(first, SPELL_SCARABS_PERIODIC).is_empty());
        assert_eq!(
            map.aura_casters(second, SPELL_SCARABS_PERIODIC),
            vec![second]
        );
        assert!(map.aura_casters(second, SPELL_SUMMON_OURO_TRIGG).is_empty());

        // Act — the first mound roams to (30, 40); its 30 s tick comes.
        if let Some(mound) = map.creature_mut(first) {
            mound.position.x = 30.0;
            mound.position.y = 40.0;
        }
        SummonOuroAtMound.on_periodic_trigger(&mut map.ctx(first), first);

        // Assert — he is up under it, the mound spent, the other left to its scarabs.
        let at = map.creature(ouro).map(|c| (c.position.x, c.position.y));
        assert_eq!(at, Some((30.0, 40.0)));
        assert!(map.despawn_queued(first));
        assert!(!map.despawn_queued(second));
    }

    /// A Dirt Mound's Summon Ouro Scarabs Periodic tick has the mound cast the scarab summon
    /// itself, and a mound that has summoned is spent.
    /// upstream: `boss_ouro.cpp` `PeriodicScarabTrigger` (`data.spellInfo = SPELL_SUMMON_SCARABS`,
    /// `data.caster = aura->GetTarget()`) and `npc_ouro_moundAI::JustSummoned` (`ForcedDespawn(1)`)
    #[tokio::test]
    async fn a_dirt_mound_spews_its_scarabs_and_is_spent() {
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_SUMMON_SCARABS)]);
        let mound = map.spawn_scripted(NPC_DIRT_MOUND, Box::<DirtMoundAi>::default(), hostile);

        PeriodicScarabTrigger.on_periodic_trigger(&mut map.ctx(mound), mound);
        assert_eq!(map.aura_casters(mound, SPELL_SUMMON_SCARABS), vec![mound]);
        assert!(!map.despawn_queued(mound));

        let scarab = map.spawn_creature(NPC_OURO_SCARAB, hostile);
        map.dispatch(mound, |script, ctx| {
            script.on_summoned(ctx, scarab, NPC_OURO_SCARAB);
        });
        assert!(map.despawn_queued(mound));
    }

    /// A Dirt Mound chases a random raider with a million threat, first a second after it appears
    /// and then every 5-10 s; a combat reset does not re-arm that first second.
    /// upstream: `boss_ouro.cpp` `npc_ouro_moundAI::PickNewTarget` (`DoResetThreat()`,
    /// `SELECT_FLAG_PLAYER`, `AddThreat(target, 1000000.f)`) and `JustRespawned`
    /// (`ResetTimer(1, 1000)`)
    #[tokio::test]
    async fn a_dirt_mound_hunts_a_raider_with_a_million_threat() {
        let mut map = ScriptHarness::new().with_map_id(531, 1);
        let raider = map.spawn_player();
        let mound = map.spawn_scripted(NPC_DIRT_MOUND, Box::<DirtMoundAi>::default(), hostile);

        map.update(mound, 999);
        assert_eq!(map.threat(mound, raider), None, "not yet");
        map.dispatch(mound, |script, ctx| script.reset(ctx));
        map.update(mound, 1);
        assert!(
            map.threat(mound, raider)
                .is_some_and(|threat| threat >= 1_000_000.0),
            "a reset keeps the clock; the chase is on with a million threat"
        );
    }

    /// The mound that would raise Ouro fails the encounter when a wipe sends it home; the others
    /// only despawn.
    /// upstream: `boss_ouro.cpp` `npc_ouro_moundAI::EnterEvadeMode` (`if
    /// (HasAura(SPELL_SUMMON_OURO_TRIGG)) SetData(TYPE_OURO, FAIL)`, `ForcedDespawn(1000)`)
    #[tokio::test]
    async fn a_wiping_first_mound_fails_the_ouro_encounter() {
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default())
            .with_spells([self_marker(SPELL_SUMMON_OURO_TRIGG)])
            .with_aura_scripts([(
                SPELL_SUMMON_OURO_TRIGG,
                Box::new(SummonOuroAtMound) as Box<dyn AuraScript>,
            )]);
        let raider = map.spawn_player();
        let other = map.spawn_scripted(NPC_DIRT_MOUND, Box::<DirtMoundAi>::default(), hostile);
        map.engage(other, raider);
        map.evade(other);
        assert_ne!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
        assert!(map.despawn_queued(other));

        let first = map.spawn_scripted(NPC_DIRT_MOUND, Box::<DirtMoundAi>::default(), hostile);
        map.apply_aura(first, first, SPELL_SUMMON_OURO_TRIGG);
        map.engage(first, raider);
        map.evade(first);
        assert_eq!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
    }

    /// When a royal is consumed the survivors stop fighting, run to its body, heal to full there,
    /// and only rejoin the fight 2 s later. They used to heal in place and keep swinging.
    /// upstream: `boss_bug_trio.cpp` `boss_silithidRoyaltyAI::ReceiveAIEvent(AI_EVENT_CUSTOM_A)`
    /// (`SetCombatScriptStatus(true)` + `MovePoint(POINT_CONSUME, invoker close point)`),
    /// `MovementInform(POINT_CONSUME)` (`SPELL_FULL_HEAL` + `ResetTimer(ROYALTY_DEVOUR_DELAY,
    /// 2000)`) and `HandleDevourDelay`.
    #[tokio::test]
    async fn the_survivors_run_to_the_consumed_royal_before_they_heal() {
        // Arrange — the trio, known to the instance; Vem lies 20 yd from Kri.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default())
            .with_spells([self_marker(SPELL_BUG_FULL_HEAL)]);
        let player = map.spawn_player();
        let kri = map.spawn_scripted(NPC_KRI, Box::<KriAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        let vem = map.spawn_scripted(NPC_VEM, Box::<VemAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
            creature.position.x = 20.0;
        });
        for bug in [kri, vem] {
            map.announce_creature(bug);
        }
        map.engage(kri, player);

        // Act — Vem is consumed.
        map.dispatch(vem, |script, ctx| script.just_prevented_death(ctx));

        // Assert — Kri breaks off and runs; no heal yet.
        assert_eq!(map.motion_kind(kri), Some(GeneratorKind::Point));
        assert!(map.combat_paused(kri), "he stops fighting for the run");
        assert!(
            map.aura_casters(kri, SPELL_BUG_FULL_HEAL).is_empty(),
            "the heal waits for the arrival"
        );

        // Act / Assert — at Vem's body he heals, and rejoins the fight 2 s later.
        map.dispatch(kri, |script, ctx| {
            script.on_movement_inform(ctx, POINT_MOTION_TYPE, POINT_CONSUME);
        });
        assert_eq!(map.aura_casters(kri, SPELL_BUG_FULL_HEAL), vec![kri]);
        assert!(map.combat_paused(kri), "the 2 s pause after the heal");
        map.update(kri, 2_000);
        assert!(!map.combat_paused(kri), "back in the fight");
    }
    /// A mutated bug poisons itself only when it is not poisoned already, turns hostile and charges
    /// the CLOSEST raider on its threat list — not whichever one the zone pull happened to list
    /// first. upstream: `boss_twinemperors.cpp` `MutateBug::OnApply` (:409-418,
    /// `DoCastSpellIfCan(nullptr, SPELL_VIRULENT_POISON, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`,
    /// `SetInCombatWithZone()`, `AI()->AttackClosestEnemy()`)
    #[tokio::test]
    async fn a_mutated_bug_keeps_its_poison_and_charges_the_closest_raider() {
        // Arrange — the far raider joins the map first, so a zone pull alone would pick him.
        // A marker aura any friendly hand can put on the bug.
        let mut poison = self_marker(SPELL_VIRULENT_POISON);
        poison.implicit_target_a = [21, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([poison]);
        let _far = map.spawn_player_at(30.0, 0.0, 0.0);
        let near = map.spawn_player_at(3.0, 0.0, 0.0);
        let bug = map.spawn_creature(NPC_QIRAJI_SCARAB, |creature| creature.level = 60);
        // Already poisoned — by another hand, so a second holder would show.
        let veknilash = map.spawn_creature(NPC_VEKNILASH, |creature| creature.level = 63);
        map.apply_aura(veknilash, bug, SPELL_VIRULENT_POISON);
        assert_eq!(
            map.aura_casters(bug, SPELL_VIRULENT_POISON),
            vec![veknilash]
        );

        // Act
        MutateBug.on_apply(&mut map.ctx(bug), bug, 0);

        // Assert
        assert_eq!(
            map.aura_casters(bug, SPELL_VIRULENT_POISON),
            vec![veknilash],
            "CAST_AURA_NOT_PRESENT: a bug already poisoned casts no second poison"
        );
        assert_eq!(map.ctx(bug).victim(), Some(near), "AttackClosestEnemy");
    }

    /// The Mouth Tentacle's ride (26332's effect-0 aura) ending casts Digestive Acid Teleport
    /// (26220) from its rider — the port into the stomach; its other auras ending do not.
    /// upstream: `boss_cthun.cpp` `CThunMouthTentacle::OnApply` (`EFFECT_INDEX_0`, `!apply` →
    /// `target->CastSpell(nullptr, SPELL_DIGESTIVE_ACID_TELEPORT, TRIGGERED_OLD_TRIGGERED)`)
    #[tokio::test]
    async fn the_mouth_tentacles_ride_ending_ports_its_rider_into_the_stomach() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_DIGESTIVE_ACID_TELEPORT)]);
        let raider = map.spawn_player();

        // Act / Assert — the stun (effect 1) ending does nothing.
        CThunMouthTentacle.on_remove(&mut map.ctx(raider), raider, AuraRemoveMode::Expire, 1);
        assert!(
            map.aura_casters(raider, SPELL_DIGESTIVE_ACID_TELEPORT)
                .is_empty()
        );

        // Act / Assert — the ride (effect 0) ending ports him.
        CThunMouthTentacle.on_remove(&mut map.ctx(raider), raider, AuraRemoveMode::Expire, 0);
        assert_eq!(
            map.aura_casters(raider, SPELL_DIGESTIVE_ACID_TELEPORT),
            vec![raider]
        );
    }

    /// The teleport's triggered Digestive Acid (26479) puts the stacking stomach damage-over-time (26476) on the
    /// raider it landed — which is what the foot-of-C'Thun area trigger and every chamber scan read
    /// as "in the stomach". Upstream leaves 26479's script effect unhandled; see `UPSTREAM_BUGS.md`
    /// (A swallowed raider never gets Digestive Acid).
    #[tokio::test]
    async fn landing_in_the_stomach_starts_the_digestive_acid() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_DIGESTIVE_ACID)]);
        let raider = map.spawn_player();

        // Act
        DigestiveAcidEnter.on_effect(&mut map.ctx(raider), raider);

        // Assert
        assert_eq!(map.aura_casters(raider, SPELL_DIGESTIVE_ACID), vec![raider]);
    }

    /// Sartura, the Prophet Skeram and Emperor Vek'lor react to killing a player with their slay
    /// line at most once every ten seconds, and never to killing a creature.
    /// upstream: `boss_sartura.cpp` / `boss_skeram.cpp` / `boss_twinemperors.cpp` (`AddOnKillText`)
    /// → `CombatAI::KilledUnit`.
    #[tokio::test]
    async fn aq40_slay_lines_react_to_player_kills_once_per_ten_seconds() {
        let bosses: [(&str, u32, u32, Box<dyn CreatureScript>); 3] = [
            (
                "Sartura",
                NPC_SARTURA,
                SAY_SARTURA_SLAY,
                Box::<SarturaAi>::default(),
            ),
            (
                "Skeram",
                NPC_SKERAM,
                SAY_SKERAM_SLAY,
                Box::<SkeramAi>::default(),
            ),
            (
                "Vek'lor",
                NPC_VEKLOR,
                SAY_VEKLOR_SLAY,
                Box::<VeklorAi>::default(),
            ),
        ];
        for (name, entry, slay, script) in bosses {
            // Arrange
            let mut map = ScriptHarness::new()
                .with_map_id(531, 1)
                .with_broadcast_texts([(slay, "Slay line")]);
            let player = map.spawn_player();
            let boss = map.spawn_scripted(entry, script, |_| {});
            let bug = map.spawn_creature(NPC_QIRAJI_SCARAB, |_| {});

            // Act / Assert
            crate::base::combat_ai::assert_reacts_to_player_kills_once_per_ten_seconds(
                &mut map, boss, player, bug, name,
            );
        }
    }

    /// The Eye of C'Thun's tentacles come from the periodic auras it takes on as it is pulled —
    /// 26152 (the Eye Tentacle ring, every 45 s) and 26397 (an 8 s Claw Tentacle scan whose struck
    /// raider casts 26140 through [`SummonCThunTentacles`]) — not from hand clocks: the Eye itself
    /// never summons a Claw Tentacle nor casts the ring.
    /// upstream: `boss_cthun.cpp` `boss_eye_of_cthunAI::Aggro` (`DoCastSpellIfCan(nullptr,
    /// SPELL_SUMMON_EYE_TENTACLES / SPELL_SUMMON_HOOK_TENTACLES_1, CAST_TRIGGERED |
    /// CAST_AURA_NOT_PRESENT)`).
    #[tokio::test]
    async fn the_eye_summons_its_tentacles_through_its_periodic_auras() {
        // Arrange
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells(
            [SPELL_SUMMON_EYE_TENTACLES, SPELL_SUMMON_HOOK_TENTACLES_1]
                .into_iter()
                .chain(SPELL_SUMMON_EYE_TENTACLE)
                .map(self_marker),
        );
        let raider = map.spawn_player();
        let eye = map.spawn_scripted(
            NPC_EYE_OF_CTHUN,
            Box::<EyeOfCthunAi>::default(),
            |creature| {
                creature.faction = 14;
                creature.level = 63;
            },
        );

        // Act
        map.engage(eye, raider);
        map.update(eye, 1);

        // Assert — both auras on the Eye.
        assert_eq!(map.aura_casters(eye, SPELL_SUMMON_EYE_TENTACLES), vec![eye]);
        assert_eq!(
            map.aura_casters(eye, SPELL_SUMMON_HOOK_TENTACLES_1),
            vec![eye]
        );

        // Act — a minute of fighting.
        for _ in 0..60 {
            map.update(eye, 1_000);
        }

        // Assert — no hand-placed Claw Tentacle, no hand-cast ring.
        let summoned: Vec<u32> = map
            .summon_requests()
            .iter()
            .map(|request| request.entry)
            .collect();
        assert!(
            summoned.is_empty(),
            "the Eye summons nothing itself: {summoned:?}"
        );
        assert!(
            map.aura_casters(eye, SPELL_SUMMON_EYE_TENTACLE[0])
                .is_empty()
        );
    }

    /// Each tick of an Eye Tentacle aura casts all eight compass-bearing Eye Tentacle summons from
    /// the aura's caster. upstream: `boss_cthun.cpp` `PeriodicSummonEyeTrigger::OnPeriodicTrigger`.
    #[tokio::test]
    async fn an_eye_tentacle_aura_tick_casts_the_eight_compass_summons() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells(SPELL_SUMMON_EYE_TENTACLE.map(self_marker));
        let eye = map.spawn_creature(NPC_EYE_OF_CTHUN, |creature| creature.level = 63);

        // Act
        PeriodicSummonEyeTrigger.on_periodic_trigger(&mut map.ctx(eye), eye);

        // Assert
        for spell in SPELL_SUMMON_EYE_TENTACLE {
            assert_eq!(map.aura_casters(eye, spell), vec![eye], "spell {spell}");
        }
    }

    /// A risen C'Thun takes on the Eye Tentacle (26769) and Mouth Tentacle (26236) periodic
    /// auras; their ticks — not hand clocks — bring the ring and the swallow, so in the first
    /// thirty seconds C'Thun casts no ring himself and no raider is sent for a ride. Weakening
    /// takes both auras off again.
    /// upstream: `boss_cthun.cpp` `DoSpawnTentacles` / `StopSpawningTentacles`.
    #[tokio::test]
    async fn risen_cthun_rings_and_swallows_through_his_periodic_auras() {
        // Arrange
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells(
            [
                SPELL_SUMMON_EYE_TENTACLES_P2,
                SPELL_SUMMON_MOUTH_TENTACLES_1,
                SPELL_SUMMON_MOUTH_TENTACLE,
                SPELL_CTHUN_TRANSFORM,
                SPELL_CTHUN_VULNERABLE,
            ]
            .into_iter()
            .chain(SPELL_SUMMON_EYE_TENTACLE)
            .map(self_marker),
        );
        let raider = map.spawn_player();
        let cthun = map.spawn_scripted(NPC_CTHUN, Box::<CthunBodyAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        map.dispatch(cthun, |script, ctx| {
            script.on_notify(ctx, cthun, EVENT_EYE_DIED);
        });

        // Act — he rises, then thirty seconds pass.
        map.update(cthun, 5_000);
        for _ in 0..30 {
            map.update(cthun, 1_000);
        }

        // Assert
        assert_eq!(
            map.aura_casters(cthun, SPELL_SUMMON_EYE_TENTACLES_P2),
            vec![cthun]
        );
        assert_eq!(
            map.aura_casters(cthun, SPELL_SUMMON_MOUTH_TENTACLES_1),
            vec![cthun]
        );
        assert!(
            map.aura_casters(raider, SPELL_SUMMON_MOUTH_TENTACLE)
                .is_empty(),
            "the swallow is 26236's tick, not a script clock"
        );
        assert!(
            map.aura_casters(cthun, SPELL_SUMMON_EYE_TENTACLE[0])
                .is_empty(),
            "the ring is 26769's tick, not a script clock"
        );

        // Act — both Flesh Tentacles die.
        for _ in 0..MAX_FLESH_TENTACLES {
            map.dispatch(cthun, |script, ctx| {
                script.on_summon_died(ctx, cthun, NPC_FLESH_TENTACLE);
            });
        }

        // Assert
        assert!(
            map.aura_casters(cthun, SPELL_SUMMON_EYE_TENTACLES_P2)
                .is_empty()
        );
        assert!(
            map.aura_casters(cthun, SPELL_SUMMON_MOUTH_TENTACLES_1)
                .is_empty()
        );
    }

    /// A Mouth Tentacle scan (26237) makes the one raider it strikes cast Summon Mouth Tentacle
    /// (26332) on himself — the ride. upstream: `boss_cthun.cpp` `SummonCThunTentacles`.
    #[tokio::test]
    async fn a_mouth_tentacle_scan_sends_one_raider_for_a_ride() {
        // Arrange — the scan as the DB has it.
        let mut scan = SpellTemplate::test_zeroed();
        scan.id = SPELL_SUMMON_MOUTH_TENTACLES_2;
        scan.effect = [77, 0, 0];
        scan.implicit_target_a = [22, 0, 0];
        scan.implicit_target_b = [15, 0, 0];
        scan.radius_index = [12, 0, 0];
        scan.attributes_ex3 |= world_core::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spell_radius(12, 100.0)
            .with_spells([scan, self_marker(SPELL_SUMMON_MOUTH_TENTACLE)])
            .with_spell_scripts([(
                SPELL_SUMMON_MOUTH_TENTACLES_2,
                Box::new(SummonCThunTentacles) as Box<dyn SpellScript>,
            )]);
        let raid: Vec<ObjectGuid> = (0..3).map(|_| map.spawn_player()).collect();
        let cthun = map.spawn_creature(NPC_CTHUN, |creature| {
            creature.faction = 14;
            creature.level = 63;
        });

        // Act
        map.ctx(cthun)
            .cast_triggered_at_self(SPELL_SUMMON_MOUTH_TENTACLES_2);

        // Assert
        let riders: Vec<ObjectGuid> = raid
            .iter()
            .copied()
            .filter(|&p| map.aura_casters(p, SPELL_SUMMON_MOUTH_TENTACLE) == vec![p])
            .collect();
        assert_eq!(riders.len(), 1, "one ride: {riders:?}");
    }

    /// A risen C'Thun with one raider in the chamber, every Giant Tentacle spell a self marker.
    fn risen_cthun_with_giant_tentacle_markers() -> (ScriptHarness, ObjectGuid, ObjectGuid) {
        // He rises on an untriggered Transform and weakens on an untriggered Vulnerable, so both
        // must be castable.
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells([
            self_marker(SPELL_SUMMON_GIANT_HOOK_TENTACLE),
            self_marker(SPELL_SUMMON_GIANT_HOOKS_1),
            self_marker(SPELL_SUMMON_GIANT_EYE_TENTACLE),
            self_marker(SPELL_GIANT_EYE_TENTACLES_1),
            self_marker(SPELL_CTHUN_TRANSFORM),
            self_marker(SPELL_CTHUN_VULNERABLE),
        ]);
        let raider = map.spawn_player();
        let cthun = map.spawn_scripted(NPC_CTHUN, Box::<CthunBodyAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        map.dispatch(cthun, |script, ctx| {
            script.on_notify(ctx, cthun, EVENT_EYE_DIED);
        });
        map.update(cthun, 5_000);
        (map, raider, cthun)
    }

    /// The first Giant Claw Tentacle (10 s into the armored phase) and the first Giant Eye
    /// Tentacle (40 s in) are a raider casting the summon on himself — 26216 / 26768 — after which
    /// C'Thun takes on the 60 s periodic aura (26213 / 26766) whose ticks bring every later one.
    /// upstream: `boss_cthun.cpp` `ExecuteAction` (`CTHUN_CLAWTENTACLEDELAY` /
    /// `CTHUN_EYETENTACLEDELAY`: `player->CastSpell(nullptr, SPELL_SUMMON_GIANT_HOOK_TENTACLE)` +
    /// `DoCastSpellIfCan(nullptr, SPELL_SUMMON_GIANT_HOOKS_1, CAST_AURA_NOT_PRESENT)`).
    #[tokio::test]
    async fn cthuns_first_giant_tentacles_are_raider_casts_then_his_periodic_auras() {
        // Arrange
        let (mut map, raider, cthun) = risen_cthun_with_giant_tentacle_markers();

        // Act — 10 s into the armored phase.
        map.update(cthun, 10_000);

        // Assert — the claw, and the claw's aura; the eye is still 30 s out.
        assert_eq!(
            map.aura_casters(raider, SPELL_SUMMON_GIANT_HOOK_TENTACLE),
            vec![raider]
        );
        assert_eq!(
            map.aura_casters(cthun, SPELL_SUMMON_GIANT_HOOKS_1),
            vec![cthun]
        );
        assert!(
            map.aura_casters(raider, SPELL_SUMMON_GIANT_EYE_TENTACLE)
                .is_empty()
        );

        // Act — 40 s in.
        map.update(cthun, 30_000);

        // Assert
        assert_eq!(
            map.aura_casters(raider, SPELL_SUMMON_GIANT_EYE_TENTACLE),
            vec![raider]
        );
        assert_eq!(
            map.aura_casters(cthun, SPELL_GIANT_EYE_TENTACLES_1),
            vec![cthun]
        );
    }

    /// Weakening C'Thun stops the Giant Tentacles: both periodic auras come off him.
    /// upstream: `boss_cthun.cpp` `HandleWeaken` → `StopSpawningTentacles`.
    #[tokio::test]
    async fn weakening_cthun_takes_off_both_giant_tentacle_auras() {
        // Arrange — both Giant Tentacle auras on.
        let (mut map, _raider, cthun) = risen_cthun_with_giant_tentacle_markers();
        map.update(cthun, 40_000);
        assert_eq!(
            map.aura_casters(cthun, SPELL_SUMMON_GIANT_HOOKS_1),
            vec![cthun]
        );

        // Act — both Flesh Tentacles die.
        for _ in 0..MAX_FLESH_TENTACLES {
            map.dispatch(cthun, |script, ctx| {
                script.on_summon_died(ctx, cthun, NPC_FLESH_TENTACLE);
            });
        }

        // Assert
        assert!(
            map.aura_casters(cthun, SPELL_SUMMON_GIANT_HOOKS_1)
                .is_empty()
        );
        assert!(
            map.aura_casters(cthun, SPELL_GIANT_EYE_TENTACLES_1)
                .is_empty()
        );
    }

    /// Each tick of the Giant Claw aura (26217, an enemy area scan of the chamber) makes ONE raider
    /// cast Summon Giant Hook Tentacle (26216) on himself — one tentacle a minute, not one per
    /// raider. Upstream leaves 26217 uncapped; see `UPSTREAM_BUGS.md` (C'Thun's Giant Tentacle
    /// scans strike the whole raid). upstream: `boss_cthun.cpp` `SummonCThunTentacles`.
    #[tokio::test]
    async fn a_giant_claw_tentacle_scan_sends_one_raider_to_summon_it() {
        // Arrange — the scan as the DB has it: script effect, enemy area at the caster, no cap.
        let mut scan = SpellTemplate::test_zeroed();
        scan.id = SPELL_SUMMON_GIANT_HOOKS_2;
        scan.effect = [77, 0, 0];
        scan.implicit_target_a = [22, 0, 0];
        scan.implicit_target_b = [15, 0, 0];
        scan.radius_index = [12, 0, 0];
        scan.attributes_ex3 |= world_core::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spell_radius(12, 100.0)
            .with_spells([scan, self_marker(SPELL_SUMMON_GIANT_HOOK_TENTACLE)])
            .with_spell_scripts([(
                SPELL_SUMMON_GIANT_HOOKS_2,
                Box::new(SummonCThunTentacles) as Box<dyn SpellScript>,
            )]);
        let raid: Vec<ObjectGuid> = (0..4).map(|_| map.spawn_player()).collect();
        let cthun = map.spawn_creature(NPC_CTHUN, |creature| {
            creature.faction = 14;
            creature.level = 63;
        });

        // Act
        map.ctx(cthun)
            .cast_triggered_at_self(SPELL_SUMMON_GIANT_HOOKS_2);

        // Assert
        let summoners: Vec<ObjectGuid> = raid
            .iter()
            .copied()
            .filter(|&p| map.aura_casters(p, SPELL_SUMMON_GIANT_HOOK_TENTACLE) == vec![p])
            .collect();
        assert_eq!(summoners.len(), 1, "one Giant Claw Tentacle: {summoners:?}");
    }

    // ── Triggered self-casts: `CastSpell(this, …)` names the caster, `CastSpell(nullptr, …)`
    // nothing ──

    /// What a triggered cast's `SpellCastTargets` named, read off two probes of the same spell id:
    /// `(exclude_caster, named_unit)` — whether an exclude-caster self aura landed (only a cast
    /// naming no unit, upstream's selfTargeting cast, lands it; one naming its own caster is
    /// refused), and whether a `TARGET_UNIT` aura landed (it needs a named unit; a cast naming none
    /// is `BAD_TARGETS`).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495) →
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4802-4815 selfTargeting, :4902-4908
    /// the exclude-caster arm, :5046-5094 the check-targets loop)
    type Marking = (bool, bool);
    /// `CastSpell(nullptr, …)` / `DoCastSpellIfCan(nullptr, …)`.
    const NAMES_NOTHING: Marking = (true, false);
    /// `CastSpell(this, …)` / `DoCastSpellIfCan(m_creature, …)`.
    const NAMES_ITSELF: Marking = (false, true);

    /// The two probes for `id`: an exclude-caster self aura, then a `TARGET_UNIT` aura.
    fn probes(id: u32) -> [SpellTemplate; 2] {
        let mut excluding = self_marker(id);
        excluding.attributes_ex |= world_core::spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut named = self_marker(id);
        named.implicit_target_a = [world_core::spells::TARGET_UNIT, 0, 0];
        [excluding, named]
    }

    /// Runs `scenario` once per probe of `spells` (each loaded as that probe) and reads whether any
    /// of them landed on the unit the scenario returns.
    fn marking(
        spells: &[u32],
        scenario: impl Fn(ScriptHarness) -> (ScriptHarness, ObjectGuid),
    ) -> Marking {
        let landed = |probe: usize| {
            let templates = spells
                .iter()
                .filter_map(|&id| probes(id).into_iter().nth(probe));
            let (mut map, holder) = scenario(
                ScriptHarness::new()
                    .with_map_id(531, 1)
                    .with_spells(templates),
            );
            spells
                .iter()
                .any(|&id| !map.aura_casters(holder, id).is_empty())
        };
        (landed(0), landed(1))
    }

    /// A hostile raid boss template.
    fn hostile(creature: &mut world_core::entities::Creature) {
        creature.faction = 14;
        creature.level = 63;
    }

    /// Fankriss's Entangle spawns its hatchlings from a cast naming nothing.
    /// upstream: `boss_fankriss.cpp` `EntangleFankriss` (`spell->GetCaster()->CastSpell(nullptr,
    /// spellId, …)`)
    #[tokio::test]
    async fn fankriss_entangle_spawns_hatchlings_naming_nothing() {
        let hatchlings = marking(&HATCHLING_SPELLS, |mut map| {
            let player = map.spawn_player();
            let fankriss = map.spawn_creature(15_510, hostile);
            EntangleFankriss::for_entangle(ENTANGLE_SPELLS[0])
                .on_hit(&mut map.ctx(player), fankriss);
            (map, fankriss)
        });
        assert_eq!(hatchlings, NAMES_NOTHING);
    }

    /// True Fulfillment's second half is cast by the charmed raider naming himself.
    /// upstream: `boss_skeram.cpp` `TrueFulfillment::OnApply`
    /// (`aura->GetTarget()->CastSpell(aura->GetTarget(), SPELL_TRUE_FULFILLMENT_2, …)`)
    #[tokio::test]
    async fn true_fulfillment_names_the_charmed_raider() {
        let second = marking(&[SPELL_TRUE_FULFILLMENT_2], |mut map| {
            let player = map.spawn_player();
            TrueFulfillment.on_apply(&mut map.ctx(player), player, 0);
            (map, player)
        });
        assert_eq!(second, NAMES_ITSELF);
    }

    /// Viscidus's membrane names nothing; his slow names himself.
    /// upstream: `boss_viscidus.cpp` `Aggro` / `SetPhase` (`DoCastSpellIfCan(nullptr,
    /// SPELL_MEMBRANE_VISCIDUS, …)`, `DoCastSpellIfCan(m_creature, SPELL_VISCIDUS_SLOWED, …)`)
    #[tokio::test]
    async fn viscidus_names_nothing_for_his_membrane_and_himself_for_his_slow() {
        let membrane = marking(&[SPELL_MEMBRANE_VISCIDUS], |mut map| {
            let player = map.spawn_player();
            let viscidus = map.spawn_scripted(15_299, Box::<ViscidusAi>::default(), hostile);
            map.engage(viscidus, player);
            (map, viscidus)
        });
        assert_eq!(membrane, NAMES_NOTHING, "the membrane");
        let slowed = marking(&[SPELL_VISCIDUS_SLOWED], |mut map| {
            let viscidus = map.spawn_creature(15_299, hostile);
            ViscidusAi::default().set_phase(&mut map.ctx(viscidus), ViscidusPhase::Slowed);
            (map, viscidus)
        });
        assert_eq!(slowed, NAMES_ITSELF, "the slow");
    }

    /// Vek'nilash's Reset Double Attack names nothing.
    /// upstream: `boss_twinemperors.cpp` `boss_veknilashAI::Reset` (`DoCastSpellIfCan(nullptr,
    /// SPELL_DOUBLE_ATTACK, …)`)
    #[tokio::test]
    async fn veknilash_names_nothing_for_double_attack() {
        let double_attack = marking(&[SPELL_DOUBLE_ATTACK], |mut map| {
            let veknilash =
                map.spawn_scripted(NPC_VEKNILASH, Box::<VeknilashAi>::default(), hostile);
            (map, veknilash)
        });
        assert_eq!(double_attack, NAMES_NOTHING);
    }

    /// Ouro's Double Attack is an untriggered combat action naming nothing — not a reset buff —
    /// and the Ground Rupture he surfaces with strikes his victim: it is an enemy-target spell,
    /// which his old cast at himself had refused.
    /// upstream: `boss_ouro.cpp` `OURO_DOUBLE_ATTACK` (`AddCombatAction(OURO_DOUBLE_ATTACK,
    /// urand(1000, 10000))`, `if (DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK) == CAST_OK)`) /
    /// `HandleSpawnDelay` (`AttackClosestEnemy()` + `DoCastSpellIfCan(m_creature->GetVictim(),
    /// SPELL_GROUND_RUPTURE)`)
    #[tokio::test]
    async fn ouro_names_nothing_for_double_attack_and_ruptures_under_his_victim() {
        let mut visible = self_marker(SPELL_OURO_DOUBLE_ATTACK);
        visible.spell_visual = 1;
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([visible]);
        let player = map.spawn_player();
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), hostile);
        assert!(
            map.aura_casters(ouro, SPELL_OURO_DOUBLE_ATTACK).is_empty(),
            "no Double Attack at reset"
        );
        map.engage(ouro, player);
        let _ = map.sent_opcodes(player);
        map.update(ouro, 10_000);
        assert_eq!(
            map.aura_casters(ouro, SPELL_OURO_DOUBLE_ATTACK),
            vec![ouro],
            "Double Attack within ten seconds of the pull"
        );
        assert_eq!(
            map.spell_go_targets(player, SPELL_OURO_DOUBLE_ATTACK)
                .into_iter()
                .map(|(_, mask, _)| mask)
                .collect::<Vec<_>>(),
            vec![0],
            "Double Attack names nothing"
        );

        // Arrange — burrowed, with a raider on his threat list.
        let mut rupture = self_marker(SPELL_GROUND_RUPTURE);
        rupture.implicit_target_a = [world_core::spells::TARGET_UNIT_ENEMY, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([rupture]);
        let player = map.spawn_player();
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), hostile);
        map.engage(ouro, player);
        let mut ai = OuroAi {
            phase: OuroPhase::Burrowed,
            ..OuroAi::default()
        };

        // Act
        ai.emerge(&mut map.ctx(ouro), None);

        // Assert
        assert_eq!(map.aura_casters(player, SPELL_GROUND_RUPTURE), vec![ouro]);
    }

    /// The Eye of C'Thun's stealth detection names nothing; a swallowed raider takes Digestive Acid
    /// from a cast naming himself, as the acid's own periodic re-stacks it.
    /// upstream: `boss_cthun.cpp` `boss_eye_of_cthunAI::Reset` (`DoCastSpellIfCan(nullptr,
    /// SPELL_INVIS_AND_STEALTH_DETECT)`) / `DigestiveAcidPeriodic` (`caster->CastSpell(target,
    /// SPELL_DIGESTIVE_ACID, …)`)
    #[tokio::test]
    async fn the_eye_names_nothing_and_a_swallowed_raider_names_himself() {
        // The detection is an untriggered cast; its `SMSG_SPELL_GO` carries the block it named.
        let mut detect = self_marker(SPELL_INVIS_AND_STEALTH_DETECT);
        detect.spell_visual = 1;
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([detect]);
        let player = map.spawn_player();
        let eye = map.spawn_scripted(NPC_EYE_OF_CTHUN, Box::<EyeOfCthunAi>::default(), hostile);
        assert_eq!(
            map.aura_casters(eye, SPELL_INVIS_AND_STEALTH_DETECT),
            vec![eye]
        );
        assert_eq!(
            map.spell_go_targets(player, SPELL_INVIS_AND_STEALTH_DETECT)
                .into_iter()
                .map(|(_, mask, _)| mask)
                .collect::<Vec<_>>(),
            vec![0],
            "stealth detection names nothing"
        );
        let acid = marking(&[SPELL_DIGESTIVE_ACID], |mut map| {
            let player = map.spawn_player();
            DigestiveAcidEnter.on_effect(&mut map.ctx(player), player);
            (map, player)
        });
        assert_eq!(acid, NAMES_ITSELF, "Digestive Acid");
    }

    /// An Anubisath Defender's reflect and a Sentinel's ability name the creature itself.
    /// upstream: `mob_anubisath_sentinel.cpp` `npc_anubisath_defenderAI::Aggro`
    /// (`DoCastSpellIfCan(m_creature, reflectSpellId, CAST_TRIGGERED)`) /
    /// `npc_anubisath_sentinelAI::SetAbility` (`DoCastSpellIfCan(m_creature, m_myAbility,
    /// CAST_TRIGGERED)`)
    #[tokio::test]
    async fn the_anubisath_name_themselves_for_their_reflects_and_abilities() {
        let reflect = marking(
            &[
                SPELL_ANUB_FIRE_ARCANE_REFLECT,
                SPELL_ANUB_SHADOW_FROST_REFLECT,
            ],
            |mut map| {
                let player = map.spawn_player();
                let defender =
                    map.spawn_scripted(15_277, Box::<AnubisathDefenderAi>::default(), hostile);
                map.engage(defender, player);
                (map, defender)
            },
        );
        assert_eq!(reflect, NAMES_ITSELF, "the Defender's reflect");
        let ability = marking(&ANUB_SENTINEL_ABILITIES, |mut map| {
            let player = map.spawn_player();
            let sentinel =
                map.spawn_scripted(15_264, Box::<AnubisathSentinelAi>::default(), hostile);
            map.engage(sentinel, player);
            (map, sentinel)
        });
        assert_eq!(ability, NAMES_ITSELF, "the Sentinel's ability");
    }

    // ── Trigger flags: the untriggered and aura-gated casts ─────────────────────────────────────

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced. `SMSG_SPELL_GO`: any cast of a spell with a visual that goes off.
    const SMSG_SPELL_START: u16 = 0x0131;
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// How many casts `observer` saw start since the last read (draining its queue).
    fn cast_starts(map: &mut ScriptHarness, observer: ObjectGuid) -> usize {
        map.sent_opcodes(observer)
            .into_iter()
            .filter(|&op| op == SMSG_SPELL_START)
            .count()
    }

    /// The casts upstream makes untriggered are announced with `SMSG_SPELL_START`.
    /// upstream: `boss_skeram.cpp` `DoTeleport` / `JustRespawned` (`DoCastSpellIfCan(nullptr,
    /// teleportSpellID)`, `(nullptr, SPELL_BIRTH)`), `boss_ouro.cpp` `HandleSpawnDelay`
    /// (`DoCastSpellIfCan(GetVictim(), SPELL_GROUND_RUPTURE)`), `boss_cthun.cpp`
    /// `boss_eye_of_cthunAI::Reset` (`DoCastSpellIfCan(nullptr, SPELL_INVIS_AND_STEALTH_DETECT)`),
    /// `boss_bug_trio.cpp` `DoSpecialAbility` (`DoCastSpellIfCan(nullptr, m_deathAbility)`)
    #[tokio::test]
    async fn aq_untriggered_casts_are_announced() {
        // Skeram and his two images each take a platform with a cast of their own.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells(SKERAM_TELEPORTS.map(self_marker));
        let player = map.spawn_player();
        let skeram = map.spawn_creature(NPC_SKERAM, hostile);
        let images = [
            map.spawn_creature(NPC_SKERAM, hostile),
            map.spawn_creature(NPC_SKERAM, hostile),
        ];
        let _ = map.sent_opcodes(player);
        SkeramAi::teleport_set(&mut map.ctx(skeram), &images, SKERAM_TELEPORTS);
        assert_eq!(cast_starts(&mut map, player), 3, "three teleports");

        // An image births in.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_SKERAM_BIRTH)]);
        let player = map.spawn_player();
        let skeram = map.spawn_creature(NPC_SKERAM, hostile);
        let _ = map.sent_opcodes(player);
        let image = map.spawn_summoned(NPC_SKERAM, skeram, Box::<SkeramAi>::default());
        assert_eq!(map.aura_casters(image, SPELL_SKERAM_BIRTH), vec![image]);
        assert_eq!(cast_starts(&mut map, player), 1, "Birth");

        // Ouro's Ground Rupture as he surfaces.
        let mut rupture = self_marker(SPELL_GROUND_RUPTURE);
        rupture.implicit_target_a = [world_core::spells::TARGET_UNIT_ENEMY, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([rupture]);
        let player = map.spawn_player();
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), hostile);
        map.engage(ouro, player);
        let _ = map.sent_opcodes(player);
        OuroAi {
            phase: OuroPhase::Burrowed,
            ..OuroAi::default()
        }
        .emerge(&mut map.ctx(ouro), None);
        assert_eq!(cast_starts(&mut map, player), 1, "Ground Rupture");

        // The Eye's stealth detection.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_INVIS_AND_STEALTH_DETECT)]);
        let player = map.spawn_player();
        let eye = map.spawn_creature(NPC_EYE_OF_CTHUN, hostile);
        let _ = map.sent_opcodes(player);
        EyeOfCthunAi::default().reset(&mut map.ctx(eye));
        assert_eq!(cast_starts(&mut map, player), 1, "stealth detection");

        // A consumed bug's death ability.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_SUMMON_POISON_CLOUD)]);
        let player = map.spawn_player();
        let kri = map.spawn_creature(NPC_KRI, hostile);
        let _ = map.sent_opcodes(player);
        BugCommon::new(SPELL_SUMMON_POISON_CLOUD).consume(&mut map.ctx(kri), NPC_KRI);
        assert_eq!(map.aura_casters(kri, SPELL_SUMMON_POISON_CLOUD), vec![kri]);
        assert_eq!(cast_starts(&mut map, player), 1, "the death ability");
    }

    /// The Reset/Aggro/phase buffs upstream casts `CAST_AURA_NOT_PRESENT` go out only while the
    /// boss lacks the aura.
    /// upstream: `boss_twinemperors.cpp` `boss_veknilashAI::Reset` (`SPELL_DOUBLE_ATTACK`),
    /// `boss_ouro.cpp` `npc_ouro_moundAI::Reset` (`SPELL_DIRTMOUND_PASSIVE`),
    /// `boss_viscidus.cpp` `Aggro` / `SetPhase` (`SPELL_MEMBRANE_VISCIDUS`,
    /// `SPELL_VISCIDUS_WEAKNESS`, `SPELL_VISCIDUS_SLOWED`, …: `CAST_TRIGGERED |
    /// CAST_AURA_NOT_PRESENT`)
    #[tokio::test]
    async fn aq_buffs_are_cast_only_while_absent() {
        type Cast = fn(&mut ScriptCtx<'_>);
        let cases: [(&str, u32, Cast); 5] = [
            ("Vek'nilash Double Attack", SPELL_DOUBLE_ATTACK, |ctx| {
                VeknilashAi::default().reset(ctx);
            }),
            ("Dirt Mound quake pulser", SPELL_DIRTMOUND_PASSIVE, |ctx| {
                DirtMoundAi::default().reset(ctx);
            }),
            ("Viscidus membrane", SPELL_MEMBRANE_VISCIDUS, |ctx| {
                let me = ctx.me();
                ViscidusAi::default().aggro(ctx, me);
            }),
            ("Viscidus weakness", SPELL_VISCIDUS_WEAKNESS, |ctx| {
                ViscidusAi::default().set_phase(ctx, ViscidusPhase::Normal);
            }),
            ("Viscidus slow", SPELL_VISCIDUS_SLOWED, |ctx| {
                // `SetPhase` strips the slow first; a second slow the same tick finds it up.
                let mut ai = ViscidusAi::default();
                ai.set_phase(ctx, ViscidusPhase::Slowed);
                ctx.cast_with_flags(
                    None,
                    SPELL_VISCIDUS_SLOWED,
                    cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
                );
            }),
        ];
        for (name, spell, cast) in cases {
            let mut visible = self_marker(spell);
            visible.spell_visual = 1;
            let mut map = ScriptHarness::new()
                .with_map_id(531, 1)
                .with_spells([visible]);
            let player = map.spawn_player();
            let unit = map.spawn_creature(15_299, hostile);
            if spell != SPELL_VISCIDUS_SLOWED {
                map.apply_aura(unit, unit, spell);
            }
            let _ = map.sent_opcodes(player);

            cast(&mut map.ctx(unit));

            let gos = map
                .sent_opcodes(player)
                .into_iter()
                .filter(|&op| op == SMSG_SPELL_GO)
                .count();
            let expected = usize::from(spell == SPELL_VISCIDUS_SLOWED);
            assert_eq!(
                gos, expected,
                "{name}: the aura already up keeps the cast from going out"
            );
        }
    }

    /// Ouro burrows only once his untriggered Submerge Visual starts: mid-cast he stays up, and
    /// the burrow goes on the next tick he is free.
    /// upstream: `boss_ouro.cpp` `Burrow` (`if (DoCastSpellIfCan(nullptr, SPELL_SUBMERGE_VISUAL) ==
    /// CAST_OK)`)
    #[tokio::test]
    async fn ouro_burrows_only_once_his_submerge_visual_starts() {
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_SUBMERGE_VISUAL)]);
        let player = map.spawn_player();
        let ouro = map.spawn_creature(NPC_OURO, hostile);
        map.engage(ouro, player);
        let mut ai = OuroAi::default();
        map.begin_casting(ouro, 1, player, 10_000);

        ai.burrow(&mut map.ctx(ouro));
        assert!(ai.phase == OuroPhase::Surface, "mid-cast he stays up");

        map.ctx(ouro).interrupt_non_melee_spells();
        ai.burrow(&mut map.ctx(ouro));
        assert!(ai.phase == OuroPhase::Burrowed, "free, he burrows");
    }

    /// C'Thun rises only once his untriggered Transform goes off, and weakens on a Vulnerable that
    /// cuts the cast he has in flight.
    /// upstream: `boss_cthun.cpp` `HandleEmerge` (`if (DoCastSpellIfCan(nullptr, SPELL_TRANSFORM) ==
    /// CAST_OK)`) / `HandleWeaken` (`DoCastSpellIfCan(nullptr, SPELL_CTHUN_VULNERABLE,
    /// CAST_INTERRUPT_PREVIOUS) == CAST_OK`)
    #[tokio::test]
    async fn cthun_rises_and_weakens_on_his_own_casts() {
        let mut map = ScriptHarness::new().with_map_id(531, 1).with_spells([
            self_marker(SPELL_CTHUN_TRANSFORM),
            self_marker(SPELL_CTHUN_VULNERABLE),
        ]);
        let player = map.spawn_player();
        let cthun = map.spawn_creature(NPC_CTHUN, hostile);
        let mut ai = CthunBodyAi {
            emerge_ms: Some(1),
            ..CthunBodyAi::default()
        };

        // Mid-cast, the Transform is refused and he stays dormant.
        map.begin_casting(cthun, 1, player, 10_000);
        ai.update(&mut map.ctx(cthun), 100);
        assert!(
            ai.phase == CthunPhase::Dormant,
            "the refused Transform leaves him dormant"
        );

        // Weakening cuts the cast in flight.
        let mut ai = CthunBodyAi {
            phase: CthunPhase::Armored,
            ..CthunBodyAi::default()
        };
        let _ = map.sent_opcodes(player);
        ai.weaken(&mut map.ctx(cthun));
        assert!(ai.phase == CthunPhase::Weakened);
        assert_eq!(map.casting(cthun), None, "Vulnerable interrupted his cast");
        assert_eq!(cast_starts(&mut map, player), 1, "Vulnerable is announced");
    }

    /// A tentacle's Birth and the portal and rupture it opens are untriggered casts that take no
    /// cast slot: all three are announced.
    /// upstream: `boss_cthun.cpp` `SummonHookTentacle::OnSummon` (`summon->CastSpell(nullptr,
    /// SPELL_BIRTH_TENTACLE, TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)`) / `BirthTentacles`
    /// (`caster->CastSpell(nullptr, SPELL_SUMMON_PORTAL` / `SPELL_GROUND_RUPTURE,
    /// TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)`)
    #[tokio::test]
    async fn a_tentacles_birth_casts_are_announced() {
        let (mut map, raider, tentacle) =
            tentacle_emerging(SPELL_SUMMON_HOOK_TENTACLE, NPC_CLAW_TENTACLE);
        assert_eq!(
            map.aura_casters(tentacle, SPELL_SUMMON_PORTAL),
            vec![tentacle]
        );
        assert_eq!(cast_starts(&mut map, raider), 3, "Birth, portal, rupture");
    }

    /// A dying sentinel shares its ability: it casts Transfer Power at each living packmate, and
    /// the relay has the DYING sentinel cast the ability and Heal Brethren at that packmate.
    /// upstream: `mob_anubisath_sentinel.cpp` `npc_anubisath_sentinelAI::DoTransferAbility`
    /// (`CastCustomSpell(buddy, SPELL_TRANSFER_POWER, &m_myAbility, …)`) → `SharePowers`
    /// (`caster->CastSpell(unitTarget, spellId, …)` / `(unitTarget, SPELL_HEAL_BRETH…, …)`)
    #[tokio::test]
    async fn a_dying_sentinel_casts_its_ability_at_its_packmates() {
        // Arrange
        /// `SPELL_EFFECT_DUMMY` / `TARGET_UNIT`.
        fn relay() -> SpellTemplate {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = SPELL_TRANSFER_POWER;
            spell.effect = [3, 0, 0];
            spell.implicit_target_a = [world_core::spells::TARGET_UNIT, 0, 0];
            spell
        }
        /// A marker aura on the unit the cast names.
        fn on_target(id: u32) -> SpellTemplate {
            let mut spell = SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [world_core::spells::TARGET_UNIT, 0, 0];
            spell.apply_aura = [4, 0, 0];
            spell
        }
        const MORTAL_STRIKE: u32 = 9_347;
        let mut map = ScriptHarness::new()
            .with_spells([
                relay(),
                on_target(MORTAL_STRIKE),
                on_target(SPELL_HEAL_BRETHREN),
            ])
            .with_spell_scripts([(
                SPELL_TRANSFER_POWER,
                Box::new(SharePowers) as Box<dyn world_core::scripts::SpellScript>,
            )]);
        let buddy = map.spawn_scripted(15_264, Box::<AnubisathSentinelAi>::default(), hostile);
        let dying = map.spawn_scripted(
            15_264,
            Box::new(AnubisathSentinelAi {
                buddies: vec![buddy],
                ..AnubisathSentinelAi::default()
            }),
            hostile,
        );
        // The leader handed each its ability (`SetAbility(true, …)`).
        map.dispatch(buddy, |script, ctx| script.on_notify(ctx, dying, 2_147));
        map.dispatch(dying, |script, ctx| {
            script.on_notify(ctx, buddy, MORTAL_STRIKE);
        });
        map.remove_aura(dying, MORTAL_STRIKE);
        let killer = map.spawn_player();

        // Act
        map.kill(dying, killer);

        // Assert
        assert_eq!(
            map.aura_casters(buddy, MORTAL_STRIKE),
            vec![dying],
            "the dying sentinel casts its ability at the packmate"
        );
        assert_eq!(
            map.aura_casters(buddy, SPELL_HEAL_BRETHREN),
            vec![dying],
            "and Heal Brethren"
        );
    }

    /// Back in his normal phase Viscidus casts Hate to Zero — an untriggered area dummy that
    /// zeroes his threat on the enemies within its 100 yards, not a wipe of his whole list, and
    /// which a cast in flight refuses.
    /// upstream: `boss_viscidus.cpp` `SetPhase(PHASE_NORMAL)` (`DoCastSpellIfCan(m_creature,
    /// SPELL_HATE_TO_ZERO)`), `spell_scripts.cpp` `HateToZero` (`modifyThreatPercent(target,
    /// -100)` on each struck enemy)
    #[tokio::test]
    async fn viscidus_normal_phase_casts_hate_to_zero() {
        // 20538 as live: `SPELL_EFFECT_DUMMY` at `TARGET_SRC_CASTER` /
        // `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, radius index 12 (100 yd).
        let mut hate = SpellTemplate::test_zeroed();
        hate.id = SPELL_HATE_TO_ZERO;
        hate.effect = [3, 0, 0];
        hate.implicit_target_a = [22, 0, 0];
        hate.implicit_target_b = [15, 0, 0];
        hate.radius_index = [12, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spell_radius(12, 100.0)
            .with_spells([hate])
            .with_spell_scripts([(
                SPELL_HATE_TO_ZERO,
                Box::new(crate::world_scripts::spell_scripts::ZeroCasterThreat)
                    as Box<dyn world_core::scripts::SpellScript>,
            )]);
        let near = map.spawn_player();
        let far = map.spawn_player_at(150.0, 0.0, 0.0);
        let viscidus = map.spawn_creature(15_299, hostile);
        map.engage(viscidus, near);
        map.ctx(viscidus).add_threat(near, 1_000.0);
        map.ctx(viscidus).add_threat(far, 1_000.0);

        // Act / Assert — mid-cast the untriggered cast is refused.
        map.begin_casting(viscidus, 1, near, 10_000);
        ViscidusAi::default().set_phase(&mut map.ctx(viscidus), ViscidusPhase::Normal);
        assert!(
            map.threat(viscidus, near)
                .is_some_and(|threat| threat > 0.0),
            "a refused Hate to Zero leaves his threat alone"
        );

        // Act / Assert — free, the dummy zeroes only the enemies inside its radius.
        map.ctx(viscidus).interrupt_non_melee_spells();
        ViscidusAi::default().set_phase(&mut map.ctx(viscidus), ViscidusPhase::Normal);
        assert_eq!(map.threat(viscidus, near), Some(0.0));
        assert!(
            map.threat(viscidus, far).is_some_and(|threat| threat > 0.0),
            "the raider beyond 100 yards keeps his threat"
        );
    }

    /// The last of the bug trio to fall — the one the raid actually kills — casts its death
    /// ability as it dies: Kri's poison cloud, Vem's Vengeance, Yauj's brood.
    /// upstream: `boss_bug_trio.cpp` `boss_silithidRoyaltyAI::JustDied` (`SetData(TYPE_BUG_TRIO,
    /// DONE)` then `DoSpecialAbility()` → `DoCastSpellIfCan(nullptr, m_deathAbility)`)
    #[tokio::test]
    async fn the_last_bug_casts_its_death_ability_as_it_dies() {
        type Spawn = fn(&mut ScriptHarness) -> ObjectGuid;
        let cases: [(&str, u32, Spawn); 3] = [
            ("Kri", SPELL_SUMMON_POISON_CLOUD, |map| {
                map.spawn_scripted(NPC_KRI, Box::<KriAi>::default(), hostile)
            }),
            ("Vem", SPELL_VENGEANCE, |map| {
                map.spawn_scripted(NPC_VEM, Box::<VemAi>::default(), hostile)
            }),
            ("Yauj", SPELL_SUMMON_YAUJ_BROOD, |map| {
                map.spawn_scripted(NPC_YAUJ, Box::<YaujAi>::default(), hostile)
            }),
        ];
        for (name, spell, spawn) in cases {
            let mut visible = self_marker(spell);
            visible.spell_visual = 1;
            let mut map = ScriptHarness::new()
                .with_map_id(531, 1)
                .with_spells([visible]);
            let player = map.spawn_player();
            let bug = spawn(&mut map);
            map.engage(bug, player);
            let _ = map.sent_opcodes(player);

            map.kill(bug, player);

            assert_eq!(
                map.spell_go_targets(player, spell).len(),
                1,
                "{name} casts its death ability as it dies"
            );
        }
    }

    /// The Prophet himself births in as he (re)spawns, as his images do — once per life, not on
    /// every wipe's reset.
    /// upstream: `boss_skeram.cpp` `JustRespawned` (`DoCastSpellIfCan(nullptr, SPELL_BIRTH)`, for
    /// the boss and his images alike)
    #[tokio::test]
    async fn skeram_births_in_as_he_spawns_not_on_each_reset() {
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_spells([self_marker(SPELL_SKERAM_BIRTH)]);

        let skeram = map.spawn_scripted(NPC_SKERAM, Box::<SkeramAi>::default(), hostile);
        assert_eq!(map.aura_casters(skeram, SPELL_SKERAM_BIRTH), vec![skeram]);

        map.remove_aura(skeram, SPELL_SKERAM_BIRTH);
        map.dispatch(skeram, |script, ctx| script.reset(ctx));
        assert!(
            map.aura_casters(skeram, SPELL_SKERAM_BIRTH).is_empty(),
            "a combat reset is not a new life"
        );
    }
}

#[cfg(test)]
mod ouro_spawner_tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::MapScript;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        DirtMoundAi, ENCOUNTER_DONE, ENCOUNTER_FAIL, EVENT_OURO_RISE_AT_MOUND, GO_SANDWORM_BASE,
        InstanceTempleOfAhnqiraj, MapEffect, NPC_DIRT_MOUND, NPC_OURO, NPC_OURO_SPAWNER, OuroAi,
        OuroSpawnerAi, SPELL_DIRTMOUND_PASSIVE, SPELL_SUMMON_BASE, TYPE_OURO,
    };

    /// upstream: `Opcodes.h` `SMSG_GAMEOBJECT_CUSTOM_ANIM` (`0x0B3`).
    const SMSG_GAMEOBJECT_CUSTOM_ANIM: u16 = 0x00B3;

    /// Ouro rises as an active object, so his fight runs whoever is in sight of him.
    /// upstream: `boss_ouro.cpp` `npc_ouro_spawnerAI::Aggro` — `SummonCreature(NPC_OURO, …,
    /// TEMPSPAWN_DEAD_DESPAWN, 0, true)`.
    #[tokio::test]
    async fn ouro_rises_as_an_active_object() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let spawner = map.spawn_scripted(NPC_OURO_SPAWNER, Box::<OuroSpawnerAi>::default(), |_| {});
        let ouro = map.next_summon_guid(NPC_OURO);

        // Act — the raid engages the spawner; Ouro lands.
        map.dispatch(spawner, |script, ctx| script.aggro(ctx, player));
        map.land_summon(ouro, spawner);

        // Assert
        assert!(map.is_active_object(ouro));
    }

    /// A Dirt Mound's Reset puts on only its Quake pulser. Dream Fog (24780) is the Emerald
    /// Dragons' sleep cloud: upstream casts it from the Dream Fog NPC's (15224) `EventAI`, and
    /// `boss_ouro.cpp` only lists it in its spell enum, so a mound never wears it.
    /// upstream: `boss_ouro.cpp` `npc_ouro_moundAI::Reset` (`DoCastSpellIfCan(nullptr,
    /// SPELL_DIRTMOUND_PASSIVE, CAST_AURA_NOT_PRESENT | CAST_TRIGGERED)`), `creature_ai_scripts`
    /// 1522401 (15224 casts 24780).
    #[tokio::test]
    async fn a_dirt_mound_wears_its_quake_pulser_and_no_dream_fog() {
        /// The Emerald Dragons' Dream Fog. upstream: `creature_ai_scripts` 1522401.
        const DREAM_FOG: u32 = 24_780;
        let aura = |id: u32| {
            let mut spell = world_core::spells::SpellTemplate::test_zeroed();
            spell.id = id;
            spell.effect = [6, 0, 0];
            spell.implicit_target_a = [1, 0, 0];
            spell.apply_aura = [4, 0, 0];
            spell
        };
        let mut map =
            ScriptHarness::new().with_spells([aura(SPELL_DIRTMOUND_PASSIVE), aura(DREAM_FOG)]);
        let mound = map.spawn_scripted(NPC_DIRT_MOUND, Box::<DirtMoundAi>::default(), |_| {});

        map.dispatch(mound, |script, ctx| script.reset(ctx));

        assert_eq!(
            map.aura_casters(mound, SPELL_DIRTMOUND_PASSIVE),
            vec![mound]
        );
        assert!(
            map.aura_casters(mound, DREAM_FOG).is_empty(),
            "no ScriptDevAI, EventAI or DB row puts Dream Fog on a mound"
        );
    }

    /// A respawned spawner summons Ouro again: its Reset re-arms the one-shot summon and puts its
    /// Dirt Mound passive back on. upstream: `npc_ouro_spawnerAI::Reset` (`m_bHasSummoned = false`
    /// + `DoCastSpellIfCan(nullptr, SPELL_DIRTMOUND_PASSIVE, CAST_AURA_NOT_PRESENT |
    /// CAST_TRIGGERED)`).
    #[tokio::test]
    async fn a_reset_spawner_summons_ouro_again() {
        // Arrange — the first pull already summoned Ouro.
        let mut marker = world_core::spells::SpellTemplate::test_zeroed();
        marker.id = SPELL_DIRTMOUND_PASSIVE;
        marker.effect = [6, 0, 0];
        marker.implicit_target_a = [1, 0, 0];
        marker.apply_aura = [22, 0, 0];
        marker.misc_value = [1, 0, 0];
        marker.base_dice = [1, 0, 0];
        let mut map = ScriptHarness::new().with_spells([marker]);
        let player = map.spawn_player();
        let spawner = map.spawn_scripted(NPC_OURO_SPAWNER, Box::<OuroSpawnerAi>::default(), |_| {});
        map.dispatch(spawner, |script, ctx| script.aggro(ctx, player));
        map.remove_aura(spawner, SPELL_DIRTMOUND_PASSIVE);

        // Act — the wipe respawns it, and the raid pulls it again.
        map.dispatch(spawner, |script, ctx| script.reset(ctx));
        map.dispatch(spawner, |script, ctx| script.aggro(ctx, player));

        // Assert
        let ouros = map
            .summon_requests()
            .iter()
            .filter(|request| request.entry == NPC_OURO)
            .count();
        assert_eq!(ouros, 2, "each pull of a fresh spawner raises Ouro");
        assert_eq!(
            map.aura_casters(spawner, SPELL_DIRTMOUND_PASSIVE),
            vec![spawner]
        );
    }

    /// The spawner steps aside once Ouro has landed, and stays down for a week — so only the
    /// instance's FAIL respawn, not its own clock, brings it back for another pull.
    /// upstream: `boss_ouro.cpp` `npc_ouro_spawnerAI::JustSummoned` (`ForcedDespawn()` +
    /// `SetRespawnDelay(604800)`).
    #[tokio::test]
    async fn the_spawner_steps_aside_for_a_week_as_ouro_lands() {
        // Arrange — a spawner whose DB row carries no week-long respawn.
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let spawner = map.spawn_scripted(
            NPC_OURO_SPAWNER,
            Box::<OuroSpawnerAi>::default(),
            |creature| creature.respawn_secs = 300,
        );
        let ouro = map.next_summon_guid(NPC_OURO);
        map.dispatch(spawner, |script, ctx| script.aggro(ctx, player));

        // Act
        map.land_summon(ouro, spawner);

        // Assert
        assert!(map.despawn_queued(spawner));
        assert_eq!(
            map.creature(spawner).map(|creature| creature.respawn_secs),
            Some(604_800)
        );
    }

    /// Ouro despawns once a wipe has sent him home, and the slot goes FAIL — which is what brings
    /// the spawner back for the next pull. upstream: `boss_ouroAI::JustReachedHome`
    /// (`SetData(TYPE_OURO, FAIL)` + `ForcedDespawn()`).
    #[tokio::test]
    async fn ouro_despawns_when_a_wipe_sends_him_home() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default());
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), |_| {});

        // Act
        map.reach_home(ouro);

        // Assert
        assert_eq!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
        assert!(map.despawn_queued(ouro), "the wiped Ouro leaves the field");
    }

    /// A failed Ouro brings the spawner back. upstream: `temple_of_ahnqiraj.cpp` `SetData`
    /// `case TYPE_OURO: case FAIL:` → `GetSingleCreatureFromStorage(NPC_OURO_SPAWNER)->Respawn()`.
    #[test]
    fn a_failed_ouro_respawns_his_spawner() {
        // Arrange
        let spawner = ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_OURO_SPAWNER, 1);
        let mut aq = InstanceTempleOfAhnqiraj::default();
        let lair = Position {
            map: 531,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        aq.on_creature_create(NPC_OURO_SPAWNER, spawner, lair);

        // Act
        aq.set_data(TYPE_OURO, ENCOUNTER_FAIL);

        // Assert
        assert_eq!(
            aq.take_effects(),
            vec![
                MapEffect::RespawnCreature(spawner),
                MapEffect::DespawnGameObject {
                    entry: GO_SANDWORM_BASE
                },
            ]
        );
    }

    /// Ouro's death clears his Sandworm Base off the field. upstream: `temple_of_ahnqiraj.cpp`
    /// `SetData` `case TYPE_OURO: case DONE:` →
    /// `GetSingleGameObjectFromStorage(GO_SANDWORM_BASE)->SetLootState(GO_JUST_DEACTIVATED)`.
    #[test]
    fn a_slain_ouro_takes_his_sandworm_base_down() {
        // Arrange
        let mut aq = InstanceTempleOfAhnqiraj::default();

        // Act
        aq.set_data(TYPE_OURO, ENCOUNTER_DONE);

        // Assert
        assert_eq!(
            aq.take_effects(),
            vec![MapEffect::DespawnGameObject {
                entry: GO_SANDWORM_BASE
            }]
        );
    }

    /// Ouro, freshly risen, in a fight with one raider, standing on the Sandworm Base his
    /// `SPELL_SUMMON_BASE` (26133) raised as he spawned. Returns `(map, raider, ouro, base)`.
    fn ouro_on_his_base() -> (ScriptHarness, ObjectGuid, ObjectGuid, ObjectGuid) {
        let mut summon_base = SpellTemplate::test_zeroed();
        summon_base.id = SPELL_SUMMON_BASE;
        summon_base.effect = [76, 0, 0];
        summon_base.implicit_target_a = [18, 0, 0];
        summon_base.misc_value = [i32::try_from(GO_SANDWORM_BASE).expect("entry fits"), 0, 0];
        // His burrow waits on an untriggered Submerge Visual, so it must be castable.
        let mut submerge = SpellTemplate::test_zeroed();
        submerge.id = super::SPELL_SUBMERGE_VISUAL;
        submerge.effect = [3, 0, 0];
        submerge.implicit_target_a = [1, 0, 0];
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default())
            .with_spells([summon_base, submerge]);
        let raider = map.spawn_player();
        let base = map.next_summoned_object_guid(GO_SANDWORM_BASE);
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });
        map.land_summoned_object(base, ouro);
        map.engage(ouro, raider);
        (map, raider, ouro, base)
    }

    /// Burrowing takes the Sandworm Base down with him. upstream: `boss_ouro.cpp` `Burrow`
    /// (`go->SetLootState(GO_JUST_DEACTIVATED)` + `SetForcedDespawn()` on `m_base`).
    #[tokio::test]
    async fn ouro_takes_his_sandworm_base_down_as_he_burrows() {
        // Arrange
        let (mut map, _raider, ouro, base) = ouro_on_his_base();
        assert!(map.gameobject_spawned(base), "the base stands under him");

        // Act — the 90 s submerge.
        map.update(ouro, 90_000);

        // Assert
        assert!(!map.gameobject_spawned(base));
    }

    /// A wipe that sends Ouro home takes his Sandworm Base down too. upstream: `boss_ouro.cpp`
    /// `JustReachedHome` (`go->SetLootState(GO_JUST_DEACTIVATED)` + `SetForcedDespawn()`).
    #[tokio::test]
    async fn a_wipe_takes_ouros_sandworm_base_down() {
        // Arrange
        let (mut map, _raider, ouro, base) = ouro_on_his_base();

        // Act
        map.evade(ouro);
        map.reach_home(ouro);

        // Assert
        assert!(!map.gameobject_spawned(base));
    }

    /// Ouro rising pulls the whole zone into his fight — a raider who never touched him included.
    /// upstream: `boss_ouro.cpp` `boss_ouroAI::JustRespawned` (`m_creature->SetInCombatWithZone()`).
    #[tokio::test]
    async fn ouro_rises_into_a_fight_with_the_zone() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default());
        let raider = map.spawn_player();
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });

        // Act
        map.dispatch(ouro, |script, ctx| script.just_respawned(ctx));

        // Assert
        assert!(
            map.threat(ouro, raider).is_some(),
            "the raider is on his list"
        );
        assert_ne!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
        assert!(!map.despawn_queued(ouro));
    }

    /// Ouro rising with nobody left alive to fight fails the encounter on the spot: the slot goes
    /// FAIL (which brings the spawner back) and he despawns. upstream: `boss_ouro.cpp`
    /// `boss_ouroAI::JustRespawned` (`if (!m_creature->IsInCombat()) JustReachedHome();`).
    #[tokio::test]
    async fn ouro_rising_with_nobody_alive_fails_the_encounter() {
        // Arrange — the only raider is dead.
        let mut map = ScriptHarness::new()
            .with_map_id(531, 1)
            .with_map_script(Box::<InstanceTempleOfAhnqiraj>::default());
        let raider = map.spawn_player();
        map.kill_player(raider);
        let ouro = map.spawn_scripted(NPC_OURO, Box::<OuroAi>::default(), |creature| {
            creature.faction = 14;
            creature.level = 63;
        });

        // Act
        map.dispatch(ouro, |script, ctx| script.just_respawned(ctx));

        // Assert
        assert_eq!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
        assert!(map.despawn_queued(ouro), "he sinks back out of the fight");
    }

    /// A raid that wipes while Ouro is burrowed fails the encounter as he resurfaces, rather than
    /// leaving him standing on an empty field. Upstream his resurface is a freshly summoned Ouro,
    /// whose `JustRespawned` runs the same zone pull and empty-zone fail as his first rise.
    /// upstream: `boss_ouro.cpp` `boss_ouroAI::JustRespawned` (`SetInCombatWithZone()` +
    /// `JustReachedHome()`), reached through the first mound's `SPELL_SUMMON_OURO_TRIGG` summon.
    #[tokio::test]
    async fn ouro_resurfacing_onto_a_wiped_raid_fails_the_encounter() {
        // Arrange — he burrows, and the raid dies under the mounds.
        let (mut map, raider, ouro, _base) = ouro_on_his_base();
        map.update(ouro, 90_000);
        map.kill_player(raider);
        let next_base = map.next_summoned_object_guid(GO_SANDWORM_BASE);

        // Act — his first mound's 30 s tick raises him.
        map.dispatch(ouro, |script, ctx| {
            script.on_notify(ctx, ouro, EVENT_OURO_RISE_AT_MOUND);
        });

        // Assert
        assert_eq!(map.map_data(TYPE_OURO), ENCOUNTER_FAIL);
        assert!(map.despawn_queued(ouro));
        assert_eq!(
            map.next_summoned_object_guid(GO_SANDWORM_BASE),
            next_base,
            "no fresh Sandworm Base rises for nobody"
        );
    }

    /// Ouro bursting out heaves his Sandworm Base (custom animation 0) 300 ms into the fight, and
    /// resurfacing raises a fresh base under him that heaves the same way.
    /// upstream: `boss_ouro.cpp` `JustRespawned` (`CastSpell(nullptr, SPELL_SUMMON_BASE)`) and the
    /// 300 ms `OURO_SPAWN` action (`go->SendGameObjectCustomAnim(m_base)`).
    #[tokio::test]
    async fn ouro_heaves_his_sandworm_base_as_he_bursts_out() {
        // Arrange
        let (mut map, raider, ouro, _base) = ouro_on_his_base();
        map.sent_opcodes(raider);

        // Act
        map.update(ouro, 300);

        // Assert
        assert!(
            map.sent_opcodes(raider)
                .contains(&SMSG_GAMEOBJECT_CUSTOM_ANIM),
            "the base heaves as he spawns"
        );

        // Act — he burrows, then his first mound's tick raises him onto a fresh base.
        map.update(ouro, 90_000);
        let second = map.next_summoned_object_guid(GO_SANDWORM_BASE);
        map.dispatch(ouro, |script, ctx| {
            script.on_notify(ctx, ouro, EVENT_OURO_RISE_AT_MOUND);
        });
        map.land_summoned_object(second, ouro);
        map.sent_opcodes(raider);
        map.update(ouro, 300);

        // Assert
        assert!(map.gameobject_spawned(second), "a new base under him");
        assert!(
            map.sent_opcodes(raider)
                .contains(&SMSG_GAMEOBJECT_CUSTOM_ANIM),
            "the new base heaves as he resurfaces"
        );
    }
}

#[cfg(test)]
mod bug_trio_reset_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{NPC_VEM, VemAi};

    /// Vem resets standing and running. upstream: `boss_bug_trio.cpp` `boss_vemAI::Reset` —
    /// `SetStandState(UNIT_STAND_STATE_STAND)` + `SetWalk(false)`.
    #[tokio::test]
    async fn vem_resets_standing_and_running() {
        let mut map = ScriptHarness::new();
        let vem = map.spawn_scripted(NPC_VEM, Box::<VemAi>::default(), |c| c.stand_state = 7);
        assert!(map.runs_by_default(vem));
        assert_eq!(map.creature(vem).map(|c| c.stand_state), Some(0));
    }
}
