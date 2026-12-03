use playerbot_world::World;
pub mod assassination;
pub mod combat;
pub mod poisons;
pub mod subtlety;

use crate::{
    Sel, Seq,
    bot::settings::StrategyFlags,
    bot::state::PlayerSpec,
    data::spells::vanilla::rogue::{ADRENALINE_RUSH, BLADE_FLURRY, COLD_BLOOD, GARROTE, STEALTH},
    engine::{
        aura_helpers::STEALTH_RANKS,
        bt::{
            Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat, StrategyEnabled},
            Op::Below,
            Resource::TargetDistance,
        },
        macro_fsm::ActiveFsm,
    },
    noncombat::GroupBuff,
};

const BUFFS: &[GroupBuff] = &[];

/// `co +boost` burst subtree — rogue offensive cooldowns.
///
/// Each cast is gated on the bot not already carrying that buff — the reference wires all three
/// through `RogueBoostBuffTrigger`, a `BoostTrigger` and so a `BuffTrigger`, whose `IsActive` is
/// `!ai->HasAura(spell, target)`. Without the gate this subtree, the first child of every rogue
/// spec's combat `Sel!`, succeeds while the buff is up and the rogue rotation never runs.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
/// `BuffTrigger::IsActive`, driving `RogueAiObjectContext`'s "adrenaline rush" / "blade flurry"
/// `RogueBoostBuffTrigger` creators.
#[must_use]
pub fn boost<W: World + 'static>() -> Bt<W> {
    Seq!(
        StrategyEnabled(StrategyFlags::BOOST),
        InCombat,
        Sel!(
            Seq!(
                Bt::self_missing(ADRENALINE_RUSH),
                CastOnSelf(ADRENALINE_RUSH)
            ),
            Seq!(Bt::self_missing(BLADE_FLURRY), CastOnSelf(BLADE_FLURRY)),
            Seq!(Bt::self_missing(COLD_BLOOD), CastOnSelf(COLD_BLOOD)),
        ),
    )
}

/// Pre-combat stealth approach + opener, shared by every rogue spec.
///
/// While the `STEALTH` strategy is enabled and the bot is not yet in
/// combat, slip into Stealth once within close approach range (25 yd) of the
/// combat target — never while pathing across a zone from far away — and
/// once behind the target in melee range, open with Garrote. The instant
/// opener fires before the first auto-swing (which only starts its
/// ~weapon-speed timer on engage), breaks stealth, and hands off to the
/// spec rotation on the following (now in-combat) tick.
fn stealth_approach<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat.not(),
        StrategyEnabled(StrategyFlags::STEALTH),
        Sel!(
            // Only enter Stealth once within 25 yd of the target so rogues run at full speed while
            // pathing toward distant mobs instead of crawling across the zone in Stealth.
            Seq!(
                Cmp(TargetDistance, Below(25)),
                Bt::self_missing_any_rank(STEALTH_RANKS),
                CastOnSelf(STEALTH)
            ),
            // Stealthed, behind the target and in melee range — open with
            // Garrote (can_cast gates on the stealth aura + facing + range).
            CastOnTarget(GARROTE),
        ),
    )
}

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm, spec: PlayerSpec) -> Bt<W> {
    use PlayerSpec::{RogueAssassination, RogueCombat, RogueSubtlety};
    let spec_tree = match spec {
        RogueAssassination => assassination::build_tree(fsm),
        RogueCombat => combat::build_tree(fsm),
        RogueSubtlety => subtlety::build_tree(fsm),
        _ => unreachable!("non-rogue spec passed to rogue::build_tree"),
    };
    // The Combat FSM also covers the stealthed approach before the first
    // hit, so prepend the shared stealth opener ahead of the spec rotation;
    // it falls through (Failure) the moment the bot is in combat.
    match fsm {
        ActiveFsm::Combat => Sel!(stealth_approach(), spec_tree),
        ActiveFsm::World | ActiveFsm::Dead => spec_tree,
    }
}

#[must_use]
pub fn buffs(_spec: PlayerSpec) -> &'static [GroupBuff] {
    BUFFS
}

/// Per-spec default combat strategy flags (`PlayerBots` `AiFactory.cpp` rogue branch).
#[must_use]
pub fn default_strategies(spec: PlayerSpec) -> StrategyFlags {
    use PlayerSpec::{RogueAssassination, RogueCombat, RogueSubtlety};
    use StrategyFlags as F;
    let common = F::DPS_ASSIST
        | F::AOE
        | F::CLOSE
        | F::CC
        | F::BEHIND
        | F::STEALTH
        | F::POISONS
        | F::BUFF
        | F::BOOST;
    match spec {
        RogueAssassination => F::ASSASSINATION | common,
        RogueCombat => F::ROGUE_COMBAT | common,
        RogueSubtlety => F::SUBTLETY | common,
        _ => F::NONE,
    }
}

/// Reverse-map strategy flags to a rogue `PlayerSpec`.
#[must_use]
pub fn spec_from_flags(flags: StrategyFlags) -> Option<PlayerSpec> {
    use PlayerSpec::{RogueAssassination, RogueCombat, RogueSubtlety};
    use StrategyFlags as F;
    if flags.contains(F::ASSASSINATION) {
        return Some(RogueAssassination);
    }
    if flags.contains(F::ROGUE_COMBAT) {
        return Some(RogueCombat);
    }
    if flags.contains(F::SUBTLETY) {
        return Some(RogueSubtlety);
    }
    None
}
