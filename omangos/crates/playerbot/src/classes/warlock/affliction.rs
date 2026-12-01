use crate::{Sel, Seq};
/// Affliction Warlock behavior tree (Classic / Vanilla).
///
/// Priority: Demon Armor → Life Tap → Curse of Agony → Corruption → Immolate →
///   Drain Life (self sustain) → Shadow Bolt
use crate::{
    data::spells::vanilla::warlock::{
        CORRUPTION, DARK_PACT, DEMON_ARMOR, DRAIN_LIFE, IMMOLATE, LIFE_TAP, RAIN_OF_FIRE,
        SHADOW_BOLT,
    },
    engine::aura_helpers::{
        CORRUPTION_RANKS, CURSE_OF_AGONY_RANKS, DEMON_ARMOR_RANKS, IMMOLATE_RANKS,
    },
    engine::bt::{
        Bt::{self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, InCombat, Not},
        Op::{AtLeast, Below},
        Resource::{AoeClusterCount, SelfHealthPct, SelfManaPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

const CURSE_OF_AGONY: SpellId = SpellId(11713); // rank 6

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (warlock-wide list).
        super::boost(),
        // Positioning handled by the `position_ranged` behaviour.
        // Self buff.
        Seq!(
            Bt::self_missing_any_rank(DEMON_ARMOR_RANKS),
            CastOnSelf(DEMON_ARMOR)
        ),
        // Life tap for mana.
        Seq!(
            Cmp(SelfManaPct, Below(20)),
            Not(Box::new(Cmp(SelfHealthPct, Below(50)))),
            CastOnSelf(LIFE_TAP),
        ),
        // Dark Pact drains the pet instead of the warlock's own health — the low-mana answer when
        // Life Tap is refused (health already below half, or Life Tap on GCD). Affliction only, and
        // below Life Tap: the reference gives Life Tap the higher relevance (`ACTION_HIGH + 3` in
        // `WarlockStrategy`) than Dark Pact (`ACTION_HIGH + 2`), and hangs both off "low mana".
        // upstream: classic/src/modules/PlayerBots/playerbot/strategy/warlock/AfflictionWarlockStrategy.cpp
        // `AfflictionWarlockStrategy::InitCombatTriggers` ("low mana" -> "dark pact")
        Seq!(Cmp(SelfManaPct, Below(20)), CastOnSelf(DARK_PACT)),
        Seq!(
            InCombat,
            Sel!(
                // DoT upkeep.
                Seq!(
                    Bt::target_missing_any_rank(CURSE_OF_AGONY_RANKS),
                    CastOnTarget(CURSE_OF_AGONY),
                ),
                Seq!(
                    Bt::target_missing_any_rank(CORRUPTION_RANKS),
                    CastOnTarget(CORRUPTION),
                ),
                Seq!(
                    Bt::target_missing_any_rank(IMMOLATE_RANKS),
                    CastOnTarget(IMMOLATE)
                ),
                // AoE: Rain of Fire when 3+ attackers.
                Seq!(
                    Cmp(AoeClusterCount, AtLeast(3)),
                    CastAoEOnTarget(RAIN_OF_FIRE)
                ),
                // Self sustain.
                Seq!(Cmp(SelfHealthPct, Below(60)), CastOnTarget(DRAIN_LIFE)),
                // Filler nuke.
                CastOnTarget(SHADOW_BOLT),
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::make_test_ctx;
    use playerbot_world::{BotAuraInfo, MockEvent};

    /// The ranks a level-30-ish warlock is actually holding: Curse of Agony 3, Corruption 4,
    /// Immolate 4, Demon Armor 2. None of them is the level-60 id the rotation names.
    const CURSE_OF_AGONY_R3: u32 = 6217;
    const CORRUPTION_R4: u32 = 7648;
    const IMMOLATE_R4: u32 = 2941;
    const DEMON_ARMOR_R2: u32 = 1086;
    const TARGET: u64 = 42;

    fn aura(spell_id: u32) -> BotAuraInfo {
        BotAuraInfo {
            spell_id,
            duration_ms: 12_000,
            max_duration_ms: 12_000,
            stacks: 1,
            is_mine: true,
            is_harmful: true,
            is_passive: false,
        }
    }

    /// A levelling warlock must recognise the `DoTs` it is itself maintaining.
    ///
    /// `engine::bt::cast` resolves every rotation spell through `highest_known_rank`, so a level-30
    /// warlock asked for Immolate rank 8 casts rank 4 — but the presence check next to it used to
    /// name the single rank-8 id. The aura it had just applied was therefore invisible to it: the
    /// Curse of Agony branch matched again on the very next tick, then Corruption, then Immolate,
    /// forever. The bot burned every GCD reapplying three `DoTs` that were already ticking and never
    /// once reached its filler nuke.
    ///
    /// The proof is the branch after them: with all three `DoTs` up at *down-ranked* ids, the only
    /// spell that may go out is Shadow Bolt.
    #[test]
    fn a_downranked_warlock_sees_its_own_dots_and_moves_on_to_shadow_bolt() {
        // Arrange: in combat on a target already carrying rank-3/4 DoTs, self-buffed with Demon
        // Armor rank 2, at full health and mana so neither Life Tap nor Drain Life can fire.
        let tree = build_tree::<playerbot_world::MockWorld>(ActiveFsm::Combat);
        let mut owned = make_test_ctx();
        owned.snap.self_.in_combat = true;
        owned.snap.self_.current_target = TARGET;
        owned.snap.self_.health = 100;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.mana = 100;
        owned.snap.self_.max_mana = 100;
        owned.interface.with_state(|state| {
            state
                .auras
                .insert(state.self_handle, vec![aura(DEMON_ARMOR_R2)]);
            state.auras.insert(
                TARGET,
                vec![
                    aura(CURSE_OF_AGONY_R3),
                    aura(CORRUPTION_R4),
                    aura(IMMOLATE_R4),
                ],
            );
        });

        // Act.
        let _ = tree.tick(&mut owned.ctx());

        // Assert: nothing but the filler nuke went out.
        let events = owned.interface.events();
        let cast: Vec<u32> = events
            .iter()
            .filter_map(|event| match event {
                MockEvent::CastSpell { spell, .. } => Some(spell.raw()),
                _ => None,
            })
            .collect();
        assert_eq!(
            cast,
            vec![SHADOW_BOLT.raw()],
            "a warlock holding down-ranked DoTs must see them and nuke; it cast {cast:?} instead \
             (events: {events:?})"
        );
    }
}
