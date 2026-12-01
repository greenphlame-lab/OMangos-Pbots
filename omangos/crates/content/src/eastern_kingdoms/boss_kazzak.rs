//! Lord Kazzak — the open-world demon boss of the Blasted Lands. A timer-driven shadow-magic
//! rotation: Shadow Volley, Cleave, Thunder Clap, Void Bolt, Mark of Kazzak (mana burn) and
//! Twisted Reflection, escalating into a Supreme Mode (Berserk) three minutes in. Two
//! `AuraScript`s carry the marks' sub-mechanics: Mark of Kazzak detonates (21058) when it
//! drains its target to empty mana, and Twisted Reflection reflects the struck target's
//! incoming damage as a heal (21064).
//!
//! Raid-unverifiable (no solo session reaches a 40-man boss), so the aura sub-mechanics are
//! ported literally from the C++ rather than reasoned from the fight.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/boss_kazzak.cpp`
//! [`boss_kazzakAI`], [`MarkOfLordKazzak`], [`TwistedReflection`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{AuraScript, CreatureScript, ProcInfo};
use world_core::world::ScriptCtx;

/// upstream: the `SAY_*` `script_texts`.
const SAY_INTRO: i32 = -1_000_147;
const SAY_AGGRO1: i32 = -1_000_148;
const SAY_AGGRO2: i32 = -1_000_149;
const SAY_SUPREME1: i32 = -1_000_150;
const SAY_SUPREME2: i32 = -1_000_151;
const SAY_KILL1: i32 = -1_000_152;
const SAY_KILL2: i32 = -1_000_153;
const SAY_KILL3: i32 = -1_000_154;
const SAY_DEATH: i32 = -1_000_155;

/// upstream: the `SPELL_*` ids.
const SPELL_SHADOW_VOLLEY: u32 = 21_341;
const SPELL_BERSERK: u32 = 21_340;
const SPELL_CLEAVE: u32 = 20_691;
const SPELL_THUNDERCLAP: u32 = 26_554;
const SPELL_VOIDBOLT: u32 = 21_066;
const SPELL_MARK_OF_KAZZAK: u32 = 21_056;
const SPELL_CAPTURESOUL: u32 = 21_053;
const SPELL_TWISTED_REFLECTION: u32 = 21_063;

/// Three minutes in, Kazzak enters Supreme Mode. upstream: `m_uiSupremeTimer = 3 * MINUTE`.
const SUPREME_MS: u32 = 180_000;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// A fair coin (the `urand(0, 1)` line picks). upstream: `urand(0, 1)`.
fn coin() -> bool {
    rand::rng().random_ratio(1, 2)
}

/// upstream: `boss_kazzakAI` — the rotation engine. Timers fire spells while a victim is held;
/// Supreme Mode (Berserk) ramps Shadow Volley once the three-minute clock runs out.
#[derive(Default)]
pub struct KazzakAi {
    /// The intro yell plays once per spawn (the `JustRespawned` line; `reset` is the only
    /// spawn signal here, so a flag keeps it off the combat-end resets).
    introduced: bool,
    /// Supreme Mode is on (Shadow Volley fires far faster). upstream: `m_bIsInBerserk`.
    berserk: bool,
    /// upstream: the spell timers.
    shadow_volley_ms: u32,
    cleave_ms: u32,
    thunderclap_ms: u32,
    voidbolt_ms: u32,
    mark_ms: u32,
    twisted_ms: u32,
    /// Counts down to Supreme Mode (0 = already triggered). upstream: `m_uiSupremeTimer`.
    supreme_ms: u32,
}

