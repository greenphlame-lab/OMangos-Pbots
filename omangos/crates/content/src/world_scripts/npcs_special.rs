//! Cross-zone special NPCs from the C++ `scripts/world/npcs_special.cpp` tree: the Stave-of-the-
//! Ancients enforcer (the Cleaner), the paladin Redemption targets, the Void Zone ground hazard,
//! the Engineering Advanced Target Dummy, the off-limits-area Guardian, and the Harvest Silithid Egg
//! spell.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`.

use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, SpellScript};
use world_core::world::ScriptCtx;

// ───────────────────────────── npc_the_cleaner ─────────────────────────────

/// The damage-immunity aura it spawns under, and its aggro bark. upstream: `SPELL_IMMUNITY` /
/// `SAY_CLEANER_AGGRO`.
const SPELL_CLEANER_IMMUNITY: u32 = 29230;
const SAY_CLEANER_AGGRO: i32 = -1_001_253;
/// upstream: `m_uiDespawnTimer`'s 3 s grace before it cleans up.
const CLEANER_DESPAWN_MS: u32 = 3000;

/// upstream: `npc_the_cleanerAI` — the enforcer summoned when a non-hunter engages one of the
/// Stave of the Ancients demons; it is damage-immune, beats down everyone on its threat list, and
/// despawns once that list empties (or it evades).
#[derive(Default)]
pub struct TheCleanerAi {
    /// Grace before it checks whether its work is done. upstream: `m_uiDespawnTimer`.
    despawn_timer: u32,
}

impl CreatureScript for TheCleanerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_IMMUNITY, CAST_TRIGGERED)`.
        ctx.cast_triggered_at_self(SPELL_CLEANER_IMMUNITY);
        self.despawn_timer = CLEANER_DESPAWN_MS;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_CLEANER_AGGRO, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.despawn();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: once the grace elapses, despawn the moment nothing is left to fight.
        if self.despawn_timer <= diff {
            if ctx.victim().is_none() {
                ctx.despawn();
            }
        } else {
            self.despawn_timer -= diff;
        }
    }
}

// ───────────────────────────── npc_redemption_target ─────────────────────────────

/// The "I'm healed!" line. upstream: `SAY_HEAL_HENZE_NARM_FAULK` broadcast text.
const SAY_HEAL_HENZE_NARM_FAULK: u32 = 2283;
/// The revive trigger and the self-heal it casts. upstream: `SPELL_SYMBOL_OF_LIFE` /
/// `SPELL_QUEST_SELF_HEALING`.
const SPELL_SYMBOL_OF_LIFE: u32 = 8593;
const SPELL_QUEST_SELF_HEALING: u32 = 25155;
/// The two vanilla Redemption targets. upstream: `NPC_HENZE_FAULK` / `NPC_NARM_FAULK`.
/// (The furbolg-shaman / blood-knight variants are TBC-only and never spawn on a vanilla realm.)
const NPC_HENZE_FAULK: u32 = 6172;
const NPC_NARM_FAULK: u32 = 6177;
/// `EMOTE_ONESHOT_KNEEL`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_KNEEL: u32 = 16;
/// `UNIT_STAND_STATE_DEAD` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: Unit.h.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// upstream: `2 * MINUTE * IN_MILLISECONDS` before he lies back down.
const REVIVE_EVADE_MS: u32 = 120_000;

/// upstream: `npc_redemption_targetAI` — a fallen soldier who lies dead until a paladin casts
/// Symbol of Life (the Redemption quest), then revives, faces the caster, becomes a questgiver,
/// kneels, and lies back down after two minutes.
#[derive(Default)]
pub struct RedemptionTargetAi {
    /// Counts down to lying back down (0 = already dead/idle). upstream: `m_uiEvadeTimer`.
    evade_timer: u32,
    /// Counts down to facing the rescuer. upstream: `m_OrientationTimer`.
    orient_timer: u32,
    /// Counts down to the thank-you line + questgiver flag. upstream: `m_TextTimer`.
    text_timer: u32,
    /// Counts down to the kneel emote. upstream: `m_EmoteTimer`.
    emote_timer: u32,
    /// The rescuer the revive sequence faces and thanks. upstream: `m_playerGuid`.
    player: Option<ObjectGuid>,
}

impl RedemptionTargetAi {
    /// upstream: `DoReviveSelf` — stand up and arm the post-revive sequence (ignored if already up).
    fn do_revive_self(&mut self, ctx: &mut ScriptCtx<'_>, healer: ObjectGuid) {
        if self.evade_timer != 0 {
            return;
        }
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_QUEST_SELF_HEALING)`.
        let me = ctx.me();
        ctx.cast_with_flags(Some(me), SPELL_QUEST_SELF_HEALING, 0);
        ctx.set_stand_state(STAND_STATE_STAND);
        self.evade_timer = REVIVE_EVADE_MS;
        self.player = Some(healer);
        self.orient_timer = 3000;
        self.text_timer = 4000;
        self.emote_timer = 7000;
    }

    /// Whether this target is one of the two vanilla Faulk brothers.
    fn is_faulk(ctx: &ScriptCtx<'_>) -> bool {
        let entry = ctx.me().entry();
        entry == NPC_HENZE_FAULK || entry == NPC_NARM_FAULK
    }
}

