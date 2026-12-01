use crate::{Sel, Seq};
/// Destruction Warlock behavior tree (Classic / Vanilla).
///
/// Priority: Demon Armor → Life Tap → Curse of Elements → Immolate → Conflagrate
///   → Corruption → Curse of Agony → Shadowburn execute → Shadow Bolt
use crate::{
    data::spells::vanilla::warlock::{
        CONFLAGRATE, CORRUPTION, DEMON_ARMOR, IMMOLATE, LIFE_TAP, RAIN_OF_FIRE, SHADOW_BOLT,
        SHADOWBURN,
    },
    engine::aura_helpers::{
        CORRUPTION_RANKS, CURSE_OF_AGONY_RANKS, CURSE_OF_ELEMENTS_RANKS, DEMON_ARMOR_RANKS,
        IMMOLATE_RANKS,
    },
    engine::bt::{
        Bt::{self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, InCombat, Not},
        Op::{AtLeast, Below},
        Resource::{AoeClusterCount, SelfHealthPct, SelfManaPct, TargetHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

const CURSE_OF_ELEMENTS: SpellId = SpellId(11722); // rank 3 (the vanilla cap)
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
            Not(Box::new(Cmp(SelfHealthPct, Below(50)))),
            CastOnSelf(LIFE_TAP),
        ),
        Seq!(
            InCombat,
            Sel!(
                // Fire damage amp.
                Seq!(
                    Bt::target_missing_any_rank(CURSE_OF_ELEMENTS_RANKS),
                    CastOnTarget(CURSE_OF_ELEMENTS),
                ),
                // Immolate (required for Conflagrate).
                Seq!(
                    Bt::target_missing_any_rank(IMMOLATE_RANKS),
                    CastOnTarget(IMMOLATE)
                ),
                // Conflagrate burst — consumes Immolate (can_cast gates on it).
                CastOnTarget(CONFLAGRATE),
                Seq!(
                    Bt::target_missing_any_rank(CORRUPTION_RANKS),
                    CastOnTarget(CORRUPTION),
                ),
                Seq!(
                    Bt::target_missing_any_rank(CURSE_OF_AGONY_RANKS),
                    CastOnTarget(CURSE_OF_AGONY),
                ),
                // AoE: Rain of Fire when 3+ attackers.
                Seq!(
                    Cmp(AoeClusterCount, AtLeast(3)),
                    CastAoEOnTarget(RAIN_OF_FIRE)
                ),
                // Execute.
                Seq!(Cmp(TargetHealthPct, Below(20)), CastOnTarget(SHADOWBURN)),
                // Main nuke.
                CastOnTarget(SHADOW_BOLT),
            ),
        ),
    )
}