impl CreatureScript for KazzakAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.berserk = false;
        self.shadow_volley_ms = urand(3000, 12_000);
        self.cleave_ms = 7000;
        self.thunderclap_ms = urand(16_000, 20_000);
        self.voidbolt_ms = 30_000;
        self.mark_ms = 25_000;
        self.twisted_ms = 33_000;
        self.supreme_ms = SUPREME_MS;
        // upstream: JustRespawned says the intro. No respawn-only hook here, so play it the
        // first time the AI settles and never on a later combat-end reset.
        if !self.introduced {
            self.introduced = true;
            ctx.script_text(SAY_INTRO, None);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_CAPTURESOUL, CAST_TRIGGERED)`.
        ctx.cast_triggered_at_self(SPELL_CAPTURESOUL);
        ctx.script_text(if coin() { SAY_AGGRO1 } else { SAY_AGGRO2 }, None);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // upstream: KilledUnit — a 1-in-4 silence, else a random taunt (players only).
        if ctx.unit_entry(victim) != 0 {
            return; // a creature kill (entry != 0 means a creature in our model)
        }
        match rand::rng().random_range(0..4) {
            0 => ctx.script_text(SAY_KILL1, None),
            1 => ctx.script_text(SAY_KILL2, None),
            2 => ctx.script_text(SAY_KILL3, None),
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        ctx.script_text(SAY_DEATH, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();
        // Supreme Mode (Berserk).
        if self.supreme_ms != 0 {
            if self.supreme_ms <= diff {
                if ctx.cast(me, SPELL_BERSERK) {
                    ctx.script_text(if coin() { SAY_SUPREME1 } else { SAY_SUPREME2 }, None);
                    self.berserk = true;
                    self.shadow_volley_ms = 1000;
                }
                self.supreme_ms = 0;
            } else {
                self.supreme_ms -= diff;
            }
        }
        // Shadow Volley (self-centred nova) — far faster once Supreme.
        if self.shadow_volley_ms <= diff {
            if ctx.cast(me, SPELL_SHADOW_VOLLEY) {
                self.shadow_volley_ms = if self.berserk {
                    urand(1000, 3000)
                } else {
                    urand(5000, 30_000)
                };
            }
        } else {
            self.shadow_volley_ms -= diff;
        }
        // Cleave (the tank).
        if self.cleave_ms <= diff {
            if ctx.cast(victim, SPELL_CLEAVE) {
                self.cleave_ms = urand(8000, 12_000);
            }
        } else {
            self.cleave_ms -= diff;
        }
        // Thunder Clap (self-centred).
        if self.thunderclap_ms <= diff {
            if ctx.cast(me, SPELL_THUNDERCLAP) {
                self.thunderclap_ms = urand(10_000, 14_000);
            }
        } else {
            self.thunderclap_ms -= diff;
        }
        // Void Bolt (the tank).
        if self.voidbolt_ms <= diff {
            if ctx.cast(victim, SPELL_VOIDBOLT) {
                self.voidbolt_ms = urand(15_000, 28_000);
            }
        } else {
            self.voidbolt_ms -= diff;
        }
        // Mark of Kazzak — a random mana-bearing attacker (the burn + detonation is the aura script).
        if self.mark_ms <= diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_MARK_OF_KAZZAK)
            {
                self.mark_ms = 20_000;
            }
        } else {
            self.mark_ms -= diff;
        }
        // Twisted Reflection — a random attacker (the reflect is the aura script). upstream
        // narrows to players; our random_attacker is threat-list-wide (no LOS/type filter).
        if self.twisted_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_TWISTED_REFLECTION)
            {
                self.twisted_ms = 15_000;
            }
        } else {
            self.twisted_ms -= diff;
        }
    }
}

/// Mark of Kazzak's detonation spell (school damage to the marked target's vicinity at empty
/// mana). upstream: `21058`.
const SPELL_MARK_DETONATION: u32 = 21_058;
/// Twisted Reflection's reflected heal, landed on the struck target. upstream: `21064`.
const SPELL_TWISTED_HEAL: u32 = 21_064;

/// upstream: `MarkOfLordKazzak` (`AuraScript` on 21056) — the engine drains mana each tick;
/// once the holder bottoms out, the mark detonates and clears itself.
pub struct MarkOfLordKazzak;

impl AuraScript for MarkOfLordKazzak {
    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // ctx.me is the aura holder (a mana-bearing player).
        if ctx.is_mana_user() && ctx.power() == 0 {
            // upstream: `aura->GetTarget()->CastSpell(nullptr, 21058, TRIGGERED_OLD_TRIGGERED)`.
            ctx.cast_triggered_untargeted(SPELL_MARK_DETONATION);
            ctx.remove_aura(SPELL_MARK_OF_KAZZAK);
        }
    }
}

/// upstream: `TwistedReflection` (`AuraScript` on 21063) — procs when the marked target takes
/// damage and reflects it as a heal cast on that same target (`triggerTarget = victim`).
pub struct TwistedReflection;

impl AuraScript for TwistedReflection {
    fn on_proc(&self, ctx: &mut ScriptCtx<'_>, _other: ObjectGuid, _info: ProcInfo) -> bool {
        // ctx.me is the aura holder = the proc's victim (the struck target); heal it.
        // upstream: `procData.triggerTarget = procData.victim` — the struck holder — so
        // `TriggerProccedSpell` casts `CastSpell(holder, 21064, …)` at the holder itself.
        ctx.cast_triggered_at_self(SPELL_TWISTED_HEAL);
        // upstream: `return SPELL_AURA_PROC_OK;`
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{KazzakAi, SPELL_CAPTURESOUL};
    use world_core::scripts::CreatureScript;
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// Capture Soul at the pull is `DoCastSpellIfCan(m_creature, …, CAST_TRIGGERED)`: the cast
    /// NAMES Kazzak, so `CheckCast` runs its unit block at him and an exclude-caster template is
    /// refused there instead of being taken for a selfTargeting cast that lands. (The real 21053 is
    /// not exclude-caster; the flag makes the naming observable.)
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/boss_kazzak.cpp`
    /// `boss_kazzakAI::Aggro` (:85) → `classic/src/game/Spells/Spell.cpp` `Spell::CheckCast`
    /// (:4902-4908)
    #[tokio::test]
    async fn capture_soul_names_kazzak_himself() {
        // Arrange
        let mut soul = SpellTemplate::test_zeroed();
        soul.id = SPELL_CAPTURESOUL;
        soul.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        soul.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        soul.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        soul.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new().with_spells([soul]);
        let player = map.spawn_player();
        let kazzak = map.spawn_creature(12_397, |_| {});

        // Act
        KazzakAi::default().aggro(&mut map.ctx(kazzak), player);

        // Assert
        assert!(
            map.aura_casters(kazzak, SPELL_CAPTURESOUL).is_empty(),
            "CastSpell(m_creature) of an exclude-caster spell is refused BAD_TARGETS"
        );
    }
}
