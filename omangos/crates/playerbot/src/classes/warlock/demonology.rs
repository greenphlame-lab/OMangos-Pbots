use crate::{Sel, Seq};
/// Demonology Warlock behavior tree (Classic / Vanilla).
///
/// Pet-focused. Priority: Demon Armor → Life Tap → Curse of Agony → Corruption →
///   Immolate → Shadow Bolt
use crate::{
    data::spells::vanilla::warlock::{
        CORRUPTION, DEMON_ARMOR, IMMOLATE, LIFE_TAP, RAIN_OF_FIRE, SHADOW_BOLT,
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
        Seq!(
            Bt::self_missing_any_rank(DEMON_ARMOR_RANKS),
            CastOnSelf(DEMON_ARMOR)
        ),
        Seq!(
            Cmp(SelfManaPct, Below(20)),
            Not(Box::new(Cmp(SelfHealthPct, Below(60)))),
            CastOnSelf(LIFE_TAP),
        ),
        Seq!(
            InCombat,
            Sel!(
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
                CastOnTarget(SHADOW_BOLT),
            ),
        ),
    )
}
