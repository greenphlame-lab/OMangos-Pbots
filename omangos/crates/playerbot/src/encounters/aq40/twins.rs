use super::super::{EncounterEvent, EncounterFsm};
use crate::encounters::bt::Bt::{self, IsMeleeDps, IsRanged};
use crate::{Sel, Seq};
/// The Twin Emperors (Vek'lor + Vek'nilash) — Temple of Ahn'Qiraj.
///
/// Vek'nilash is the melee twin; Vek'lor is the caster twin who casts a frontal
/// Arcane Burst that knocks back anyone meleeing him. So the role split is:
///   - **Melee DPS → Vek'nilash** (15275): safe to melee.
///   - **Ranged DPS → Vek'lor** (15276): hit him from range; don't melee him.
///     They also teleport-swap and heal each other when close — that tanking/spacing
///     is a raid-coordination job, not scripted here; this just keeps each role on
///     the right twin.
use playerbot_world::World;

#[derive(Clone, Debug, PartialEq)]
pub struct TwinsFsm {
    entry: u32,
    active: bool,
    done: bool,
}

impl TwinsFsm {
    #[must_use]
    pub fn new(entry: u32) -> Self {
        Self {
            entry,
            active: false,
            done: false,
        }
    }
}

impl<W: World + 'static> EncounterFsm<W> for TwinsFsm {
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
        self.entry
    }
    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            Some(Sel!(
                Seq!(
                    IsMeleeDps,
                    Bt::FocusNearestEntry(super::ENTRY_EMPEROR_VEKNILASH)
                ),
                Seq!(IsRanged, Bt::FocusNearestEntry(super::ENTRY_EMPEROR_VEKLOR)),
            ))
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
    fn melee_takes_veknilash() {
        const VEKNILASH: u64 = 75;
        let mut fsm = TwinsFsm::new(super::super::ENTRY_EMPEROR_VEKNILASH);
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
            MockWorld::new().with_nearby_entry(VEKNILASH, super::super::ENTRY_EMPEROR_VEKNILASH);
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Warrior,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Success);
        assert!(
            iface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(h) if *h == VEKNILASH)),
            "melee target the melee twin"
        );
    }

    #[test]
    fn ranged_takes_veklor() {
        const VEKLOR: u64 = 76;
        let mut fsm = TwinsFsm::new(super::super::ENTRY_EMPEROR_VEKLOR);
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
            MockWorld::new().with_nearby_entry(VEKLOR, super::super::ENTRY_EMPEROR_VEKLOR);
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
                .any(|e| matches!(e, MockEvent::Attack(h) if *h == VEKLOR)),
            "ranged target the caster twin"
        );
    }
}