impl CreatureScript for RedemptionTargetAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — clears the sequence and lies dead again. The dead stand state gives the
        // lying-dead pose; the cosmetic `UNIT_DYNFLAG_DEAD` greyed-corpse bit has no setter yet.
        self.evade_timer = 0;
        self.orient_timer = 0;
        self.text_timer = 0;
        self.emote_timer = 0;
        self.player = None;
        ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
        ctx.set_stand_state(STAND_STATE_DEAD);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: the Symbol of Life script effect calling DoReviveSelf(caster).
        if spell == SPELL_SYMBOL_OF_LIFE {
            self.do_revive_self(ctx, caster);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the staggered post-revive beats, then the lie-back-down.
        if self.orient_timer != 0 {
            if self.orient_timer <= diff {
                self.orient_timer = 0;
                if let Some(player) = self.player {
                    ctx.face_object(player);
                }
            } else {
                self.orient_timer -= diff;
            }
        }
        if self.text_timer != 0 {
            if self.text_timer <= diff {
                self.text_timer = 0;
                if Self::is_faulk(ctx) {
                    ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                    if let Some(player) = self.player {
                        ctx.broadcast_text(SAY_HEAL_HENZE_NARM_FAULK, Some(player));
                    }
                }
            } else {
                self.text_timer -= diff;
            }
        }
        if self.emote_timer != 0 {
            if self.emote_timer <= diff {
                self.emote_timer = 0;
                if Self::is_faulk(ctx) {
                    ctx.emote(EMOTE_ONESHOT_KNEEL);
                }
            } else {
                self.emote_timer -= diff;
            }
        }
        if self.evade_timer != 0 {
            if self.evade_timer <= diff {
                self.evade_timer = 0;
                ctx.enter_evade();
            } else {
                self.evade_timer -= diff;
            }
        }
    }
}

// ───────────────────────────── npc_aoe_damage_trigger ─────────────────────────────

/// The passive aura the trigger pulses, and the interval it re-checks. upstream:
/// `SPELL_CONSUMPTION_NPC_16697` / the `GetTimer()` 2.5 s cadence.
const SPELL_CONSUMPTION: u32 = 28_874;
const CONSUMPTION_INTERVAL_MS: u32 = 2500;

/// upstream: `npc_aoe_damage_triggerAI` — a passive ground-zone trigger (Naxxramas' Void Zone,
/// entry 16697) that re-applies its damaging Consumption aura on a fixed cadence, casting it only
/// while it is not already present so the aura's own period (not the cadence) governs the ticks.
pub struct AoeDamageTriggerAi {
    /// Counts down to the next aura-presence re-check. upstream: the `AddCustomAction(1, …)` timer.
    cast_timer: u32,
}

impl Default for AoeDamageTriggerAi {
    fn default() -> Self {
        AoeDamageTriggerAi {
            cast_timer: CONSUMPTION_INTERVAL_MS,
        }
    }
}

impl CreatureScript for AoeDamageTriggerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's `SetReactState(REACT_PASSIVE)` — it never attacks; it only
        // pulses its ground aura. (`Reset` itself is a no-op upstream; the passive state is set once
        // at spawn, and reset fires on spawn here.)
        ctx.set_react_state(REACT_PASSIVE);
        self.cast_timer = CONSUMPTION_INTERVAL_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: `CastConsumption` with `CAST_AURA_NOT_PRESENT` — re-apply only when the aura has
        // lapsed, then re-arm the check. The aura's own duration drives the damage ticks.
        if self.cast_timer <= diff {
            if !ctx.has_aura(SPELL_CONSUMPTION) {
                // upstream: `DoCastSpellIfCan(m_creature, m_uiAuraPassive, …)`.
                ctx.cast_triggered_at_self(SPELL_CONSUMPTION);
            }
            self.cast_timer = CONSUMPTION_INTERVAL_MS;
        } else {
            self.cast_timer -= diff;
        }
    }
}

