//! Pet management — revive, mend, summon, feed (Hunter/Warlock).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt::{
    self, FeedPet, HasPet, InCombat, IsClass, IsPetClass, MendPet, PetAlive, PetHealthBelow,
    PetUnhappy, RevivePet, SummonPet,
};
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `pet_care` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "pet_care",
        placements: &[(Tree::Maintenance, 130)],
        build: |_| Node::new(pet_subtree()),
    }
}

fn pet_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        IsPetClass,
        Sel!(
            // Revive a dead pet. Hunter Revive Pet is castable in combat (a
            // ~10s cast, but it beats waiting for the fight to end and losing
            // the pet's DPS/utility the whole time), so it is NOT gated on
            // being out of combat. Warlocks lose the pet entirely on death
            // (HasPet → false) and fall through to the summon branch below,
            // whose re-summon stays out-of-combat.
            Seq!(
                IsClass(crate::bot::state::PlayerClass::Hunter),
                HasPet,
                PetAlive.not(),
                RevivePet,
            ),
            // Heal a wounded pet (Hunter Mend Pet) below 40% health, in or out
            // of combat. upstream: PlayerBots CastMendPetAction. Throttled to the
            // ~10s heal-over-time period so it isn't recast every tick once the
            // HoT is already ticking.
            Seq!(
                IsClass(crate::bot::state::PlayerClass::Hunter),
                HasPet,
                PetAlive,
                PetHealthBelow(40),
                Bt::throttle(10_000, MendPet),
            ),
            // Summon pet if none.
            Seq!(HasPet.not(), InCombat.not(), SummonPet),
            // Feed unhappy pet (Hunter only).
            Seq!(
                IsClass(crate::bot::state::PlayerClass::Hunter),
                HasPet,
                PetAlive,
                PetUnhappy,
                InCombat.not(),
                Bt::throttle(30_000, FeedPet),
            ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::PlayerClass;
    use crate::encounters::EncounterEvent;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::{TestCtxOwned, make_encounter_ctx};
    use playerbot_world::BotRole;
    use playerbot_world::MockEvent;
    use playerbot_world::MockWorld;
    use playerbot_world::SpellId;

    /// Trivial always-active encounter so `make_encounter_ctx` is usable for a
    /// non-encounter subtree test.
    struct NoEnc;
    impl<W: playerbot_world::World + 'static> crate::encounters::EncounterFsm<W> for NoEnc {
        fn update(&mut self, _e: &EncounterEvent, _hp: f32, _t: u64) {}
        fn phase_id(&self) -> u32 {
            0
        }
        fn is_active(&self) -> bool {
            false
        }
        fn is_done(&self) -> bool {
            false
        }
        fn boss_entry(&self) -> u32 {
            0
        }
    }

    #[test]
    fn hunter_revives_dead_pet_in_combat() {
        let tree = pet_subtree();
        let mut iface = MockWorld::new().with_dead_pet();
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true; // mid-fight
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &NoEnc,
            PlayerClass::Hunter,
            BotRole::DPS,
        );
        assert_eq!(tree.tick(&mut ctx), BtResult::Success);
        assert!(
            iface.events().iter().any(|e| matches!(
                e,
                MockEvent::CastSpell {
                    spell: SpellId(982),
                    ..
                }
            )),
            "hunter casts Revive Pet (982) through the normal pipeline, in combat"
        );
    }

    #[test]
    fn hunter_mends_wounded_pet_in_combat() {
        // Arrange — a living pet (mock `pet_health_pct` defaults to 0%, i.e. < 40).
        let tree = pet_subtree();
        let mut iface = MockWorld::new().with_living_pet();
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true; // Mend Pet is not combat-gated

        // Act
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &NoEnc,
            PlayerClass::Hunter,
            BotRole::DPS,
        );
        let result = tree.tick(&mut ctx);

        // Assert
        assert_eq!(result, BtResult::Success);
        assert!(
            iface.events().iter().any(|e| matches!(
                e,
                MockEvent::CastSpell {
                    spell: SpellId(136),
                    ..
                }
            )),
            "hunter casts Mend Pet (136) on a wounded pet, even in combat"
        );
    }

    #[test]
    fn warlock_does_not_revive_in_combat() {
        // A warlock loses its pet on death (has_pet → false) and must re-summon,
        // which stays out-of-combat: no revive, no summon while fighting.
        let tree = pet_subtree();
        let mut iface = MockWorld::new(); // no pet
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.in_combat = true;
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &NoEnc,
            PlayerClass::Warlock,
            BotRole::DPS,
        );
        assert_eq!(tree.tick(&mut ctx), BtResult::Failure);
    }
}
