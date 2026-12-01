use crate::{Sel, Seq};
/// Survival Hunter behavior tree (Classic / Vanilla).
///
/// Priority: Feign Death → Hunter's Mark → Counterattack → Explosive Trap / Wing Clip
///   at melee → ranged rotation → Serpent Sting
use crate::{
    data::spells::vanilla::hunter::{
        AIMED_SHOT, ARCANE_SHOT, EXPLOSIVE_TRAP, FEIGN_DEATH, HUNTERS_MARK, MEND_PET, MULTI_SHOT,
        RAPTOR_STRIKE, SCATTER_SHOT, SERPENT_STING, VOLLEY, WING_CLIP,
    },
    engine::{
        aura_helpers::{HUNTERS_MARK_RANKS, SERPENT_STING_RANKS},
        bt::{
            Bt::{
                self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, HasPet, InCombat, PetAlive,
                TargetIsCasting,
            },
            Op::{AtLeast, Below},
            Resource::{AoeClusterCount, PetHealthPct, SelfHealthPct, TargetDistance},
        },
        macro_fsm::ActiveFsm,
    },
};
use playerbot_world::{SpellId, World};

const COUNTERATTACK: SpellId = SpellId(20910); // rank 3

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (hunter-wide list).
        super::boost(),
        // Emergency FD.
        Seq!(Cmp(SelfHealthPct, Below(15)), CastOnSelf(FEIGN_DEATH)),
        // Mend Pet when pet HP drops below 50%.
        Seq!(
            HasPet,
            PetAlive,
            Cmp(PetHealthPct, Below(50)),
            CastOnSelf(MEND_PET)
        ),
        Seq!(
            InCombat,
            Sel!(
                Seq!(
                    Bt::target_missing_any_rank(HUNTERS_MARK_RANKS),
                    CastOnTarget(HUNTERS_MARK),
                ),
                // Spread Hunter's Mark to a second attacker that lacks it (throttled so it
                // never starves the shot rotation). upstream: "hunter's mark on attacker".
                Bt::throttle(
                    3_000,
                    Bt::DebuffOffTargetAttacker(HUNTERS_MARK, HUNTERS_MARK_RANKS),
                ),
                CastOnTarget(COUNTERATTACK),
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(SCATTER_SHOT)),
                // Dead zone fallback (< 9y): trap/snare while kiting.
                Seq!(
                    Cmp(TargetDistance, Below(9)),
                    Sel!(
                        CastOnSelf(EXPLOSIVE_TRAP),
                        CastOnTarget(WING_CLIP),
                        CastOnTarget(RAPTOR_STRIKE),
                    ),
                ),
                // AoE: Volley when 3+ attackers.
                Seq!(Cmp(AoeClusterCount, AtLeast(3)), CastAoEOnTarget(VOLLEY)),
                // Ranged rotation.
                CastOnTarget(AIMED_SHOT),
                CastOnTarget(MULTI_SHOT),
                CastOnTarget(ARCANE_SHOT),
                Seq!(
                    Bt::target_missing_any_rank(SERPENT_STING_RANKS),
                    CastOnTarget(SERPENT_STING),
                ),
            ),
        ),
    )
}