// ───────────────────────────── npc_advanced_target_dummy ─────────────────────────────

/// The Suicide effect it self-casts when its timer expires, the cosmetic spawn-puff it casts on
/// creation, and the 15 s lifetime. upstream: `SUICIDE` / `TARGET_DUMMY_SPAWN_EFFECT` / the
/// `m_dieTimer(15000)` initializer.
const SPELL_SUICIDE: u32 = 7;
const SPELL_TARGET_DUMMY_SPAWN_EFFECT: u32 = 4507;
const TARGET_DUMMY_LIFETIME_MS: u32 = 15_000;

/// upstream: `npc_advanced_target_dummyAI` — the Engineering "Advanced Target Dummy" (entry 2674):
/// a passive practice target that puffs into existence, soaks hits for 15 seconds, then kills itself.
pub struct AdvancedTargetDummyAi {
    /// Counts down to the self-Suicide. upstream: `m_dieTimer`.
    die_timer: u32,
    /// Whether the one-shot spawn puff has been cast yet (upstream: cast in the constructor; here it
    /// fires on the first `reset`, which the engine calls at spawn).
    spawned: bool,
}

impl Default for AdvancedTargetDummyAi {
    fn default() -> Self {
        AdvancedTargetDummyAi {
            die_timer: TARGET_DUMMY_LIFETIME_MS,
            spawned: false,
        }
    }
}

impl CreatureScript for AdvancedTargetDummyAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor casts the spawn puff once and sets REACT_PASSIVE; `Reset` itself
        // is a no-op. Reset fires on spawn here, so guard the puff to the first call.
        ctx.set_react_state(REACT_PASSIVE);
        if !self.spawned {
            self.spawned = true;
            // upstream: `DoCastSpellIfCan(nullptr, TARGET_DUMMY_SPAWN_EFFECT)`.
            ctx.cast_with_flags(None, SPELL_TARGET_DUMMY_SPAWN_EFFECT, 0);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: `UpdateAI` — when the lifetime elapses, cast Suicide on itself (which kills it).
        if self.die_timer != 0 {
            if self.die_timer <= diff {
                self.die_timer = 0;
                // upstream: `DoCastSpellIfCan(m_creature, SUICIDE)`.
                let me = ctx.me();
                ctx.cast_with_flags(Some(me), SPELL_SUICIDE, 0);
            } else {
                self.die_timer -= diff;
            }
        }
    }
}

/// upstream: `SharedDefines.h` `REACT_PASSIVE` — never initiates combat.
const REACT_PASSIVE: u8 = 0;

// ───────────────────────────── npc_guardian ─────────────────────────────

/// The instant-kill it casts each swing, and its aggro bark. upstream: `GuardianOfB`
/// (`SPELL_DEATHTOUCH` / `SAY_AGGRO`).
const SPELL_DEATHTOUCH: u32 = 5;
const SAY_GUARDIAN_AGGRO: u32 = 2077;

/// upstream: `npc_guardianAI` — a generic enforcer (the Guardian of Blizzard, entry 5764) used to
/// fence players out of off-limits areas: instead of swinging, on each ready melee beat it casts
/// Death Touch (a flat instant kill) on its current victim, then consumes the swing.
pub struct NpcGuardianAi;

impl CreatureScript for NpcGuardianAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: `DoBroadcastText(SAY_AGGRO, m_creature, who)`.
        ctx.broadcast_text(SAY_GUARDIAN_AGGRO, Some(who));
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // upstream: with a victim, on each ready swing cast Death Touch then reset the swing timer —
        // the engine's hostile-target selection stands in for `SelectHostileTarget`.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if ctx.is_attack_ready() {
            ctx.cast_triggered(victim, SPELL_DEATHTOUCH);
            ctx.reset_attack_timer();
        }
    }
}

// ───────────────────────────── spell_harvest_silithid_egg ─────────────────────────────

/// Harvest Silithid Egg (5166): a gather cast whose two scripted effects fire on a chance — the
/// hatch on effect 1 at 75 %, and the rare second result on effect 2 at 1 %.
///
/// upstream: `npcs_special.cpp` `HarvestSilithidEgg::OnInit`
/// (`SetEffectChance(75, EFFECT_INDEX_1)` / `SetEffectChance(1, EFFECT_INDEX_2)`).
pub struct HarvestSilithidEgg;

