use crate::{Sel, Seq};
/// Protection Warrior behavior tree (Classic / Vanilla).
///
/// Tank priority (upstream `ProtectionWarriorStrategy::InitCombatTriggers`' relevances): survival
///   CDs → `lose aggro` Taunt / Mocking Blow → Demoralizing Shout (HIGH+6) → Shield Block (+5) →
///   Shield Slam (+4) → Revenge (+3) → `AoE` → Sunder Armor (+2) → Heroic Strike (+1) → Bloodrage
use crate::{
    data::spells::vanilla::warrior::{
        BATTLE_SHOUT, BLOODRAGE, CHARGE, CLEAVE, DEFENSIVE_STANCE, DEMORALIZING_SHOUT,
        FORM_BATTLE_STANCE, FORM_DEFENSIVE_STANCE, HEROIC_STRIKE, LAST_STAND, MOCKING_BLOW,
        REVENGE, SHIELD_BLOCK, SHIELD_SLAM, SHIELD_WALL, SUNDER_ARMOR, TAUNT, THUNDER_CLAP,
    },
    engine::{
        aura_helpers::{BATTLE_SHOUT_RANKS, DEMORALIZING_SHOUT_RANKS},
        bt::{
            Bt::{self, CastOnSelf, CastOnTarget, Cmp, InCombat, InShapeshift, Not},
            Op::{AtLeast, Below},
            Resource::{NearbyCount, SelfHealthPct, SelfRage},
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
        // NOTE: no super::boost() here — the shared warrior boost uses
        // Recklessness/Death Wish/Berserker Rage which require Berserker
        // Stance and always fail for protection warriors in Defensive Stance.
        // Bloodrage is already in the rotation below.
        //
        // Emergency survival CDs.
        Seq!(
            Cmp(SelfHealthPct, Below(20)),
            Sel!(CastOnSelf(SHIELD_WALL), CastOnSelf(LAST_STAND)),
        ),
        // Gap closer (Charge requires Battle Stance). Melee approach
        // handled by the `position_close` behaviour.
        Seq!(InShapeshift(FORM_BATTLE_STANCE), CastOnTarget(CHARGE)),
        Seq!(
            InCombat,
            Sel!(
                // Switch to Defensive Stance for Prot rotation.
                Seq!(
                    Not(Box::new(InShapeshift(FORM_DEFENSIVE_STANCE))),
                    CastOnSelf(DEFENSIVE_STANCE)
                ),
                // `lose aggro` → Taunt, Mocking Blow its fallback (Battle Stance only, so the form
                // filter drops it while this spec holds Defensive Stance).
                Seq!(
                    Bt::LoseAggro,
                    Sel!(CastOnTarget(TAUNT), CastOnTarget(MOCKING_BLOW)),
                ),
                // Demoralizing Shout on a target without it — threat on every mob in reach, the
                // spec's highest-relevance threat action.
                Seq!(
                    Bt::target_missing_any_rank(DEMORALIZING_SHOUT_RANKS),
                    CastOnTarget(DEMORALIZING_SHOUT),
                ),
                // Shield Block mitigation.
                CastOnSelf(SHIELD_BLOCK),
                // Core threat, by upstream relevance: Shield Slam, Revenge, Sunder Armor.
                CastOnTarget(SHIELD_SLAM),
                CastOnTarget(REVENGE),
                // Battle Shout upkeep after the core threat, so the first rage of a pull goes to
                // Shield Slam / Revenge (cast in the fight: the out-of-combat upkeep never had rage,
                // so 3% of online warriors carried it, Dec 10 2026).
                Seq!(
                    Bt::self_missing_any_rank(BATTLE_SHOUT_RANKS),
                    CastOnSelf(BATTLE_SHOUT)
                ),
                // AoE threat when multiple mobs. Thunder Clap is Battle Stance only (live: 11581,
                // `stances = 0x1_0000`) and this spec pins Defensive Stance above, so the form
                // filter drops it and the Sel falls through to Cleave. Kept for the day this spec
                // learns to stance-dance.
                Seq!(Cmp(NearbyCount, AtLeast(3)), CastOnTarget(THUNDER_CLAP)),
                Seq!(
                    Cmp(NearbyCount, AtLeast(2)),
                    Cmp(SelfRage, AtLeast(30)),
                    CastOnTarget(CLEAVE)
                ),
                CastOnTarget(SUNDER_ARMOR),
                CastOnTarget(HEROIC_STRIKE),
                // Bloodrage while HP is safe.
                Seq!(Cmp(SelfHealthPct, Below(30)).not(), CastOnSelf(BLOODRAGE)),
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockUnit, MockWorld};

    const MOB: u64 = 0xF130_0000_0000_0060;
    const HEALER: u64 = 51;

    /// A Defensive Stance warrior in combat with `MOB`, whose victim is `victim` (`None`: the
    /// warrior itself); the tick's casts.
    fn casts_with_mob_on(victim: Option<u64>) -> Vec<(u32, u64)> {
        let tree = build_tree::<MockWorld>(ActiveFsm::Combat);
        let mut owned = TestCtxOwned::new();
        let me = owned.interface.bot_self();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.health = 100;
        owned.snap.self_.max_health = 100;
        owned.snap.self_.in_combat = true;
        owned.snap.self_.current_target = MOB;
        owned.snap.self_.shapeshift_form = FORM_DEFENSIVE_STANCE;
        owned.interface.with_state(|s| {
            s.can_cast_default = true;
            s.has_los_default = true;
            s.units.insert(
                MOB,
                MockUnit {
                    is_alive: true,
                    health: 100,
                    max_health: 100,
                    current_target: victim.unwrap_or(me),
                    in_combat: true,
                    ..MockUnit::default()
                },
            );
        });
        let _ = tree.tick(&mut owned.ctx());
        owned
            .interface
            .events()
            .into_iter()
            .filter_map(|e| match e {
                MockEvent::CastSpell { spell, target } => Some((spell.raw(), target)),
                _ => None,
            })
            .collect()
    }

    /// `lose aggro`: a mob that turned on the healer is taunted back.
    #[test]
    fn a_mob_on_the_healer_is_taunted() {
        let casts = casts_with_mob_on(Some(HEALER));
        assert!(casts.contains(&(TAUNT.raw(), MOB)), "{casts:?}");
    }

    /// A mob already on the tank is not taunted; the rotation opens with Demoralizing Shout, the
    /// spec's highest-relevance threat action.
    #[test]
    fn a_mob_on_the_tank_gets_demoralizing_shout_not_taunt() {
        let casts = casts_with_mob_on(None);
        assert!(!casts.iter().any(|&(s, _)| s == TAUNT.raw()), "{casts:?}");
        assert!(
            casts
                .first()
                .is_some_and(|&(s, _)| s == DEMORALIZING_SHOUT.raw()),
            "{casts:?}"
        );
    }
}
