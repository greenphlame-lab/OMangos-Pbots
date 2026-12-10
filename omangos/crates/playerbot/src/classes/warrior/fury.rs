use crate::{Sel, Seq};
/// Fury Warrior behavior tree (Classic / Vanilla).
///
/// Priority: close gap → emergency fear → execute → bloodthirst → whirlwind → cleave/heroic strike
use crate::{
    data::spells::vanilla::warrior::{
        BATTLE_SHOUT, BERSERKER_RAGE, BERSERKER_STANCE, BLOODTHIRST, CHARGE, CLEAVE, EXECUTE,
        FORM_BATTLE_STANCE, FORM_BERSERKER_STANCE, HEROIC_STRIKE, INTERCEPT, INTIMIDATING_SHOUT,
        SUNDER_ARMOR, WHIRLWIND,
    },
    engine::{
        aura_helpers::BATTLE_SHOUT_RANKS,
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
        // Gap closers: Intercept (Berserker), Charge (Battle). Melee
        // approach handled by the `position_close` behaviour.
        Seq!(InShapeshift(FORM_BERSERKER_STANCE), CastOnTarget(INTERCEPT)),
        Seq!(InShapeshift(FORM_BATTLE_STANCE), CastOnTarget(CHARGE)),
        Seq!(
            InCombat,
            Sel!(
                // Switch to Berserker Stance for our core rotation.
                Seq!(
                    Not(Box::new(InShapeshift(FORM_BERSERKER_STANCE))),
                    CastOnSelf(BERSERKER_STANCE)
                ),
                // Emergency fear.
                Seq!(
                    Cmp(SelfHealthPct, Below(15)),
                    CastOnTarget(INTIMIDATING_SHOUT)
                ),
                // Execute.
                Seq!(Cmp(TargetHealthPct, Below(20)), CastOnTarget(EXECUTE)),
                // Battle Shout upkeep, cast in the fight where the bot has rage (the out-of-combat
                // upkeep never had any, so 3% of online warriors carried it, Dec 10 2026).
                Seq!(
                    Bt::self_missing_any_rank(BATTLE_SHOUT_RANKS),
                    CastOnSelf(BATTLE_SHOUT)
                ),
                // Core damage.
                CastOnTarget(BLOODTHIRST),
                CastOnTarget(WHIRLWIND),
                // Berserker Rage for fear immunity + rage generation.
                CastOnSelf(BERSERKER_RAGE),
                // Sunder Armor debuff — stacks to 5, low priority.
                CastOnTarget(SUNDER_ARMOR),
                // Rage dumps — only when pooled enough to not starve BT/WW.
                Seq!(
                    Cmp(SelfRage, AtLeast(50)),
                    Sel!(
                        Seq!(Cmp(NearbyCount, AtLeast(2)), CastOnTarget(CLEAVE)),
                        CastOnTarget(HEROIC_STRIKE),
                    )
                ),
            ),
        ),
    )
}
