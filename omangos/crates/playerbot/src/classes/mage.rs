use playerbot_world::World;
pub mod arcane;
pub mod fire;
pub mod frost;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::mage::{
        ARCANE_BRILLIANCE, ARCANE_POWER, COMBUSTION, FROST_ARMOR, PRESENCE_OF_MIND,
    },
    engine::{
        aura_helpers::{ARCANE_INTELLECT_RANKS, MAGE_ARMOR_RANKS},
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

// Mage upkeep buffs: Arcane Intellect (party, via Arcane Brilliance) AND a
// self armor (Frost Armor — downranks to the rank the bot knows; skipped if it
// already has any Frost/Ice/Mage Armor up). Without the armor the mage was
// running around unbuffed.
const BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party_aura(ARCANE_BRILLIANCE, ARCANE_INTELLECT_RANKS).mana_only(),
    GroupBuff::on_self(FROST_ARMOR, MAGE_ARMOR_RANKS),
];

/// `co +boost` burst subtree — mage offensive cooldowns.
///
/// Each cast is gated on the bot not already carrying that buff — the reference's boost triggers are
/// `BuffTrigger`s (`CombustionTrigger` is a `BoostTrigger`, which derives from one), whose
/// `IsActive` is `!ai->HasAura(spell, target)`. Without the gate this subtree, the first child of
/// every mage spec's combat `Sel!`, succeeds while the buff is up and starves the damage rotation
/// beneath it.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`, driving `FireMageBoostStrategy` / `ArcaneMageBoostStrategy`'s
/// "combustion" / "arcane power" / "presence of mind" trigger nodes.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(Bt::self_missing(COMBUSTION), CastOnSelf(COMBUSTION)),
            Seq!(Bt::self_missing(ARCANE_POWER), CastOnSelf(ARCANE_POWER)),
            Seq!(
                Bt::self_missing(PRESENCE_OF_MIND),
                CastOnSelf(PRESENCE_OF_MIND)
            ),
        ),
    )
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{MageArcane, MageFire, MageFrost};
    match spec {
        MageArcane => arcane::build_tree(fsm),
        MageFire => fire::build_tree(fsm),
        MageFrost => frost::build_tree(fsm),
        _ => unreachable!("non-mage spec passed to mage::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` mage branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{MageArcane, MageFire, MageFrost};
    use StrategyFlags as F;
    let common =
        F::DPS_ASSIST | F::FLEE | F::CURE | F::RANGED | F::CC | F::BUFF | F::AOE | F::BOOST;
    match spec {
        MageArcane => F::ARCANE | common,
        MageFire => F::FIRE | common,
        MageFrost => F::FROST | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a mage `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{MageArcane, MageFire, MageFrost};
    use StrategyFlags as F;
    if flags.contains(F::ARCANE) {
        return Some(MageArcane);
    }
    if flags.contains(F::FIRE) {
        return Some(MageFire);
    }
    if flags.contains(F::FROST) {
        return Some(MageFrost);
    }
    None
}
