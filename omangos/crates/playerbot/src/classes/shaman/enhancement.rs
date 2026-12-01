use crate::{Sel, Seq};
/// Enhancement Shaman behavior tree (Classic / Vanilla).
///
/// Priority: Lightning Shield + totem upkeep → panic heal → Stormstrike →
///   Earth Shock interrupt → Flame Shock `DoT` → Earth Shock filler
use crate::{
    data::spells::vanilla::shaman::{
        CHAIN_LIGHTNING, EARTH_SHOCK, FLAME_SHOCK, LESSER_HEALING_WAVE, LIGHTNING_SHIELD,
        NATURE_SWIFTNESS, STORMSTRIKE,
    },
    engine::aura_helpers::{FLAME_SHOCK_RANKS, LIGHTNING_SHIELD_RANKS},
    engine::bt::{
        Bt::{
            self, CastOnSelf, CastOnTarget, Cmp, DropConfiguredTotems, InCombat, TargetIsCasting,
        },
        Op::{AtLeast, Below},
        Resource::{NearbyCount, SelfHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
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
        // `co +boost` burst cooldowns (shaman-wide list).
        super::boost(),
        // Self buffs.
        Seq!(
            Bt::self_missing_any_rank(LIGHTNING_SHIELD_RANKS),
            CastOnSelf(LIGHTNING_SHIELD),
        ),
        // Melee approach handled by the `position_close` behaviour.
        Seq!(
            InCombat,
            Sel!(
                // Totem upkeep — drop as soon as we're in position.
                Bt::throttle(2_000, DropConfiguredTotems),
                // Panic heal chain.
                Seq!(Cmp(SelfHealthPct, Below(25)), CastOnSelf(NATURE_SWIFTNESS)),
                Seq!(
                    Cmp(SelfHealthPct, Below(35)),
                    CastOnSelf(LESSER_HEALING_WAVE)
                ),
                // AoE: Chain Lightning when 3+ nearby.
                Seq!(Cmp(NearbyCount, AtLeast(3)), CastOnTarget(CHAIN_LIGHTNING)),
                // Primary damage.
                CastOnTarget(STORMSTRIKE),
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(EARTH_SHOCK)),
                // DoT.
                Seq!(
                    Bt::target_missing_any_rank(FLAME_SHOCK_RANKS),
                    CastOnTarget(FLAME_SHOCK)
                ),
                // Filler instant.
                CastOnTarget(EARTH_SHOCK),
            ),
        ),
    )
}
