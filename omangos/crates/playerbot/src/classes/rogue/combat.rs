use crate::{Sel, Seq};
/// Combat Rogue behavior tree (Classic / Vanilla).
///
/// Priority: Vanish → Evasion → Kick interrupt → Riposte → Blade Flurry `AoE`
///   → Slice and Dice upkeep → Eviscerate → Rupture → Sinister Strike
use crate::{
    data::spells::vanilla::rogue::{
        BLADE_FLURRY, EVASION, EVISCERATE, KICK, RUPTURE, SINISTER_STRIKE, SLICE_AND_DICE, VANISH,
    },
    engine::{
        aura_helpers::{RUPTURE_RANKS, SLICE_AND_DICE_RANKS},
        bt::{
            Bt::{self, ApplyPoisons, CastOnSelf, CastOnTarget, Cmp, InCombat, TargetIsCasting},
            Op::{Above, AtLeast, Below},
            Resource::{NearbyCount, SelfComboPoints, SelfHealthPct},
        },
        macro_fsm::ActiveFsm,
    },
};
use playerbot_world::{SpellId, World};

// Riposte: proc after parry.
const RIPOSTE: SpellId = SpellId(14251);

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World => world_tree(),
        ActiveFsm::Dead => Bt::Noop,
    }
}

fn world_tree<W: World + 'static>() -> Bt<W> {
    // Keep weapon poisons applied while out of combat.
    Bt::throttle(30_000, ApplyPoisons)
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (rogue-wide list).
        super::boost(),
        // Melee approach handled by the `position_close` behaviour.
        Seq!(Cmp(SelfHealthPct, Below(15)), CastOnSelf(VANISH)),
        Seq!(Cmp(SelfHealthPct, Below(30)), CastOnSelf(EVASION)),
        Seq!(
            InCombat,
            Sel!(
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(KICK)),
                // Riposte — proc after parry (can_cast gates).
                CastOnTarget(RIPOSTE),
                // AoE when swarmed.
                Seq!(Cmp(NearbyCount, AtLeast(2)), CastOnSelf(BLADE_FLURRY)),
                // Slice and Dice upkeep (requires at least 1 CP).
                Seq!(
                    Cmp(SelfComboPoints, Above(0)),
                    Bt::self_missing_any_rank(SLICE_AND_DICE_RANKS),
                    CastOnSelf(SLICE_AND_DICE),
                ),
                // Finisher when SnD is up (4+ CP for efficiency).
                Seq!(Cmp(SelfComboPoints, Above(3)), CastOnTarget(EVISCERATE),),
                // Rupture DoT.
                Seq!(
                    Bt::target_missing_any_rank(RUPTURE_RANKS),
                    CastOnTarget(RUPTURE),
                ),
                // Builder.
                CastOnTarget(SINISTER_STRIKE),
            ),
        ),
    )
}
