use playerbot_world::World;
pub mod holy;
pub mod prefs;
pub mod protection;
pub mod retribution;

use crate::{
    Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::paladin::{
        BLESSING_OF_KINGS, BLESSING_OF_MIGHT, BLESSING_OF_WISDOM, DEVOTION_AURA, DIVINE_FAVOR,
        RETRIBUTION_AURA,
    },
    engine::{
        aura_helpers::{
            ANY_BLESSING_RANKS, BLESSING_OF_KINGS_RANKS, BLESSING_OF_MIGHT_RANKS,
            BLESSING_OF_WISDOM_RANKS, DEVOTION_AURA_RANKS, RETRIBUTION_AURA_RANKS,
        },
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

/// `co +boost` burst subtree — paladin offensive cooldowns.
///
/// Gated on the bot not already carrying Divine Favor: the reference's `DivineFavorTrigger` is a
/// `BuffTrigger`, whose `IsActive` is `!ai->HasAura(spell, target)`. Divine Favor lasts until it is
/// consumed by a cast, so without the gate this subtree — the first child of every paladin spec's
/// combat `Sel!` — succeeds on every tick of the fight and the rotation below never runs.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`, driving `PaladinTriggers.h`'s `DivineFavorTrigger`.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Bt::self_missing(DIVINE_FAVOR),
        CastOnSelf(DIVINE_FAVOR),
    )
}

const HOLY_BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party(BLESSING_OF_WISDOM, BLESSING_OF_WISDOM_RANKS),
    GroupBuff::on_self(DEVOTION_AURA, DEVOTION_AURA_RANKS),
];

// Blessing of Kings is a Protection talent, so a protection paladin below it falls back to
// Blessing of Might (only when the target holds no blessing at all, so Kings is never replaced).
const PROT_BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party(BLESSING_OF_KINGS, BLESSING_OF_KINGS_RANKS),
    GroupBuff::on_party(BLESSING_OF_MIGHT, ANY_BLESSING_RANKS),
    GroupBuff::on_self(DEVOTION_AURA, DEVOTION_AURA_RANKS),
];

const RET_BUFFS: &[GroupBuff] = &[
    GroupBuff::on_party(BLESSING_OF_MIGHT, BLESSING_OF_MIGHT_RANKS),
    GroupBuff::on_self(RETRIBUTION_AURA, RETRIBUTION_AURA_RANKS),
];

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{PaladinHoly, PaladinProtection, PaladinRetribution};
    match spec {
        PaladinHoly => holy::build_tree(fsm),
        PaladinProtection => protection::build_tree(fsm),
        PaladinRetribution => retribution::build_tree(fsm),
        _ => unreachable!("non-paladin spec passed to paladin::build_tree"),
    }
}

#[must_use]
pub fn buffs(spec: PlayerSpec) -> &'static [GroupBuff] {
    use PlayerSpec::{PaladinHoly, PaladinProtection, PaladinRetribution};
    match spec {
        PaladinHoly => HOLY_BUFFS,
        PaladinProtection => PROT_BUFFS,
        PaladinRetribution => RET_BUFFS,
        _ => &[],
    }
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` paladin branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{PaladinHoly, PaladinProtection, PaladinRetribution};
    use StrategyFlags as F;
    match spec {
        PaladinProtection => {
            F::PROTECTION
                | F::TANK
                | F::TANK_ASSIST
                | F::PULL
                | F::PULL_BACK
                | F::CLOSE
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
                | F::AURA
                | F::BLESSING
        }
        PaladinHoly => {
            F::HOLY
                | F::OFFDPS
                | F::DPS_ASSIST
                | F::FLEE
                | F::RANGED
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
                | F::AURA
                | F::BLESSING
        }
        PaladinRetribution => {
            F::RETRIBUTION
                | F::OFFHEAL
                | F::DPS_ASSIST
                | F::CLOSE
                | F::CURE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
                | F::AURA
                | F::BLESSING
        }
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a paladin `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{PaladinHoly, PaladinProtection, PaladinRetribution};
    use StrategyFlags as F;
    if flags.contains(F::PROTECTION) {
        return Some(PaladinProtection);
    }
    if flags.contains(F::HOLY) {
        return Some(PaladinHoly);
    }
    if flags.contains(F::RETRIBUTION) {
        return Some(PaladinRetribution);
    }
    None
}
