use crate::{Sel, Seq};
/// Beast Mastery Hunter behavior tree (Classic / Vanilla).
///
/// BM relies heavily on pet damage.
/// Priority: Feign Death → Aspect of the Hawk → Hunter's Mark → Bestial Wrath →
///   shots → Serpent Sting → Raptor Strike (melee fallback)
use crate::{
    data::spells::vanilla::hunter::{
        AIMED_SHOT, ARCANE_SHOT, ASPECT_OF_THE_HAWK, BESTIAL_WRATH, FEIGN_DEATH, HUNTERS_MARK,
        MEND_PET, MULTI_SHOT, RAPTOR_STRIKE, SERPENT_STING, VOLLEY, WING_CLIP,
    },
    engine::{
        aura_helpers::{ASPECT_OF_THE_HAWK_RANKS, HUNTERS_MARK_RANKS, SERPENT_STING_RANKS},
        bt::{
            Bt::{
                self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, HasPet, InCombat, PetAlive,
            },
            Op::{AtLeast, Below},
            Resource::{AoeClusterCount, PetHealthPct, SelfHealthPct, TargetDistance},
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
        // Maintain Aspect of the Hawk.
        Seq!(
            Bt::self_missing_any_rank(ASPECT_OF_THE_HAWK_RANKS),
            CastOnSelf(ASPECT_OF_THE_HAWK),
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
                // Dead zone fallback (< 9y): melee while kiting.
                Seq!(
                    Cmp(TargetDistance, Below(9)),
                    Sel!(CastOnTarget(WING_CLIP), CastOnTarget(RAPTOR_STRIKE)),
                ),
                CastOnTarget(BESTIAL_WRATH),
                // AoE: Volley when 3+ attackers.
                Seq!(Cmp(AoeClusterCount, AtLeast(3)), CastAoEOnTarget(VOLLEY)),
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
