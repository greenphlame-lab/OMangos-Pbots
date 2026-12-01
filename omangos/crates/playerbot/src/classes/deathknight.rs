use playerbot_world::World;
pub mod blood;
pub mod frost;
pub mod unholy;

use crate::{Sel, Seq};
use crate::{
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    engine::{
        bt::Bt::{self, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

// Death Knights have no persistent party buffs.
const BUFFS: &[GroupBuff] = &[];

/// `co +boost` burst subtree — DK cooldowns. Empty: the class does not exist in 1.12, and the spell
/// data module carries none of its cooldowns.
///
/// The empty `Sel!` is load-bearing, not decoration. `Bt::Noop` returns Success, and `boost()` is
/// the first child of every DK spec's combat `Sel!`, so a Noop here short-circuits the whole
/// rotation on every tick. An empty `Sel!` returns Failure, which is what "this subtree has nothing
/// to contribute" has to mean.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(StrategyEnabled(StrategyFlags::BOOST), InCombat, Sel!())
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{DeathKnightBlood, DeathKnightFrost, DeathKnightUnholy};
    match spec {
        DeathKnightBlood => blood::build_tree(fsm),
        DeathKnightFrost => frost::build_tree(fsm),
        DeathKnightUnholy => unholy::build_tree(fsm),
        _ => unreachable!("non-deathknight spec passed to deathknight::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` DK branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{DeathKnightBlood, DeathKnightFrost, DeathKnightUnholy};
    use StrategyFlags as F;
    let common = F::DKSQUEST | F::DPS_ASSIST | F::FLEE | F::CLOSE | F::CC;
    match spec {
        DeathKnightBlood => F::BLOOD | F::TANK | F::TANK_ASSIST | F::PULL | F::PULL_BACK | common,
        DeathKnightFrost => F::FROST | F::FROST_AOE | common,
        DeathKnightUnholy => F::UNHOLY | F::UNHOLY_AOE | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a death knight `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{DeathKnightBlood, DeathKnightFrost, DeathKnightUnholy};
    use StrategyFlags as F;
    if flags.contains(F::BLOOD) {
        return Some(DeathKnightBlood);
    }
    if flags.contains(F::FROST) {
        return Some(DeathKnightFrost);
    }
    if flags.contains(F::UNHOLY) {
        return Some(DeathKnightUnholy);
    }
    None
}
