use super::super::{EncounterEvent, EncounterFsm};
use crate::encounters::bt::Bt;
use crate::{Sel, Seq};
/// Gluth — Naxxramas, Construct Wing. A steady stream of **Zombie Chow** (npc
/// 16360) shambles toward Gluth; any that reach him are devoured to heal him,
/// so they must be killed (or kited/Decimated) on the way in. Focus the chow.
use playerbot_world::World;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct GluthFsm {
    active: bool,
    done: bool,
}

impl<W: World + 'static> EncounterFsm<W> for GluthFsm {
    fn update(&mut self, event: &EncounterEvent, _boss_hp: f32, _time: u64) {
        match event {
            EncounterEvent::CombatStarted => self.active = true,
            EncounterEvent::UnitDied { .. } => self.done = true,
            EncounterEvent::GroupWipe => self.active = false,
            _ => {}
        }
    }
    fn phase_id(&self) -> u32 {
        u32::from(self.active)
    }
    fn is_active(&self) -> bool {
        self.active
    }
    fn is_done(&self) -> bool {
        self.done
    }
    fn boss_entry(&self) -> u32 {
        super::ENTRY_GLUTH
    }
    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            Some(Sel!(Seq!(Bt::FocusNearestEntry(super::ENTRY_ZOMBIE_CHOW))))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::PlayerClass;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::{TestCtxOwned, make_encounter_ctx};
    use playerbot_world::BotRole;
    use playerbot_world::MockEvent;
    use playerbot_world::MockWorld;

    #[test]
    fn focuses_zombie_chow() {
        const CHOW: u64 = 94;
        let mut fsm = GluthFsm::default();
        crate::encounters::EncounterFsm::<playerbot_world::MockWorld>::update(
            &mut fsm,
            &EncounterEvent::CombatStarted,
            1.0,
            0,
        );
        let bt = crate::encounters::EncounterFsm::<playerbot_world::MockWorld>::phase_bt(
            &fsm,
            crate::engine::macro_fsm::ActiveFsm::Combat,
        )
        .expect("active phase exposes a BT");
        let mut iface = MockWorld::new().with_nearby_entry(CHOW, super::super::ENTRY_ZOMBIE_CHOW);
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Mage,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Success);
        assert!(
            iface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(h) if *h == CHOW))
        );
    }

    #[test]
    fn no_chow_returns_failure() {
        let mut fsm = GluthFsm::default();
        crate::encounters::EncounterFsm::<playerbot_world::MockWorld>::update(
            &mut fsm,
            &EncounterEvent::CombatStarted,
            1.0,
            0,
        );
        let bt = crate::encounters::EncounterFsm::<playerbot_world::MockWorld>::phase_bt(
            &fsm,
            crate::engine::macro_fsm::ActiveFsm::Combat,
        )
        .expect("active phase exposes a BT");
        let mut iface = MockWorld::new();
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Mage,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Failure);
    }
}
