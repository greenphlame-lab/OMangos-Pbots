use playerbot_world::World;
pub mod beast_mastery;
pub mod marksmanship;
pub mod prefs;
pub mod survival;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::hunter::{BESTIAL_WRATH, RAPID_FIRE},
    engine::{
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

const BUFFS: &[GroupBuff] = &[];

/// `co +boost` burst subtree — hunter offensive cooldowns.
///
/// Each cast is gated on the bot not already carrying that buff — the reference's `RapidFireTrigger`
/// is a `BuffTrigger` and its `BestialWrathBoostTrigger` a `BOOST_TRIGGER` (a `BuffTrigger` too),
/// both answering `!ai->HasAura(spell, target)`. This subtree is the first child of every hunter
/// spec's combat `Sel!`, so an ungated success starves the shot rotation beneath it.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`, driving `HunterTriggers.h`'s `RapidFireTrigger` /
/// `BestialWrathBoostTrigger`.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(Bt::self_missing(RAPID_FIRE), CastOnSelf(RAPID_FIRE)),
            Seq!(Bt::self_missing(BESTIAL_WRATH), CastOnSelf(BESTIAL_WRATH)),
        ),
    )
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{HunterBeastMastery, HunterMarksmanship, HunterSurvival};
    match spec {
        HunterBeastMastery => beast_mastery::build_tree(fsm),
        HunterMarksmanship => marksmanship::build_tree(fsm),
        HunterSurvival => survival::build_tree(fsm),
        _ => unreachable!("non-hunter spec passed to hunter::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` hunter branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{HunterBeastMastery, HunterMarksmanship, HunterSurvival};
    use StrategyFlags as F;
    let common = F::DPS_ASSIST
        | F::RANGED
        | F::CC
        | F::AOE
        | F::BUFF
        | F::BOOST
        | F::ASPECT
        | F::STING
        | F::PET;
    match spec {
        HunterBeastMastery => F::BEAST_MASTERY | common,
        HunterMarksmanship => F::MARKSMANSHIP | common,
        HunterSurvival => F::SURVIVAL | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a hunter `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{HunterBeastMastery, HunterMarksmanship, HunterSurvival};
    use StrategyFlags as F;
    if flags.contains(F::BEAST_MASTERY) {
        return Some(HunterBeastMastery);
    }
    if flags.contains(F::MARKSMANSHIP) {
        return Some(HunterMarksmanship);
    }
    if flags.contains(F::SURVIVAL) {
        return Some(HunterSurvival);
    }
    None
}