impl HarvestSilithidEgg {
    /// The per-effect trigger chance: effect 1 → 75 %, effect 2 → 1 %, every other effect always-on.
    /// upstream: the two `SetEffectChance` calls in `OnInit`.
    fn chance_for(eff_index: usize) -> Option<u8> {
        match eff_index {
            1 => Some(75),
            2 => Some(1),
            _ => None,
        }
    }
}

impl SpellScript for HarvestSilithidEgg {
    fn effect_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        eff_index: usize,
    ) -> Option<u8> {
        Self::chance_for(eff_index)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AdvancedTargetDummyAi, AoeDamageTriggerAi, CONSUMPTION_INTERVAL_MS, HarvestSilithidEgg,
        TARGET_DUMMY_LIFETIME_MS,
    };

    #[test]
    fn harvest_silithid_egg_sets_its_two_effect_chances() {
        // upstream: `SetEffectChance(75, EFFECT_INDEX_1)` / `SetEffectChance(1, EFFECT_INDEX_2)`;
        // every other effect index stays always-on (`None`).
        assert_eq!(HarvestSilithidEgg::chance_for(1), Some(75));
        assert_eq!(HarvestSilithidEgg::chance_for(2), Some(1));
        assert_eq!(HarvestSilithidEgg::chance_for(0), None);
    }

    #[test]
    fn target_dummy_starts_with_its_fifteen_second_lifetime_unfired() {
        // upstream: `m_dieTimer(15000)` and the spawn puff cast once on creation.
        let dummy = AdvancedTargetDummyAi::default();

        assert_eq!(dummy.die_timer, TARGET_DUMMY_LIFETIME_MS);
        assert!(!dummy.spawned);
    }

    #[test]
    fn void_zone_starts_armed_for_its_first_consumption_check() {
        // upstream: the `AddCustomAction(1, GetTimer())` 2.5 s cadence.
        let zone = AoeDamageTriggerAi::default();

        assert_eq!(zone.cast_timer, CONSUMPTION_INTERVAL_MS);
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{AdvancedTargetDummyAi, SPELL_SUICIDE};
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

    /// The Advanced Target Dummy expires with `DoCastSpellIfCan(m_creature, SUICIDE)`: the cast NAMES
    /// the dummy, so an exclude-caster template is refused at it.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`
    /// `npc_advanced_target_dummyAI::UpdateAI` (:1134)
    #[tokio::test]
    async fn the_dummys_suicide_names_the_dummy() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_SUICIDE, true)]);
        let dummy = map.spawn_creature(2_674, |_| {});
        let mut ai = AdvancedTargetDummyAi {
            die_timer: 1,
            spawned: true,
        };

        // Act
        ai.update(&mut map.ctx(dummy), 1);

        // Assert
        assert!(map.aura_casters(dummy, SPELL_SUICIDE).is_empty());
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

    /// A redeemed corpse's self-heal and the Advanced Target Dummy's spawn puff and Suicide are
    /// untriggered casts.
    /// upstream: `npcs_special.cpp` `npc_redemption_targetAI::DoReviveSelf`
    /// (`DoCastSpellIfCan(m_creature, SPELL_QUEST_SELF_HEALING)`), `npc_advanced_target_dummyAI`
    /// (`DoCastSpellIfCan(nullptr, TARGET_DUMMY_SPAWN_EFFECT)`, `DoCastSpellIfCan(m_creature,
    /// SUICIDE)`)
    #[tokio::test]
    async fn npcs_special_casts_are_untriggered() {
        let mut map = ScriptHarness::new().with_spells([
            self_aura(SPELL_QUEST_SELF_HEALING),
            self_aura(SPELL_TARGET_DUMMY_SPAWN_EFFECT),
            self_aura(SPELL_SUICIDE),
        ]);
        let player = map.spawn_player();
        let corpse = map.spawn_creature(6_172, |_| {});
        let dummy = map.spawn_creature(2_674, |_| {});
        let _ = map.sent_opcodes(player);

        RedemptionTargetAi::default().do_revive_self(&mut map.ctx(corpse), player);
        assert!(announced(&mut map, player), "the self-heal");

        AdvancedTargetDummyAi::default().reset(&mut map.ctx(dummy));
        assert!(announced(&mut map, player), "the spawn puff");

        AdvancedTargetDummyAi {
            die_timer: 1,
            spawned: true,
        }
        .update(&mut map.ctx(dummy), 1);
        assert!(announced(&mut map, player), "the Suicide");
    }
}
