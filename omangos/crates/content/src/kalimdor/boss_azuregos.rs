//! Azuregos — the blue-dragon world boss of Azshara. A timer-driven frost rotation: Mana Storm
//! (nearest target), Chill, Frost Breath, an Arcane Vacuum teleport, Reflect Magic, and Cleave.
//! Out of combat he offers gossip; aggro removes the gossip flag and raises the Mark of Frost aura
//! (which stuns marked players who resurrect), and each kill brands the victim with Mark of Frost.
//!
//! Raid-unverifiable (no solo session reaches a world-dragon raid boss), so the rotation is ported
//! literally from the C++ rather than reasoned from the fight. Deviation: Mana Storm's "nearest
//! attacking target" is approximated by a random threat-list attacker (the engine has no nearest-
//! hostile selector); the Mark-of-Frost sub-mechanics are the spells' own data-driven effects.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/boss_azuregos.cpp` [`boss_azuregosAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// upstream: `SAY_TELEPORT`.
const SAY_TELEPORT: i32 = -1_000_100;

/// upstream: the `SPELL_*` ids.
const SPELL_ARCANE_VACUUM: u32 = 21_147;
const SPELL_MARK_OF_FROST_PLAYER: u32 = 23_182;
const SPELL_MARK_OF_FROST_AURA: u32 = 23_184;
const SPELL_MANA_STORM: u32 = 21_097;
const SPELL_CHILL: u32 = 21_098;
const SPELL_FROST_BREATH: u32 = 21_099;
const SPELL_REFLECT: u32 = 22_067;
const SPELL_CLEAVE: u32 = 19_983;

/// `UNIT_NPC_FLAGS` gossip bit (offered out of combat). upstream: `UNIT_NPC_FLAG_GOSSIP`.
const NPC_FLAG_GOSSIP: u32 = 0x1;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// upstream: `boss_azuregosAI` — the frost rotation engine. Each timer fires its spell while a
/// victim is held, then re-arms on its own random window.
// Every field is a cooldown countdown; the uniform `_ms` suffix is intentional.
#[expect(clippy::struct_field_names)]
#[derive(Default)]
pub struct AzuregosAi {
    /// upstream: the `AddCombatAction` timers.
    manastorm_ms: u32,
    chill_ms: u32,
    frostbreath_ms: u32,
    teleport_ms: u32,
    reflect_ms: u32,
    cleave_ms: u32,
}

impl CreatureScript for AzuregosAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the initial AddCombatAction windows.
        self.manastorm_ms = urand(5_000, 17_000);
        self.chill_ms = urand(10_000, 30_000);
        self.frostbreath_ms = urand(2_000, 8_000);
        self.teleport_ms = 30_000;
        self.reflect_ms = urand(15_000, 30_000);
        self.cleave_ms = 7_000;
        // Out of combat he offers gossip again (restored on an evade-reset). upstream: EnterEvadeMode.
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // The Mark of Frost aura stuns marked players who resurrect; gossip closes for the fight.
        let me = ctx.me();
        ctx.cast(me, SPELL_MARK_OF_FROST_AURA);
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        // upstream: KilledUnit marks slain players (only players) with Mark of Frost.
        // upstream: `victim->CastSpell(victim, SPELL_MARK_OF_FROST_PLAYER, …, nullptr, nullptr,
        // m_creature->GetObjectGuid())` — the raider brands himself on Azuregos's behalf.
        if ctx.unit_entry(victim) == 0 {
            let me = ctx.me();
            ctx.creature_cast_triggered_for_at_self(victim, SPELL_MARK_OF_FROST_PLAYER, me);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();

        // Mana Storm — the nearest attacker (approximated by a random one).
        if self.manastorm_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_MANA_STORM)
            {
                self.manastorm_ms = urand(18_000, 35_000);
            }
        } else {
            self.manastorm_ms -= diff;
        }

        // Chill (self-centred frost nova).
        if self.chill_ms <= diff {
            if ctx.cast(me, SPELL_CHILL) {
                self.chill_ms = urand(13_000, 25_000);
            }
        } else {
            self.chill_ms -= diff;
        }

        // Frost Breath (frontal cone).
        if self.frostbreath_ms <= diff {
            if ctx.cast(me, SPELL_FROST_BREATH) {
                self.frostbreath_ms = urand(10_000, 25_000);
            }
        } else {
            self.frostbreath_ms -= diff;
        }

        // Arcane Vacuum — pulls the raid in, then teleports.
        if self.teleport_ms <= diff {
            if ctx.cast(me, SPELL_ARCANE_VACUUM) {
                ctx.script_text(SAY_TELEPORT, None);
                self.teleport_ms = urand(20_000, 30_000);
            }
        } else {
            self.teleport_ms -= diff;
        }

        // Reflect Magic.
        if self.reflect_ms <= diff {
            if ctx.cast(me, SPELL_REFLECT) {
                self.reflect_ms = urand(20_000, 35_000);
            }
        } else {
            self.reflect_ms -= diff;
        }

        // Cleave (the tank).
        if self.cleave_ms <= diff {
            if ctx.cast(victim, SPELL_CLEAVE) {
                self.cleave_ms = 7_000;
            }
        } else {
            self.cleave_ms -= diff;
        }
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{AzuregosAi, SPELL_MARK_OF_FROST_PLAYER};
    use world_core::scripts::CreatureScript;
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

    /// A slain raider brands HIMSELF with Mark of Frost on Azuregos's behalf:
    /// `victim->CastSpell(victim, …, m_creature->GetObjectGuid())` — the victim is the caster and the
    /// named target, Azuregos only the original caster.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/boss_azuregos.cpp`
    /// `boss_azuregosAI::KilledUnit` (:74)
    #[tokio::test]
    async fn a_slain_raider_marks_himself_for_azuregos() {
        // Arrange
        let mut map =
            ScriptHarness::new().with_spells([self_aura(SPELL_MARK_OF_FROST_PLAYER, false)]);
        let raider = map.spawn_player();
        let azuregos = map.spawn_creature(6_109, |_| {});
        let _ = map.spell_go_targets(raider, SPELL_MARK_OF_FROST_PLAYER);

        // Act
        AzuregosAi::default().killed_unit(&mut map.ctx(azuregos), raider);

        // Assert
        assert_eq!(
            map.spell_go_targets(raider, SPELL_MARK_OF_FROST_PLAYER),
            vec![(raider.raw(), 0x0002, Some(raider.raw()))],
            "the raider casts it, naming himself"
        );
    }
}
