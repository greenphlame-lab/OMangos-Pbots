/// Maexxna — Naxxramas, Spider Wing.
///
///   - **Frenzy** (28747): a haste-enrage at ~30% that hunters Tranquilizing
///     Shot off (Web Spray / Web Wrap themselves are unavoidable raid mechanics).
///   - **Maexxna Spiderling** (npc 17055): broodlings that swarm in — clear them.
use super::super::{EncounterEvent, EncounterFsm};
use crate::bot::state::PlayerClass;
use crate::encounters::bt::Bt::{self, CastOnTarget, IsClass};
use crate::{Sel, Seq};
use playerbot_world::{SpellId, World};

pub const AURA_FRENZY: SpellId = SpellId(28747);
const TRANQUILIZING_SHOT: SpellId = SpellId(19801);

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MaexxnaFsm {
    active: bool,
    done: bool,
}

impl<W: World + 'static> EncounterFsm<W> for MaexxnaFsm {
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
        super::ENTRY_MAEXXNA
    }
    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            Some(Sel!(
                Seq!(
                    IsClass(PlayerClass::Hunter),
                    Bt::target_has(AURA_FRENZY),
                    CastOnTarget(TRANQUILIZING_SHOT),
                ),
                Seq!(Bt::FocusNearestEntry(super::ENTRY_MAEXXNA_SPIDERLING)),
            ))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::{TestCtxOwned, make_encounter_ctx};
    use playerbot_world::BotRole;
    use playerbot_world::MockEvent;
    use playerbot_world::MockWorld;

    #[test]
    fn hunter_tranq_shots_frenzy() {
        let mut fsm = MaexxnaFsm::default();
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
        let mut iface = MockWorld::new().with_aura(AURA_FRENZY);
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.current_target = 100;
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Hunter,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Success);
        assert!(iface.events().iter().any(|e| matches!(
            e,
            MockEvent::CastSpell { spell, .. } if *spell == TRANQUILIZING_SHOT
        )));
    }

    #[test]
    fn focuses_spiderling() {
        const LING: u64 = 91;
        let mut fsm = MaexxnaFsm::default();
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
        let mut iface =
            MockWorld::new().with_nearby_entry(LING, super::super::ENTRY_MAEXXNA_SPIDERLING);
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
                .any(|e| matches!(e, MockEvent::Attack(h) if *h == LING))
        );
    }
}
