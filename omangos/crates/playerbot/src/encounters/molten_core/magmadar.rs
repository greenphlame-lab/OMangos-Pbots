/// Magmadar encounter — Molten Core.
///
/// Single-phase fight:
///   - Hunters: Tranquilizing Shot to remove Magmadar's Frenzy (enrage) —
///     the signature mechanic; the boss hits much harder while frenzied.
///   - Ranged/healers: stay > 30yd (Flame Buffet stacking debuff).
///   - Tanks: taunt after Panic fear breaks.
///   - Melee DPS: normal rotation.
use super::super::{EncounterEvent, EncounterFsm};
use crate::bot::state::PlayerClass;
use crate::encounters::bt::Bt::{
    self, CastOnTarget, IsClass, IsRanged, IsTank, MaintainRange, MoveAwayFromHazard,
    RegisterGoHazards, Taunt,
};
use crate::{Sel, Seq};
use playerbot_world::{SpellId, World};

/// Lava Bomb hazard game object (the burning ground patch). upstream: `MagmadarLavaBombTrigger`
/// = `CloseToGameObjectHazardTrigger(177704, 5.0f, …)`.
const GO_LAVA_BOMB: u32 = 177_704;
/// Stand-clear radius for the lava bomb. upstream: the trigger's `5.0f` hazard radius.
const LAVA_BOMB_RADIUS: f32 = 5.0;
/// How long a seen lava bomb is remembered as a hazard. upstream: the trigger's `60`-second duration.
const LAVA_BOMB_DURATION_MS: u64 = 60_000;

pub const SPELL_LAVA_BOMB: SpellId = SpellId(19411);
pub const AURA_PANIC: SpellId = SpellId(19408);
pub const AURA_FLAME_BUFFET: SpellId = SpellId(19634);
/// Magmadar's Frenzy (enrage) — removed by Tranquilizing Shot.
pub const AURA_FRENZY: SpellId = SpellId(19451);
const TRANQUILIZING_SHOT: SpellId = SpellId(19801);

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MagmadarFsm {
    active: bool,
    done: bool,
}

impl<W: World + 'static> EncounterFsm<W> for MagmadarFsm {
    fn update(&mut self, event: &EncounterEvent, _boss_hp: f32, _time: u64) {
        match event {
            EncounterEvent::CombatStarted => self.active = true,
            EncounterEvent::UnitDied { victim: _ } => self.done = true,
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
        super::ENTRY_MAGMADAR
    }

    fn phase_bt(&self, _fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        if self.active {
            Some(Sel!(
                // Reaction (all roles): remember every Lava Bomb's burning
                // ground patch, and if standing in one step clear of every
                // remembered patch — anyone in it takes heavy fire damage.
                // The register half caches the bombs (so they're avoided for
                // their whole duration even after they fade) and only fires the
                // move when the bot is inside one; both self-fail when clear, so
                // it's transparent. upstream: the `magmadar lava bomb` reaction
                // (`CloseToGameObjectHazardTrigger`) → `move away from hazard`.
                Seq!(
                    RegisterGoHazards(GO_LAVA_BOMB, LAVA_BOMB_RADIUS, LAVA_BOMB_DURATION_MS),
                    MoveAwayFromHazard,
                ),
                // Top priority: a hunter removes Magmadar's Frenzy with
                // Tranquilizing Shot (can_cast gates non-hunters / cooldown).
                Seq!(
                    IsClass(PlayerClass::Hunter),
                    Bt::target_has(AURA_FRENZY),
                    CastOnTarget(TRANQUILIZING_SHOT),
                ),
                Seq!(IsRanged, MaintainRange(30.0)),
                Seq!(IsTank, Taunt),
            ))
        } else {
            None
        }
    }
}
