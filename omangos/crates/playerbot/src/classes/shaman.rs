use playerbot_world::World;
pub mod elemental;
pub mod enhancement;
pub mod imbues;
pub mod restoration;
pub mod totems;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::shaman::{ELEMENTAL_MASTERY, LIGHTNING_SHIELD, NATURE_SWIFTNESS},
    engine::{
        aura_helpers::LIGHTNING_SHIELD_RANKS,
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

/// `co +boost` burst subtree — shaman offensive cooldowns.
///
/// Each cast is gated on the bot not already carrying that buff, matching the reference's boost
/// triggers (`BuffTrigger::IsActive` = `!ai->HasAura(spell, target)`). Both buffs last until a cast
/// consumes them, so without the gate this subtree — the first child of every shaman spec's combat
/// `Sel!` — succeeds on every tick and the rotation below never runs.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(
                Bt::self_missing(ELEMENTAL_MASTERY),
                CastOnSelf(ELEMENTAL_MASTERY)
            ),
            Seq!(
                Bt::self_missing(NATURE_SWIFTNESS),
                CastOnSelf(NATURE_SWIFTNESS)
            ),
        ),
    )
}

// Every spec keeps Lightning Shield up while it levels solo: it is the only persistent shaman
// self buff in vanilla, and a solo elemental/resto shaman takes melee hits too. Only enhancement
// used to carry it, so 93% of online shamans fought without it (Dec 10 2026 survey).
const BUFFS: &[GroupBuff] = &[GroupBuff::on_self(LIGHTNING_SHIELD, LIGHTNING_SHIELD_RANKS)];

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{ShamanElemental, ShamanEnhancement, ShamanRestoration};
    match spec {
        ShamanElemental => elemental::build_tree(fsm),
        ShamanEnhancement => enhancement::build_tree(fsm),
        ShamanRestoration => restoration::build_tree(fsm),
        _ => unreachable!("non-shaman spec passed to shaman::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` shaman branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{ShamanElemental, ShamanEnhancement, ShamanRestoration};
    use StrategyFlags as F;
    match spec {
        ShamanElemental => {
            F::ELEMENTAL
                | F::OFFHEAL
                | F::AOE
                | F::CC
                | F::FLEE
                | F::RANGED
                | F::DPS_ASSIST
                | F::CURE
                | F::TOTEMS
                | F::BUFF
                | F::BOOST
        }
        ShamanEnhancement => {
            F::ENHANCEMENT
                | F::OFFHEAL
                | F::AOE
                | F::CC
                | F::CLOSE
                | F::DPS_ASSIST
                | F::CURE
                | F::TOTEMS
                | F::BUFF
                | F::BOOST
        }
        ShamanRestoration => {
            F::RESTORATION
                | F::OFFDPS
                | F::FLEE
                | F::RANGED
                | F::DPS_ASSIST
                | F::CURE
                | F::TOTEMS
                | F::BUFF
                | F::BOOST
        }
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a shaman `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{ShamanElemental, ShamanEnhancement, ShamanRestoration};
    use StrategyFlags as F;
    if flags.contains(F::ELEMENTAL) {
        return Some(ShamanElemental);
    }
    if flags.contains(F::ENHANCEMENT) {
        return Some(ShamanEnhancement);
    }
    if flags.contains(F::RESTORATION) {
        return Some(ShamanRestoration);
    }
    None
}
