pub mod balance;
pub mod feral;
pub mod restoration;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::druid::{NATURE_SWIFTNESS, TIGERS_FURY},
    engine::{
        aura_helpers::{MARK_OF_THE_WILD_RANKS, THORNS_RANKS, TIGERS_FURY_RANKS},
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};
use playerbot_world::{SpellId, World};

// Mark of the Wild rank 7 (highest — C++ auto-downranks).
const MARK_OF_THE_WILD: SpellId = SpellId(9885);

// Thorns rank 6 (highest — the bot casts the highest rank it has learned).
const THORNS: SpellId = SpellId(9910);

/// Mark of the Wild on the party, then Thorns on the tank, then Thorns on the druid itself.
/// upstream: `DruidBuffStrategy::InitNonCombatTriggers` — `"thorns on party"`
/// (`ThornsOnPartyTrigger : BuffOnTankTrigger`, `ACTION_NORMAL + 2`) and `"thorns"`
/// (`ThornsTrigger : BuffTrigger`, `ACTION_NORMAL + 1`).
const BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party(MARK_OF_THE_WILD, MARK_OF_THE_WILD_RANKS),
    GroupBuff::on_tank(THORNS, THORNS_RANKS),
    GroupBuff::on_self(THORNS, THORNS_RANKS),
];

/// `co +boost` burst subtree — druid offensive cooldowns.
///
/// Each cast is gated on the bot not already carrying that buff — the reference's `TigersFuryTrigger`
/// is a `BoostTrigger` and its `NaturesSwiftnessTrigger` a `BuffTrigger`, both of which answer
/// `!ai->HasAura(spell, target)`. The gate is what makes this subtree fall through: it is the first
/// child of every druid spec's combat `Sel!`, and Tiger's Fury's cooldown is one second, so without
/// it the druid re-buffs every tick and never reaches its rotation — or its form shift.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive` / `BoostTrigger::IsActive`, driving `DruidTriggers.h`'s
/// `TigersFuryTrigger` / `NaturesSwiftnessTrigger`.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(
                Bt::self_missing_any_rank(TIGERS_FURY_RANKS),
                CastOnSelf(TIGERS_FURY)
            ),
            Seq!(
                Bt::self_missing(NATURE_SWIFTNESS),
                CastOnSelf(NATURE_SWIFTNESS)
            ),
        ),
    )
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{DruidBalance, DruidFeral, DruidRestoration};
    match spec {
        DruidBalance => balance::build_tree(fsm),
        DruidFeral => feral::build_tree(fsm),
        DruidRestoration => restoration::build_tree(fsm),
        _ => unreachable!("non-druid spec passed to druid::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` druid branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{DruidBalance, DruidFeral, DruidRestoration};
    use StrategyFlags as F;
    match spec {
        DruidBalance => {
            F::BALANCE
                | F::OFFHEAL
                | F::DPS_ASSIST
                | F::FLEE
                | F::RANGED
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
        }
        DruidFeral => {
            F::DPS_FERAL
                | F::OFFHEAL
                | F::DPS_ASSIST
                | F::CLOSE
                | F::BEHIND
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
        }
        DruidRestoration => {
            F::RESTORATION
                | F::OFFDPS
                | F::DPS_ASSIST
                | F::FLEE
                | F::RANGED
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
        }
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a druid `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{DruidBalance, DruidFeral, DruidRestoration};
    use StrategyFlags as F;
    if flags.contains(F::BALANCE) {
        return Some(DruidBalance);
    }
    if flags.contains(F::TANK_FERAL) {
        return Some(DruidFeral);
    }
    if flags.contains(F::DPS_FERAL) {
        return Some(DruidFeral);
    }
    if flags.contains(F::RESTORATION) {
        return Some(DruidRestoration);
    }
    None
}
