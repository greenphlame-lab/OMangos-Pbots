//! Battleground helper-creature AI.
//!
//! The spirit guide's mass resurrection runs through its own Spirit Heal channel, which this AI
//! keeps up: the channel's periodic trigger fires Spirit Heal every 30 s, whose effect (in
//! `world_core`, `SPELL_EFFECT_SPIRIT_HEAL`) raises the ghosts around the guide still Waiting to
//! Resurrect. Talking to the guide, or `CMSG_AREA_SPIRIT_HEALER_QUEUE` (which the engine routes to
//! this AI's gossip hello), queues the ghost by casting Waiting to Resurrect; the repop of the
//! waiting ghosts when a guide's corpse is removed lives in the battleground framework. This AI
//! also answers an assaulted graveyard.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp`
//! (`npc_spirit_guide`).

use shared::ObjectGuid;
use world_core::scripts::{AI_EVENT_CUSTOM_A, CreatureScript};
use world_core::world::ScriptCtx;

/// upstream: `BattleGround.h` `SPELL_WAITING_TO_RESURRECT` — the aura that queues a ghost for the
/// guide's next Spirit Heal ("players who cancel this aura don't want a resurrection").
const SPELL_WAITING_TO_RESURRECT: u32 = 2_584;

/// upstream: `battlegrounds.cpp` `SPELL_SPIRIT_HEAL_CHANNEL` — the visual the spirit guide channels
/// on itself the whole time it is up.
const SPELL_SPIRIT_HEAL_CHANNEL: u32 = 22_011;

/// upstream: `BattleGround.h` `SPELL_GRAVEYARD_TELEPORT` — sends the ghosts around the guide to
/// the next graveyard their team still holds.
const SPELL_GRAVEYARD_TELEPORT: u32 = 24_237;

/// The battleground spirit guide. It keeps the Spirit Heal channel running — the channel's Spirit
/// Heal is what resurrects the ghosts queued around it — and when the battleground tells it its
/// graveyard was assaulted it drops the channel and teleports the ghosts around it away.
///
/// upstream: `battlegrounds.cpp` `npc_spirit_guideAI`.
pub struct SpiritGuideAi;

