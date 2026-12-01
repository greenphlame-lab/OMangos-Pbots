use crate::{Sel, Seq};
/// Balance Druid behavior tree (Classic / Vanilla).
///
/// Priority: emergency self-heal → Barkskin → Faerie Fire → Insect Swarm →
///   Moonfire → Starfire → Wrath filler
use crate::{
    data::spells::vanilla::druid::{
        BARKSKIN, FAERIE_FIRE_FERAL, HURRICANE, INSECT_SWARM, MOONFIRE, REGROWTH, STARFIRE, WRATH,
    },
    engine::{
        aura_helpers::{FAERIE_FIRE_RANKS, INSECT_SWARM_RANKS, MOONFIRE_RANKS},
        bt::{
            Bt::{self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, InCombat},
            Op::{AtLeast, Below},
            Resource::{AoeClusterCount, SelfHealthPct},
        },
        macro_fsm::ActiveFsm,
    },
};
use playerbot_world::World;

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (druid-wide list).
        super::boost(),
        // Emergency self-heal + Barkskin.
        Seq!(
            Cmp(SelfHealthPct, Below(35)),
            Sel!(CastOnSelf(REGROWTH), CastOnSelf(BARKSKIN)),
        ),
        Seq!(
            InCombat,
            Sel!(
                // Debuff upkeep.
                Seq!(
                    Bt::target_missing_any_rank(FAERIE_FIRE_RANKS),
                    CastOnTarget(FAERIE_FIRE_FERAL),
                ),
                Seq!(
                    Bt::target_missing_any_rank(INSECT_SWARM_RANKS),
                    CastOnTarget(INSECT_SWARM),
                ),
                Seq!(
                    Bt::target_missing_any_rank(MOONFIRE_RANKS),
                    CastOnTarget(MOONFIRE),
                ),
                // AoE: Hurricane when 3+ attackers.
                Seq!(Cmp(AoeClusterCount, AtLeast(3)), CastAoEOnTarget(HURRICANE)),
                // Nukes.
                CastOnTarget(STARFIRE),
                CastOnTarget(WRATH),
            ),
        ),
    )
}
