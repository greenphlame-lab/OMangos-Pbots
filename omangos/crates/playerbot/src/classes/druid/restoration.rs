use crate::{Sel, Seq};
/// Restoration Druid behavior tree (Classic / Vanilla).
///
/// Priority: Innervate (OOM) → Barkskin (damaged) → critical heals →
///   Tranquility (`AoE` panic) → `HoT` maintenance → damage (`offdps`)
use crate::{
    data::spells::vanilla::druid::{
        BARKSKIN, FAERIE_FIRE, HEALING_TOUCH, INNERVATE, INSECT_SWARM, MOONFIRE, REGROWTH,
        REJUVENATION, TRANQUILITY, WRATH,
    },
    engine::aura_helpers::{FAERIE_FIRE_RANKS, INSECT_SWARM_RANKS, MOONFIRE_RANKS},
    engine::bt::{
        Bt::{
            self, CastOnSelf, CastOnTarget, Cmp, GroupMembersBelow, HealInjuredParty, HealLowest,
            InCombat, IsClass, ResurrectParty,
        },
        Op::{AtLeast, Below},
        Resource::{AttackerCount, SelfHealthPct, SelfManaPct},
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
        // `co +boost` burst cooldowns (druid-wide list).
        super::boost(),
        // Rebirth (battle res) on a dead party member. Runs at the top of
        // the resto rotation so a combat wipe can still be partially
        // saved. `ResurrectParty` handles dead-target lookup, class
        // spell selection, and the in-combat allowance for Rebirth
        // specifically. It is also wired into the generic reactive
        // subtree as a fallback, but placing it here first gives the
        // resto druid priority over lower heal nodes when a teammate
        // has just died.
        Seq!(
            IsClass(crate::bot::state::PlayerClass::Druid),
            ResurrectParty
        ),
        // Innervate self when very low mana.
        Seq!(Cmp(SelfManaPct, Below(10)), CastOnSelf(INNERVATE)),
        // Barkskin when taking damage.
        Seq!(
            Cmp(SelfHealthPct, Below(40)),
            Cmp(AttackerCount, AtLeast(1)),
            CastOnSelf(BARKSKIN),
        ),
        // Critical heals.
        HealLowest(REGROWTH, 0.30),
        HealInjuredParty(REGROWTH, 0.30),
        HealLowest(HEALING_TOUCH, 0.35),
        HealInjuredParty(HEALING_TOUCH, 0.35),
        // Medium heals.
        HealLowest(REGROWTH, 0.60),
        HealInjuredParty(REGROWTH, 0.60),
        // Tranquility AoE (self-cast channel).
        Seq!(GroupMembersBelow(3, 0.60), CastOnSelf(TRANQUILITY)),
        // Rejuvenation HoT upkeep.
        HealInjuredParty(REJUVENATION, 0.90),
        HealLowest(REJUVENATION, 0.90),
        // Nobody needs a heal: damage (upstream `offdps`).
        offdps(),
    )
}

/// A restoration druid's damage below its heals: Faerie Fire, Insect Swarm and Moonfire kept up on
/// the target, then Wrath. Gated on [`crate::classes::offdps_gate`].
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/druid/DruidStrategy.cpp
/// `DruidOffdpsStrategy::InitCombatTriggers` (`faerie fire` +3, `insect swarm` +2, `moonfire` +1,
/// `wrath`).
fn offdps<W: World + 'static>() -> Bt<W> {
    Seq!(
        InCombat,
        crate::classes::offdps_gate(),
        Sel!(
            Seq!(
                Bt::target_missing_any_rank(FAERIE_FIRE_RANKS),
                CastOnTarget(FAERIE_FIRE),
            ),
            Seq!(
                Bt::target_missing_any_rank(INSECT_SWARM_RANKS),
                CastOnTarget(INSECT_SWARM),
            ),
            Seq!(
                Bt::target_missing_any_rank(MOONFIRE_RANKS),
                CastOnTarget(MOONFIRE),
            ),
            CastOnTarget(WRATH),
        ),
    )
}
