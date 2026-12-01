use crate::{Sel, Seq};
/// Shadow Priest behavior tree (Classic / Vanilla).
///
/// Priority: Shadowform → Fade → emergency self-heal → Vampiric Embrace →
///   SW:Pain → Mind Blast → Devouring Plague → Mind Flay → Psychic Scream (`AoE` panic)
use crate::{
    data::spells::vanilla::priest::{
        DEVOURING_PLAGUE, FADE, MIND_BLAST, MIND_FLAY, PSYCHIC_SCREAM, SHADOW_WORD_PAIN,
        SHADOWFORM, VAMPIRIC_EMBRACE,
    },
    engine::bt::{
        Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat},
        Op::{AtLeast, Below},
        Resource::{AttackerCount, SelfHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

use super::SW_PAIN_RANKS;

// All Devouring Plague ranks worth checking for re-application.
const DEVOURING_PLAGUE_RANKS: &[SpellId] = &[
    SpellId(2944),
    SpellId(19276),
    SpellId(19277),
    SpellId(19278),
    SpellId(19279),
    SpellId(19280),
];

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (priest-wide list).
        super::boost(),
        // Emergency self-heal. Flash Heal's `StancesNot` names Shadowform (live: spell 10916,
        // `stancesnot = 0x0800_0000`), and casting a heal does NOT drop the form — a player
        // cancels the buff first. So this branch leaves the form, then heals, and it sits AHEAD
        // of the Shadowform upkeep below: while the bot is still hurt the two would otherwise
        // alternate, re-shifting on one tick and being refused the heal on the next. Once the bot
        // is back above the threshold, the upkeep re-applies Shadowform on its own.
        Seq!(
            Cmp(SelfHealthPct, Below(30)),
            Sel!(Bt::self_missing(SHADOWFORM), Bt::CancelSelfAura(SHADOWFORM)),
            // Flash Heal, or below level 20 the heal the bot knows (`priest::FLASH_HEAL_CHAIN`).
            Bt::Sel(
                super::FLASH_HEAL_CHAIN
                    .iter()
                    .map(|&heal| CastOnSelf(heal))
                    .collect()
            ),
        ),
        // Always maintain Shadowform.
        Seq!(Bt::self_missing(SHADOWFORM), CastOnSelf(SHADOWFORM)),
        // Fade on aggro.
        Seq!(Cmp(AttackerCount, AtLeast(1)), CastOnSelf(FADE)),
        Seq!(
            InCombat,
            Sel!(
                // Keep Vampiric Embrace applied.
                Seq!(
                    Bt::target_missing(VAMPIRIC_EMBRACE),
                    CastOnTarget(VAMPIRIC_EMBRACE),
                ),
                // Shadow Word: Pain DoT upkeep.
                Seq!(
                    Bt::target_missing_any_rank(SW_PAIN_RANKS),
                    CastOnTarget(SHADOW_WORD_PAIN),
                ),
                // Instant nuke on CD.
                CastOnTarget(MIND_BLAST),
                // Devouring Plague (Undead racial).
                Seq!(
                    Bt::target_missing_any_rank(DEVOURING_PLAGUE_RANKS),
                    CastOnTarget(DEVOURING_PLAGUE),
                ),
                // Channel filler.
                CastOnTarget(MIND_FLAY),
                // AoE panic if multiple melee attackers.
                Seq!(Cmp(AttackerCount, AtLeast(2)), CastOnSelf(PSYCHIC_SCREAM)),
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::spells::vanilla::priest::FLASH_HEAL;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::make_test_ctx;
    use playerbot_world::{BotSpellInfo, MockEvent};

    /// `ShapeshiftForm` 28. Its mask bit is `1 << 27` = `0x0800_0000`, which is exactly the
    /// `stancesnot` Flash Heal rank 7 (10916) carries live.
    const FORM_SHADOW: u8 = 28;
    /// Flash Heal rank 7's live `stancesnot`.
    const SHADOWFORM_MASK: u32 = 0x0800_0000;

    /// Since `GetErrorAtShapeshiftedCast` landed, the server refuses Flash Heal in Shadowform —
    /// and casting a heal has never dropped the form, so the old "Emergency self-heal (drops
    /// form)" comment was simply wrong. Left alone, a shadow priest bot below 30% health would
    /// keep nuking and die. It has to leave the form the way a player does, by cancelling the
    /// buff.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetErrorAtShapeshiftedCast` (:389-433)
    #[test]
    fn a_shadow_priest_leaves_shadowform_to_emergency_heal() {
        // Arrange: shadow-formed, badly hurt, out of combat so only the emergency branch and the
        // Shadowform upkeep are live.
        let tree = build_tree::<playerbot_world::MockWorld>(ActiveFsm::Combat);
        let mut owned = make_test_ctx();
        owned.snap.self_.health = 20;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.in_combat = false;
        owned.snap.self_.shapeshift_form = FORM_SHADOW;
        owned.interface.with_state(|state| {
            state.global_auras.insert(SHADOWFORM.raw());
            state.spell_info.insert(
                FLASH_HEAL.raw(),
                BotSpellInfo {
                    id: FLASH_HEAL.raw(),
                    is_valid: true,
                    stances_not: SHADOWFORM_MASK,
                    ..BotSpellInfo::default()
                },
            );
        });

        // Act.
        let _ = tree.tick(&mut owned.ctx());

        // Assert: the form was cancelled, and the Shadowform upkeep did NOT re-apply it in the
        // same pass — the emergency branch sits ahead of it precisely so the two cannot alternate.
        let events = owned.interface.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, MockEvent::RemoveAura(spell) if *spell == SHADOWFORM)),
            "a hurt shadow priest cancels Shadowform; events were {events:?}"
        );
        assert!(
            !events.iter().any(
                |event| matches!(event, MockEvent::CastSpell { spell, .. } if *spell == SHADOWFORM)
            ),
            "it must not re-shift in the same pass; events were {events:?}"
        );
    }

    /// Out of the form, the heal itself goes out — the branch is not merely a form cancel.
    #[test]
    fn a_shadow_priest_out_of_form_casts_the_emergency_heal() {
        let tree = build_tree::<playerbot_world::MockWorld>(ActiveFsm::Combat);
        let mut owned = make_test_ctx();
        owned.snap.self_.health = 20;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.in_combat = false;
        owned.snap.self_.shapeshift_form = 0;
        owned.interface.with_state(|state| {
            state.spell_info.insert(
                FLASH_HEAL.raw(),
                BotSpellInfo {
                    id: FLASH_HEAL.raw(),
                    is_valid: true,
                    stances_not: SHADOWFORM_MASK,
                    ..BotSpellInfo::default()
                },
            );
        });

        let _ = tree.tick(&mut owned.ctx());

        let events = owned.interface.events();
        assert!(
            events.iter().any(
                |event| matches!(event, MockEvent::CastSpell { spell, .. } if *spell == FLASH_HEAL)
            ),
            "out of Shadowform the emergency heal is cast; events were {events:?}"
        );
    }
}
