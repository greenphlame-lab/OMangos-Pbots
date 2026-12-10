use crate::{Sel, Seq};
/// Arms Warrior behavior tree (Classic / Vanilla).
///
/// Priority: charge/stick → emergency Intimidating Shout → Execute → Overpower
///   → Mortal Strike → Whirlwind → Heroic Strike → Rend → Battle Shout upkeep
use crate::{
    data::spells::vanilla::warrior::{
        BATTLE_SHOUT, BATTLE_STANCE, CHARGE, CLEAVE, EXECUTE, FORM_BATTLE_STANCE, HEROIC_STRIKE,
        INTIMIDATING_SHOUT, MORTAL_STRIKE, OVERPOWER, REND, SUNDER_ARMOR, WHIRLWIND,
    },
    engine::{
        aura_helpers::{BATTLE_SHOUT_RANKS, REND_RANKS},
        bt::{
            Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat, InShapeshift, Not},
            Op::{AtLeast, Below},
            Resource::{NearbyCount, SelfHealthPct, SelfRage, TargetHealthPct},
        },
        macro_fsm::ActiveFsm,
    },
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
        // `co +boost` burst cooldowns (warrior-wide list).
        super::boost(),
        // Gap closer: Charge in Battle Stance. Melee approach is handled
        // by the `position_close` behaviour (StrategyFlags::CLOSE).
        Seq!(InShapeshift(FORM_BATTLE_STANCE), CastOnTarget(CHARGE)),
        // In-combat rotation.
        Seq!(
            InCombat,
            Sel!(
                // Switch to Battle Stance for Arms rotation.
                Seq!(
                    Not(Box::new(InShapeshift(FORM_BATTLE_STANCE))),
                    CastOnSelf(BATTLE_STANCE)
                ),
                // Emergency fear at very low HP.
                Seq!(
                    Cmp(SelfHealthPct, Below(15)),
                    CastOnTarget(INTIMIDATING_SHOUT)
                ),
                // Execute on low-HP target.
                Seq!(Cmp(TargetHealthPct, Below(20)), CastOnTarget(EXECUTE)),
                // Battle Shout upkeep, cast in the fight where the bot has rage (the out-of-combat
                // upkeep never had any, so 3% of online warriors carried it, Dec 10 2026).
                Seq!(
                    Bt::self_missing_any_rank(BATTLE_SHOUT_RANKS),
                    CastOnSelf(BATTLE_SHOUT)
                ),
                // Overpower proc (server gates via can_cast).
                CastOnTarget(OVERPOWER),
                // Core damage.
                CastOnTarget(MORTAL_STRIKE),
                // Whirlwind is Berserker Stance only (live: 1680, `stances = 0x4_0000`) and this
                // spec pins Battle Stance above, so the form filter drops it and the Sel falls
                // straight through. Kept because it is where Whirlwind belongs the day this spec
                // learns to stance-dance; it costs nothing until then.
                CastOnTarget(WHIRLWIND),
                // AoE: Cleave when 2+ nearby.
                Seq!(
                    Cmp(NearbyCount, AtLeast(2)),
                    Cmp(SelfRage, AtLeast(30)),
                    CastOnTarget(CLEAVE)
                ),
                CastOnTarget(HEROIC_STRIKE),
                // Sunder Armor debuff — stacks to 5, low priority.
                CastOnTarget(SUNDER_ARMOR),
                // Bleed upkeep.
                Seq!(Bt::target_missing_any_rank(REND_RANKS), CastOnTarget(REND)),
            ),
        ),
        // Out-of-combat: maintain Battle Shout.
        Seq!(
            InCombat.not(),
            Bt::self_missing_any_rank(BATTLE_SHOUT_RANKS),
            CastOnSelf(BATTLE_SHOUT),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::make_test_ctx;

    #[test]
    fn tree_builds_and_runs() {
        let tree = build_tree(ActiveFsm::Combat);
        let mut owned = make_test_ctx();
        let _ = tree.tick(&mut owned.ctx());
    }

    #[test]
    fn world_tree_is_noop() {
        let tree = build_tree::<playerbot_world::MockWorld>(ActiveFsm::World);
        assert!(matches!(tree, Bt::Noop));
    }
}