impl CreatureScript for SpiritGuideAi {
    /// Talking to the guide (or `CMSG_AREA_SPIRIT_HEALER_QUEUE`, which the engine routes here)
    /// queues the ghost for its next Spirit Heal — the ghost casts Waiting to Resurrect on itself —
    /// and no menu is shown.
    ///
    /// upstream: `battlegrounds.cpp` `GossipHello_npc_spirit_guide` —
    /// `pPlayer->CastSpell(pPlayer, SPELL_WAITING_TO_RESURRECT, TRIGGERED_OLD_TRIGGERED); return true;`
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        ctx.creature_cast_triggered_at_self(player, SPELL_WAITING_TO_RESURRECT);
        true
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // Re-channel whenever the previous channel has lapsed, exactly like the C++ UpdateAI's
        // `if (!GetCurrentSpell(CURRENT_CHANNELED_SPELL)) CastSpell(...)`.
        if !ctx.is_channeling() {
            let me = ctx.me();
            ctx.cast(me, SPELL_SPIRIT_HEAL_CHANNEL);
        }
    }

    /// upstream: `npc_spirit_guideAI::ReceiveAIEvent` — on `AI_EVENT_CUSTOM_A` (sent by
    /// `BattleGroundAV::ProcessPlayerAssaultsPoint`), `InterruptSpell(CURRENT_CHANNELED_SPELL)`
    /// then `CastSpell(nullptr, SPELL_GRAVEYARD_TELEPORT, TRIGGERED_OLD_TRIGGERED)`.
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event != AI_EVENT_CUSTOM_A {
            return;
        }
        ctx.interrupt_non_melee_spells();
        ctx.cast_triggered_untargeted(SPELL_GRAVEYARD_TELEPORT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use world_core::spells::{SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate};
    use world_core::world::testkit::ScriptHarness;

    /// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE` / `TARGET_UNIT_CASTER`.
    const EFFECT_APPLY_AURA: i32 = 6;
    const AURA_MOD_RESISTANCE: u32 = 22;
    const TARGET_CASTER: u32 = 1;

    /// A self-targeted marker aura standing in for `id`, so a landed cast shows on the guide.
    fn marker(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.implicit_target_a = [TARGET_CASTER, 0, 0];
        spell.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// Talking to a battleground spirit guide queues the player for resurrection (Waiting to
    /// Resurrect on the player, cast by the player) and shows no gossip menu.
    ///
    /// upstream: `battlegrounds.cpp` `GossipHello_npc_spirit_guide` (:99-103)
    #[tokio::test]
    async fn talking_to_the_spirit_guide_queues_the_ghost_and_shows_no_menu() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(30, 1)
            .with_spells([marker(SPELL_WAITING_TO_RESURRECT)]);
        let ghost = map.spawn_player();
        let guide = map.spawn_scripted(13_116, Box::new(SpiritGuideAi), |_| {});

        // Act
        let mut handled = false;
        map.dispatch(guide, |script, ctx| {
            handled = script.on_gossip_hello(ctx, ghost);
        });

        // Assert
        assert!(handled, "the hello is fully handled: no menu");
        assert_eq!(
            map.aura_casters(ghost, SPELL_WAITING_TO_RESURRECT),
            vec![ghost],
            "the ghost casts Waiting to Resurrect (2584) on itself"
        );
    }

    /// An assaulted graveyard's guide casts Graveyard Teleport when the battleground signals it,
    /// and ignores any other AI event.
    ///
    /// upstream: `battlegrounds.cpp` `npc_spirit_guideAI::ReceiveAIEvent` (:68-75).
    #[tokio::test]
    async fn the_spirit_guide_teleports_its_ghosts_when_its_graveyard_is_assaulted() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(30, 1)
            .with_spells([marker(SPELL_GRAVEYARD_TELEPORT)]);
        let guide = map.spawn_scripted(13_116, Box::new(SpiritGuideAi), |_| {});

        // Act: an unrelated event first, then the assault signal.
        map.dispatch(guide, |script, ctx| script.on_notify(ctx, guide, 7));
        let before = map.aura_casters(guide, SPELL_GRAVEYARD_TELEPORT);
        map.dispatch(guide, |script, ctx| {
            script.on_notify(ctx, guide, AI_EVENT_CUSTOM_A);
        });

        // Assert
        assert!(before.is_empty(), "only AI_EVENT_CUSTOM_A is answered");
        assert_eq!(
            map.aura_casters(guide, SPELL_GRAVEYARD_TELEPORT),
            vec![guide],
            "the guide casts Graveyard Teleport (24237) on the assault signal"
        );
    }

    /// Talking to the guide queues the player: they cast Waiting to Resurrect on themselves, and
    /// the script takes the gossip (no menu opens).
    ///
    /// upstream: `battlegrounds.cpp` `GossipHello_npc_spirit_guide` (:99-103).
    #[tokio::test]
    async fn talking_to_the_spirit_guide_queues_the_player_for_resurrection() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_map_id(30, 1)
            .with_spells([marker(SPELL_WAITING_TO_RESURRECT)]);
        let guide = map.spawn_scripted(13_116, Box::new(SpiritGuideAi), |_| {});
        let ghost = map.spawn_player();

        // Act
        let mut handled = false;
        map.dispatch(guide, |script, ctx| {
            handled = script.on_gossip_hello(ctx, ghost);
        });

        // Assert
        assert!(handled, "the guide opens no gossip menu");
        assert_eq!(
            map.aura_casters(ghost, SPELL_WAITING_TO_RESURRECT),
            vec![ghost],
            "the player casts Waiting to Resurrect (2584) on themselves"
        );
    }
}
