use crate::{Sel, Seq};
/// Fire Mage behavior tree (Classic / Vanilla).
///
/// Priority: Ice Block → Evocation → Counterspell → Fire Blast execute →
///   Scorch (build Fire Vulnerability stacks) → Fireball
use crate::{
    data::spells::vanilla::mage::{
        COUNTERSPELL, EVOCATION, FIRE_BLAST, FIREBALL, FLAMESTRIKE, ICE_BLOCK, SCORCH,
    },
    engine::bt::{
        Bt::{
            self, CastAoEOnTarget, CastOnSelf, CastOnTarget, Cmp, HasFocusTarget, InCombat,
            TargetIsCasting,
        },
        Op::{AtLeast, Below},
        Resource::{AoeClusterCount, SelfHealthPct, SelfManaPct, TargetHealthPct},
    },
    engine::macro_fsm::ActiveFsm,
};
use playerbot_world::{SpellId, World};

// Improved Scorch stacks: aura 22959, max 5 stacks.
const FIRE_VULNERABILITY: SpellId = SpellId(22959);
const FIRE_VULN_MAX: u8 = 5;

#[must_use]
pub fn build_tree<W: World + 'static>(fsm: ActiveFsm) -> Bt<W> {
    match fsm {
        ActiveFsm::Combat => combat_tree(),
        ActiveFsm::World | ActiveFsm::Dead => Bt::Noop,
    }
}

fn combat_tree<W: World + 'static>() -> Bt<W> {
    Sel!(
        // `co +boost` burst cooldowns (mage-wide list).
        super::boost(),
        // Positioning handled by the `position_ranged` behaviour.
        Seq!(Cmp(SelfHealthPct, Below(20)), CastOnSelf(ICE_BLOCK)),
        Seq!(
            // InCombat OR a deliberate focus target — opens with a cast on a
            // neutral quest mob (see frost.rs for the full rationale).
            Sel!(InCombat, HasFocusTarget),
            Sel!(
                // Mana gem first when low — instant, off the GCD, used before channeling Evocation.
                Seq!(Cmp(SelfManaPct, Below(20)), Bt::UseManaGem),
                // Evocation: low mana, channeled — only when not moving.
                Seq!(
                    Cmp(SelfManaPct, Below(15)),
                    Bt::IsMoving.not(),
                    CastOnSelf(EVOCATION),
                ),
                Seq!(TargetIsCasting, CastOnTarget(COUNTERSPELL)),
                // AoE: Flamestrike when 3+ attackers.
                Seq!(
                    Cmp(AoeClusterCount, AtLeast(3)),
                    CastAoEOnTarget(FLAMESTRIKE)
                ),
                Seq!(Cmp(TargetHealthPct, Below(20)), CastOnTarget(FIRE_BLAST)),
                // Scorch to stack Fire Vulnerability.
                Seq!(
                    Bt::target_aura_stacks_below(FIRE_VULNERABILITY, FIRE_VULN_MAX),
                    CastOnTarget(SCORCH),
                ),
                // Main nuke.
                CastOnTarget(FIREBALL),
                // Filler.
                CastOnTarget(SCORCH),
            ),
        ),
    )
}
