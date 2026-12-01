use crate::{Sel, Seq};
/// Elemental Shaman behavior tree (Classic / Vanilla).
///
/// Priority: totem upkeep → Earth Shock interrupt → Flame Shock `DoT` →
///   Chain Lightning `AoE` → Lightning Bolt → Frost Shock filler
use crate::{
    data::spells::vanilla::shaman::{
        CHAIN_LIGHTNING, EARTH_SHOCK, FLAME_SHOCK, FROST_SHOCK, LIGHTNING_BOLT,
    },
    engine::aura_helpers::FLAME_SHOCK_RANKS,
    engine::bt::{
        Bt::{self, CastOnTarget, Cmp, DropConfiguredTotems, InCombat, TargetIsCasting},
        Op::AtLeast,
        Resource::NearbyCount,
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
        // Totem upkeep — highest priority after boosts so totems go down
        // as soon as combat starts. Driven by per-bot preferences
        // (see `bot::class_prefs::ShamanPrefs`).
        Bt::throttle(2_000, DropConfiguredTotems),
        Seq!(
            InCombat,
            Sel!(
                // Interrupt.
                Seq!(TargetIsCasting, CastOnTarget(EARTH_SHOCK)),
                // Flame Shock DoT.
                Seq!(
                    Bt::target_missing_any_rank(FLAME_SHOCK_RANKS),
                    CastOnTarget(FLAME_SHOCK)
                ),
                // AoE.
                Seq!(Cmp(NearbyCount, AtLeast(3)), CastOnTarget(CHAIN_LIGHTNING)),
                // Main nuke.
                CastOnTarget(LIGHTNING_BOLT),
                // Filler/snare.
                CastOnTarget(FROST_SHOCK),
            ),
        ),
    )
}
