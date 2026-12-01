/// Frost Death Knight behavior tree (`WotLK` only).
///
/// Priority: Death Grip → Anti-Magic Shell vs casters → Howling Blast → Obliterate
///   → diseases → Frost Strike → Chains of Ice
#[expect(unused_imports)]
use crate::engine::bt::{
    Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat, TargetIsCasting},
    Op::Above,
    Resource::TargetDistance,
};
use crate::engine::macro_fsm::ActiveFsm;
#[expect(unused_imports)]
use crate::{Sel, Seq};

#[cfg(feature = "wotlk")]
use crate::data::spells::vanilla::deathknight::*;
#[cfg(feature = "wotlk")]
use playerbot_world::{SpellId, World};

#[cfg(not(feature = "wotlk"))]
#[must_use]
pub fn build_tree<W: playerbot_world::World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => Sel!(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

#[cfg(feature = "wotlk")]
const FROST_FEVER: SpellId = SpellId(55095);
#[cfg(feature = "wotlk")]
const BLOOD_PLAGUE: SpellId = SpellId(55078);

#[cfg(feature = "wotlk")]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

#[cfg(feature = "wotlk")]
fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // Melee approach handled by the `position_close` behaviour.
        Seq!(Cmp(TargetDistance, Above(15)), CastOnTarget(DEATH_GRIP)),
        Seq!(
            InCombat,
            Sel!(
                // Absorb vs casters.
                Seq!(TargetIsCasting, CastOnSelf(ANTI_MAGIC_SHELL)),
                // Diseases first — Obliterate benefits from both active.
                Seq!(Bt::target_missing(FROST_FEVER), CastOnTarget(ICY_TOUCH),),
                Seq!(
                    Bt::target_missing(BLOOD_PLAGUE),
                    CastOnTarget(PLAGUE_STRIKE),
                ),
                // Burst / AoE.
                CastOnTarget(HOWLING_BLAST),
                // Main melee.
                CastOnTarget(OBLITERATE),
                // RP dump.
                CastOnTarget(FROST_STRIKE),
                // Snare fleeing target.
                Seq!(Cmp(TargetDistance, Above(8)), CastOnTarget(CHAINS_OF_ICE)),
            ),
        ),
    )
}
