use crate::{Sel, Seq};
/// Subtlety Rogue behavior tree (Classic / Vanilla).
///
/// Priority: Vanish → Kick interrupt → Gouge panic → Slice and Dice →
///   Ambush (stealth opener) → Hemorrhage → Eviscerate → Sinister Strike
use crate::{
    data::spells::vanilla::rogue::{
        AMBUSH, EVISCERATE, GOUGE, HEMORRHAGE, KICK, SINISTER_STRIKE, SLICE_AND_DICE, VANISH,
    },
    engine::aura_helpers::SLICE_AND_DICE_RANKS,
    engine::bt::{
        Bt::{
            self, ApplyPoisons, CastOnSelf, CastOnTarget, Cmp, InCombat, KnowsSpell,
            TargetIsCasting,
        },
        Op::{Above, Below},
        Resource::{SelfComboPoints, SelfHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::World;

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
        Seq!(
            InCombat,
            Sel!(
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(KICK)),
                // Panic stun.
                Seq!(Cmp(SelfHealthPct, Below(40)), CastOnTarget(GOUGE)),
                // Slice and Dice upkeep (requires at least 1 CP).
                Seq!(
                    Cmp(SelfComboPoints, Above(0)),
                    Bt::self_missing_any_rank(SLICE_AND_DICE_RANKS),
                    CastOnSelf(SLICE_AND_DICE),
                ),
                // Stealth opener (can_cast gates on stealth aura).
                CastOnTarget(AMBUSH),
                // Finisher at 4+ CP.
                Seq!(Cmp(SelfComboPoints, Above(3)), CastOnTarget(EVISCERATE),),
                // Hemorrhage: Subtlety talent — gate so low-level Sub bots
                // that haven't talented yet fall through to Sinister Strike.
                Seq!(KnowsSpell(HEMORRHAGE), CastOnTarget(HEMORRHAGE)),
                CastOnTarget(SINISTER_STRIKE),
            ),
        ),
    )
}
