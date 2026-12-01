/// Nefarian encounter — Blackwing Lair final boss.
///
/// 3-phase fight with the iconic Class Call mechanic.
///
/// Phase 1 (100% → 22%): Ground phase with Drakonid adds.
///   Nefarian periodically calls out a class, forcing debilitating effects:
///   - Priest Call (23401): Priests are silenced — stop casting.
///   - Mage Call (23410): Mages polymorph each other — flee from group.
///   - Warlock Call (23419): Warlocks channel — stop casting.
///   - Warrior Call (23397): Warriors stuck in Berserker Stance.
///   - Druid Call (23398): Druids forced into Cat Form.
///   - Paladin Call (23418): Paladins unequip weapons.
///   - Shaman Call (23425): Shaman totems pulse.
///   - Hunter Call (23409): Pets become uncontrollable.
///   - Rogue Call (23414): Rogues forced to Eviscerate.
///
/// Phase 2 (< 22%): Nefarian takes flight briefly, zombie drakonids spawn.
/// Phase 3: Nefarian lands, fight continues until death.
///
/// Bot behavior per state:
///   - Ground: check for class call auras, react accordingly.
///   - Air/Final: normal rotation (no class calls during transition).
use super::super::{EncounterEvent, EncounterFsm};
use crate::encounters::bt::Bt::{self, HoldPosition, IsMeleeDps, MoveAwayFromRaid, MoveToFlank};
use crate::{Sel, Seq};
use playerbot_world::{SpellId, World};

// ── Class Call spell IDs (auras applied to affected class) ───────────────

pub const WARRIOR_CALL: SpellId = SpellId(23397);
pub const DRUID_CALL: SpellId = SpellId(23398);
pub const PRIEST_CALL: SpellId = SpellId(23401);
pub const PALADIN_CALL: SpellId = SpellId(23418);
pub const SHAMAN_CALL: SpellId = SpellId(23425);
pub const MAGE_CALL: SpellId = SpellId(23410);
pub const WARLOCK_CALL: SpellId = SpellId(23419);
pub const HUNTER_CALL: SpellId = SpellId(23409);
pub const ROGUE_CALL: SpellId = SpellId(23414);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NefPhase {
    Idle,
    Ground,
    Air,
    FinalGround,
}

#[derive(Clone, Debug)]
pub struct NefarianFsm {
    pub phase: NefPhase,
    done: bool,
}

impl PartialEq for NefarianFsm {
    fn eq(&self, other: &Self) -> bool {
        self.phase == other.phase && self.done == other.done
    }
}

impl NefarianFsm {
    #[must_use]
    pub fn new() -> Self {
        Self {
            phase: NefPhase::Idle,
            done: false,
        }
    }
}

impl Default for NefarianFsm {
    fn default() -> Self {
        Self::new()
    }
}

fn nef_ground_bt<W: World + 'static>() -> Bt<W> {
    Sel!(
        // Priest Call: silenced — stop casting
        Seq!(Bt::self_has(PRIEST_CALL), HoldPosition),
        // Mage Call: polymorphing each other — flee from group
        Seq!(Bt::self_has(MAGE_CALL), MoveAwayFromRaid(20.0)),
        // Warlock Call: shadow bolts heal boss — stop casting
        Seq!(Bt::self_has(WARLOCK_CALL), HoldPosition),
        // Other class calls: handled by server/aura system, not bot logic.
        // Melee attack from the flank: Nefarian's Tail Lash stuns
        // anyone directly behind him, and his Cleave / Shadow Flame
        // hit the front, so the side is the only safe melee spot.
        Seq!(IsMeleeDps, MoveToFlank(5.0)),
    )
}

impl<W: World + 'static> EncounterFsm<W> for NefarianFsm {
    fn update(&mut self, event: &EncounterEvent, boss_hp: f32, _time: u64) {
        if self.done {
            return;
        }

        match event {
            EncounterEvent::CombatStarted => {
                self.phase = NefPhase::Ground;
            }
            EncounterEvent::UnitDied { .. } => {
                self.done = true;
            }
            EncounterEvent::GroupWipe => {
                self.phase = NefPhase::Idle;
            }
            EncounterEvent::None => {
                if self.phase == NefPhase::Ground && boss_hp < 0.22 {
                    self.phase = NefPhase::Air;
                } else if self.phase == NefPhase::Air && boss_hp < 0.20 {
                    self.phase = NefPhase::FinalGround;
                }
            }
            _ => {}
        }
    }

    fn phase_id(&self) -> u32 {
        match self.phase {
            NefPhase::Idle => 0,
            NefPhase::Ground => 1,
            NefPhase::Air => 2,
            NefPhase::FinalGround => 3,
        }
    }

    fn is_active(&self) -> bool {
        self.phase != NefPhase::Idle
    }
    fn is_done(&self) -> bool {
        self.done
    }
    fn boss_entry(&self) -> u32 {
        super::ENTRY_NEFARIAN
    }

    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        match self.phase {
            NefPhase::Ground | NefPhase::FinalGround => Some(nef_ground_bt()),
            _ => None,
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
    fn priest_call_holds_position() {
        let mut fsm = NefarianFsm::new();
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
        .expect("ground phase should have BT");
        let mut iface = MockWorld::new().with_aura(PRIEST_CALL);
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Priest,
            BotRole::HEAL,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Success);
    }

    #[test]
    fn mage_call_flees() {
        let mut fsm = NefarianFsm::new();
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
        .expect("ground phase should have BT");
        let mut iface = MockWorld::new().with_aura(MAGE_CALL).with_safe_pos();
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Mage,
            BotRole::DPS,
        );
        assert!(matches!(bt.tick(&mut ctx), BtResult::Running));
    }

    #[test]
    fn no_call_returns_failure() {
        // Caster with no class-call and no target → nothing to do.
        let mut fsm = NefarianFsm::new();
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
        .expect("ground phase should have BT");
        let mut iface = MockWorld::new();
        let mut owned = TestCtxOwned::new();
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Priest,
            BotRole::HEAL,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Failure);
    }

    #[test]
    fn melee_with_no_call_moves_to_flank() {
        // No class-call on a melee DPS → it positions on Nefarian's flank
        // (out of the rear Tail Lash and the front cleave/breath).
        let mut fsm = NefarianFsm::new();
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
        .expect("ground phase should have BT");
        let mut iface = MockWorld::new();
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.current_target = 100; // Nefarian
        let mut ctx = make_encounter_ctx(
            &mut owned,
            &mut iface,
            &fsm,
            PlayerClass::Warrior,
            BotRole::DPS,
        );
        assert_eq!(bt.tick(&mut ctx), BtResult::Running);
    }

    #[test]
    fn no_bt_during_air_phase() {
        let mut fsm = NefarianFsm::new();
        fsm.phase = NefPhase::Air;
        assert!(
            crate::encounters::EncounterFsm::<playerbot_world::MockWorld>::phase_bt(
                &fsm,
                crate::engine::macro_fsm::ActiveFsm::Combat
            )
            .is_none()
        );
    }
}
