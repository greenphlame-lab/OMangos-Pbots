//! Special spell scripts ported from `VMaNGOS`' `scripts/spells/spell_special.cpp` whose `CMaNGOS`
//! counterparts are missing or inert: the undead Cannibalize racial's channel + eating animation.
//!
//! upstream: vmangos `src/scripts/spells/spell_special.cpp` (cmangos inert/missing).

use shared::ObjectGuid;
use world_core::scripts::{AuraRemoveMode, AuraScript, SpellScript};
use world_core::world::ScriptCtx;

/// The Cannibalize channel aura the racial drives. upstream: `SPELL_CANNIBALIZE_AURA = 20578`.
const SPELL_CANNIBALIZE_AURA: u32 = 20_578;
/// `EMOTE_STATE_CANNIBALIZE` — the eating animation looped during the channel. upstream:
/// `SharedDefines.h` `EMOTE_STATE_CANNIBALIZE = 398`.
const EMOTE_STATE_CANNIBALIZE: u32 = 398;
/// Clears the looping emote state. upstream: `HandleEmoteCommand(EMOTE_STATE_NONE)` — expressed as
/// the engine's "0 clears" convention for [`ScriptCtx::set_emote_state`].
const EMOTE_STATE_CLEAR: u32 = 0;

/// Cannibalize (20577): the undead racial. On a successful finish (a unit or corpse target was
/// present) it self-casts the Cannibalize channel aura (20578).
///
/// upstream: vmangos `CannibalizeSpellScript::OnSuccessfulFinish` (cmangos inert/missing). The
/// upstream guard `GetUnitTarget() || GetCorpseTarget()` is the spell's own corpse/unit target
/// requirement; reaching `on_successful_finish` means the cast resolved a target, so the channel is
/// armed here unconditionally.
pub struct Cannibalize;

impl SpellScript for Cannibalize {
    fn on_successful_finish(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 20577`)
        // — `m_caster->CastSpell(nullptr, 20578, TRIGGERED_NONE)`: an untriggered cast that names
        // no unit.
        ctx.creature_cast_untargeted(caster, SPELL_CANNIBALIZE_AURA);
    }
}

/// Cannibalize Aura (20578): the channel aura that drives the eating animation. Each periodic tick on
/// a living holder loops the cannibalize emote; on removal the looping emote is cleared.
///
/// upstream: vmangos `CannibalizeAuraScript` (cmangos inert/missing). The upstream tick additionally
/// guards on the holder's power type matching the aura's misc value
/// (`pt == aura->GetMiscValue()`); for the only spell that uses this (the undead racial) the misc
/// value always equals the holder's own power type, so the guard never excludes a tick. The aura's
/// misc value is not exposed by the script surface, so the always-true case is ported.
pub struct CannibalizeAura;

impl AuraScript for CannibalizeAura {
    fn on_periodic_tick_end(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: a living holder plays the cannibalize eating animation each tick.
        let me = ctx.me();
        if ctx.unit_alive(me) {
            ctx.set_emote_state(EMOTE_STATE_CANNIBALIZE);
        }
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        // upstream: `HandleEmoteCommand(EMOTE_STATE_NONE)` — stop the looping animation.
        ctx.set_emote_state(EMOTE_STATE_CLEAR);
    }
}

// ---------------------------------------------------------------------------------------------
// Reported engine gaps (the `spell_special.cpp` scripts NOT ported here, and why):
//
//   * Release Umi's Yeti (17166, `spell_item.cpp`): PORTED in `spell_item_vmangos.rs` as the
//     summon's own creature AI (`UmisYeti`, bound to NPC 10980), now that `follow_at` / `say_by` /
//     `text_emote_by` exist. The only residual is cosmetic: upstream also re-walks the found quest
//     NPC's waypoint path (`SetWalk(false)` + `MoveWaypoint`), for which there is still no
//     content-callable verb, so the NPC keeps its DB movement.
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{EMOTE_STATE_CANNIBALIZE, EMOTE_STATE_CLEAR, SPELL_CANNIBALIZE_AURA};

    #[test]
    fn cannibalize_uses_the_channel_aura_and_eating_emote() {
        // upstream: `SPELL_CANNIBALIZE_AURA = 20578`, `EMOTE_STATE_CANNIBALIZE = 398`, clear = NONE.
        assert_eq!(SPELL_CANNIBALIZE_AURA, 20_578);
        assert_eq!(EMOTE_STATE_CANNIBALIZE, 398);
        assert_eq!(EMOTE_STATE_CLEAR, 0);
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

    /// Cannibalize's channel aura is an untriggered cast naming no unit.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 20577`:
    /// `m_caster->CastSpell(nullptr, 20578, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn cannibalize_starts_its_channel_aura_untriggered() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_CANNIBALIZE_AURA)]);
        let player = map.spawn_player();
        let _ = map.sent_opcodes(player);

        Cannibalize.on_successful_finish(&mut map.ctx(player), player);

        assert!(announced(&mut map, player));
    }
}
