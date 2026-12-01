use playerbot_world::World;
pub mod affliction;
pub mod demonology;
pub mod destruction;
pub mod prefs;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::warlock::DEMON_ARMOR,
    engine::{
        aura_helpers::DEMON_ARMOR_RANKS,
        bt::Bt::{self, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

const BUFFS: &[GroupBuff] = &[GroupBuff::on_self(DEMON_ARMOR, DEMON_ARMOR_RANKS)];

/// `co +boost` burst subtree — empty, because 1.12 gives the warlock no offensive cooldown to burn:
/// the reference's `WarlockBoostStrategy::InitCombatTriggers` adds nothing over the (empty) generic
/// `BoostStrategy`, for every spec.
///
/// Dark Pact used to sit here, which was a misport twice over. It is not a boost in the reference —
/// `AfflictionWarlockStrategy` hangs it off the **"low mana"** trigger — and it grants no aura at
/// all (live `spell_template` 18938: a single `SPELL_EFFECT_DUMMY` mana drain from the pet), so
/// there was no buff whose presence could ever stop it re-firing. Being the first child of every
/// warlock spec's combat `Sel!`, it succeeded on every tick the GCD was clear and the shadow-bolt
/// rotation below it never ran. It now lives on the affliction low-mana arm, where the reference
/// puts it. The empty `Sel!` returns Failure (unlike `Bt::Noop`, which returns Success), so the
/// subtree falls through as it must.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/warlock/WarlockStrategy.cpp
/// `WarlockBoostStrategy::InitCombatTriggers`
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(StrategyEnabled(StrategyFlags::BOOST), InCombat, Sel!())
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{WarlockAffliction, WarlockDemonology, WarlockDestruction};
    match spec {
        WarlockAffliction => affliction::build_tree(fsm),
        WarlockDemonology => demonology::build_tree(fsm),
        WarlockDestruction => destruction::build_tree(fsm),
        _ => unreachable!("non-warlock spec passed to warlock::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` warlock branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{WarlockAffliction, WarlockDemonology, WarlockDestruction};
    use StrategyFlags as F;
    let common = F::DPS_ASSIST
        | F::FLEE
        | F::RANGED
        | F::CC
        | F::PET
        | F::AOE
        | F::BUFF
        | F::BOOST
        | F::CURSE;
    match spec {
        WarlockAffliction => F::AFFLICTION | common,
        WarlockDemonology => F::DEMONOLOGY | common,
        WarlockDestruction => F::DESTRUCTION | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a warlock `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{WarlockAffliction, WarlockDemonology, WarlockDestruction};
    use StrategyFlags as F;
    if flags.contains(F::AFFLICTION) {
        return Some(WarlockAffliction);
    }
    if flags.contains(F::DEMONOLOGY) {
        return Some(WarlockDemonology);
    }
    if flags.contains(F::DESTRUCTION) {
        return Some(WarlockDestruction);
    }
    None
}
