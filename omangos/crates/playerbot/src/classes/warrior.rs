use playerbot_world::{SpellId, World};
pub mod arms;
pub mod fury;
pub mod prefs;
pub mod protection;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::warrior::{
        BATTLE_SHOUT, BERSERKER_RAGE, BLOODRAGE, DEATH_WISH, RECKLESSNESS,
    },
    engine::{
        aura_helpers::BATTLE_SHOUT_RANKS,
        bt::Bt::{self, CastOnSelf, InCombat, StrategyEnabled},
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

/// All warrior specs maintain Battle Shout.
const BUFFS: &[GroupBuff] = &[GroupBuff::on_party(BATTLE_SHOUT, BATTLE_SHOUT_RANKS)];

/// The aura Bloodrage applies: the cast itself is an instant ENERGIZE and carries no aura of its
/// own, so "am I already bloodraged" has to read the periodic-rage aura it triggers.
/// Live `spell_template`: 2687 effect2 = `SPELL_EFFECT_TRIGGER_SPELL` → 29131.
const BLOODRAGE_AURA: SpellId = SpellId(29131);

/// `co +boost` burst subtree — warrior offensive cooldowns, off-GCD.
///
/// Each cast is gated on the bot not already carrying that buff, which is the reference's boost
/// trigger in full: every one of them is a `BuffTrigger` (`BOOST_TRIGGER` widens it, it does not
/// replace it) whose `IsActive` is `!ai->HasAura(spell, target)`. Without that gate the subtree
/// re-fires for the whole duration of the buff, and since `boost()` is the first child of every
/// spec's combat `Sel!`, its Success short-circuits the rotation underneath it.
///
/// Two of the four are Berserker Stance only (live: Recklessness 1719 and Berserker Rage 18499,
/// `stances = 0x4_0000`), so for Arms — which pins Battle Stance — the form filter drops them and
/// only Death Wish and Bloodrage remain. Fury, which pins Berserker Stance, gets all four.
/// Protection deliberately does not call this at all.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive` / `BoostTrigger::IsActive`, driving
/// `ArmsWarriorBoostStrategy::InitCombatTriggers`'s "recklessness" / "death wish" trigger nodes.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(Bt::self_missing(RECKLESSNESS), CastOnSelf(RECKLESSNESS)),
            Seq!(Bt::self_missing(DEATH_WISH), CastOnSelf(DEATH_WISH)),
            Seq!(Bt::self_missing(BERSERKER_RAGE), CastOnSelf(BERSERKER_RAGE)),
            Seq!(Bt::self_missing(BLOODRAGE_AURA), CastOnSelf(BLOODRAGE)),
        ),
    )
}

/// Build the behavior tree for the given FSM state and spec.
///
/// `ActiveFsm` is a first-class parameter — the caller (init.rs) invokes
/// this once per FSM state to produce separate combat/world/dead trees.
#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{WarriorArms, WarriorFury, WarriorProtection};
    match spec {
        WarriorArms => arms::build_tree(fsm),
        WarriorFury => fury::build_tree(fsm),
        WarriorProtection => protection::build_tree(fsm),
        _ => unreachable!("non-warrior spec passed to warrior::build_tree"),
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` warrior branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{WarriorArms, WarriorFury, WarriorProtection};
    use StrategyFlags as F;
    match spec {
        WarriorProtection => {
            F::PROTECTION
                | F::TANK
                | F::TANK_ASSIST
                | F::PULL
                | F::PULL_BACK
                | F::CLOSE
                | F::AOE
                | F::CC
                | F::BUFF
                | F::BOOST
        }
        WarriorArms => F::ARMS | F::DPS_ASSIST | F::BEHIND | F::AOE | F::CC | F::BUFF | F::BOOST,
        WarriorFury => F::FURY | F::DPS_ASSIST | F::BEHIND | F::AOE | F::CC | F::BUFF | F::BOOST,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a warrior `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{WarriorArms, WarriorFury, WarriorProtection};
    use StrategyFlags as F;
    if flags.contains(F::ARMS) {
        return Some(WarriorArms);
    }
    if flags.contains(F::FURY) {
        return Some(WarriorFury);
    }
    if flags.contains(F::PROTECTION) {
        return Some(WarriorProtection);
    }
    None
}
