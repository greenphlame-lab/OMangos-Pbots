use super::super::{EncounterEvent, EncounterFsm};
use crate::encounters::bt::Bt::{self, IsMeleeDps};
use crate::{Sel, Seq};
/// High Priestess Jeklik — Zul'Gurub.
///
/// Two-stance fight. The bot-actionable part is the bat phase:
///   - Jeklik takes flight (out of melee reach) and summons **Frenzied
///     Bloodseeker Bat** (npc 14965) adds that dive the raid. While she is
///     airborne, melee can't touch her, so they clear the bats instead;
///     ranged keep shooting the boss.
///   - Charge / Sonic Burst / Bloodleech / her Great Heal are handled by the
///     server and the reactive interrupt layer (the heal is interruptible and
///     the boss is the current target).
use playerbot_world::World;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct JeklikFsm {
    active: bool,
    done: bool,
}

impl<W: World + 'static> EncounterFsm<W> for JeklikFsm {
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
        super::ENTRY_JEKLIK
    }
    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            // Melee kill bats when present (boss airborne / unreachable).
            // Falls through when no bats are up so melee hit Jeklik normally.
            Some(Sel!(Seq!(
                IsMeleeDps,
                Bt::FocusNearestEntry(super::ENTRY_BLOODSEEKER_BAT),
            )))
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
    fn melee_clears_bats() {
        const BAT: u64 = 80;
        let mut fsm = JeklikFsm::default();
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
            MockWorld::new().with_nearby_entry(BAT, super::super::ENTRY_BLOODSEEKER_BAT);
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Rogue,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Success);
        assert!(
            iface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(h) if *h == BAT))
        );
    }

    #[test]
    fn ranged_ignores_bats() {
        // Ranged keep DPSing the boss — the melee-only bat branch fails for them.
        const BAT: u64 = 80;
        let mut fsm = JeklikFsm::default();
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
            MockWorld::new().with_nearby_entry(BAT, super::super::ENTRY_BLOODSEEKER_BAT);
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
