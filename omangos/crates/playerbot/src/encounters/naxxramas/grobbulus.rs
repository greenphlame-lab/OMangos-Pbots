/// Grobbulus encounter — Naxxramas, Construct Wing.
///
/// Single-phase fight with one critical mechanic:
/// **Mutating Injection** (aura 28169): Applied to a random player.
/// The afflicted player MUST immediately run 20+ yards from the raid.
/// After ~10s the injection explodes, dealing `AoE` damage.
///
/// Additionally: Slime Spray (28157) frontal cone — tank keeps boss turned away.
///
/// Bot behavior (via `phase_bt`):
///   - Mutating Injection on self → flee 20yd from raid.
///   - Otherwise: normal rotation.
use super::super::{EncounterEvent, EncounterFsm};
use crate::Seq;
use crate::engine::bt::Bt::{self, MoveAwayFromRaid};
use playerbot_world::{SpellId, World};

pub const AURA_MUTATING_INJECTION: SpellId = SpellId(28169);
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_grobbulus.cpp`
/// [`SPELL_SLIME_SPRAY`] (:41) — the same id `naxxramas.rs` reacts to.
pub const SPELL_SLIME_SPRAY: SpellId = SpellId(28157);

#[derive(Clone, Debug, PartialEq, Default)]
pub struct GrobbolusFsm {
    active: bool,
    done: bool,
}

impl GrobbolusFsm {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl<W: World + 'static> EncounterFsm<W> for GrobbolusFsm {
    fn update(&mut self, event: &EncounterEvent, _boss_hp: f32, _time: u64) {
        match event {
            EncounterEvent::CombatStarted => self.active = true,
            EncounterEvent::UnitDied { victim: _ } => self.done = true,
            EncounterEvent::GroupWipe => {
                self.active = false;
            }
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
        super::ENTRY_GROBBULUS
    }

    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            Some(Seq!(
                Bt::self_has(AURA_MUTATING_INJECTION),
                MoveAwayFromRaid(20.0),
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
    use crate::encounters::EncounterEvent;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::{TestCtxOwned, make_encounter_ctx};
    use playerbot_world::BotRole;
    use playerbot_world::MockWorld;

    #[test]
    fn injection_flees() {
        let mut fsm = GrobbolusFsm::new();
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
        .expect("should have BT when active");
        let mut iface = MockWorld::new()
            .with_aura(AURA_MUTATING_INJECTION)
            .with_safe_pos();
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Rogue,
            BotRole::DPS,
        );
        assert!(matches!(bt.tick(&mut ctx), BtResult::Running));
    }

    #[test]
    fn no_injection_returns_failure() {
        let mut fsm = GrobbolusFsm::new();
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
        .expect("should have BT when active");
        let mut iface = MockWorld::new();
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Warrior,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Failure);
    }
}
