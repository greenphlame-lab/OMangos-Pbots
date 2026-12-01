//! The live persistent-area (`SPELL_EFFECT_PERSISTENT_AREA_AURA`) record and its tick predicates,
//! relocated verbatim from [`super`](super).
//!
//! Byte-identical move — the struct, doc comments, and `upstream:` provenance tags are carried
//! unchanged; the struct's fields are widened to `pub(crate)` so the tick handlers on `MapState`
//! (which stay in `world.rs`) keep constructing and reading it.

use std::collections::HashSet;

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::Position;

use super::geometry::distance_3d;

/// A live `SPELL_EFFECT_PERSISTENT_AREA_AURA` ground effect — the server-side `DynamicObject`
/// of Blizzard, Rain of Fire, Hurricane, Volley, Flare and the like. Every update it re-collects
/// the units standing in its radius and puts its slot's `PersistentAreaAura` on each — the periodic
/// damage of a damage `AoE` as surely as a ground buff/debuff — which then ticks on that unit's own
/// clock, exactly like the reference dynobject's `Update` driving
/// `DynamicObjectUpdater::VisitHelper` over the cell.
///
/// Held as a sibling map on [`MapState`] rather than an [`Entity`] variant: the persistent area is a
/// pure server-side ticker with no AI and no movement; its client visual is the dynamic object
/// registered under the same guid in the dynobject registry. Modelling it as an entity would force
/// it through the creature/gameobject grid plumbing it never uses. One exists per
/// persistent-area slot of a cast, each carrying its own `eff_index`.
///
/// upstream: `DynamicObject` (`DynamicObject.cpp` `Create`/`Update`) + `PersistentAreaAura`.
pub(crate) struct PersistentArea {
    /// The originating spell (its school, dmg-class and effect data drive every tick).
    pub(crate) spell: u32,
    /// The effect slot that carried `SPELL_EFFECT_PERSISTENT_AREA_AURA` — the slot whose
    /// `apply_aura`/`base_points`/`amplitude`/`radius_index` this area ticks. upstream:
    /// `DynamicObject::m_effIndex`.
    pub(crate) eff_index: usize,
    /// Who cast it: the source of the damage/aura, the polarity anchor, and the `LoS` origin's owner.
    /// upstream: `DynamicObject::GetCasterGuid`.
    pub(crate) caster: ObjectGuid,
    /// The fixed ground point the area is anchored on (the cast's dest, else the target's spot at
    /// cast time). upstream: the dynobject's `Relocate`d position.
    pub(crate) center: Position,
    /// The area's reach. upstream: `DynamicObject::m_radius`.
    pub(crate) radius: f32,
    /// When the whole effect expires and is torn down. upstream: `DynamicObject::m_aliveTime`.
    pub(crate) ends_at: Instant,
    /// Units the area currently affects. A unit that leaves the radius is dropped (and the slot's
    /// aura removed from it), so a return is a fresh entry, matching `PersistentAreaAura::Update`'s self-removal +
    /// `DynamicObject::RemoveAffected` on a target that walked out of range.
    /// upstream: `DynamicObject::m_affected`.
    pub(crate) affected: HashSet<ObjectGuid>,
    /// Whether the effect assists (a friendly ground buff) or attacks (a damage/debuff `AoE`) — the
    /// polarity that decides who the per-tick target filter admits. upstream:
    /// `DynamicObject::m_positive` / `DynamicObjectUpdater::i_positive`.
    pub(crate) positive: bool,
    /// The slot's enumerator: `EffectImplicitTargetB`, else `EffectImplicitTargetA`. The script-AoE
    /// enumerator (`TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC`) has no polarity, so the filter skips
    /// the assist/attack check for it. upstream: `DynamicObject::m_target`, set from
    /// `Spell::EffectPersistentAA`'s `SpellTarget`.
    pub(crate) target_mode: u32,
    /// The cast's effect value for this slot — rolled once, through the caster's
    /// `SPELLMOD_ALL_EFFECTS` — that every `PersistentAreaAura` the object puts on a unit is built
    /// from, so all the units in one field take the same amount. upstream:
    /// `DynamicObject::m_damage`, from `Spell::EffectPersistentAA`'s `damage`.
    pub(crate) damage: u32,
}

/// Whether a unit at `position` falls inside a persistent area of the given `radius` centered on
/// `center`, after the player-vs-creature combat-reach widening (`reach_pad`). A full 3-D distance,
/// so a target on a ledge above/below the ground point is excluded. upstream: `VisitHelper`'s
/// `GetDistance(target, DIST_CALC_NONE) > radius²` after the `radius += GetCombatReach()` pad.
pub(crate) fn persistent_within_radius(
    center: &Position,
    position: &Position,
    radius: f32,
    reach_pad: f32,
) -> bool {
    distance_3d(center, position) <= radius + reach_pad
}

/// Whether persistent-area slot `slot` of `spell` puts an aura on the units it reaches — every slot
/// does, the damage slot's `SPELL_AURA_PERIODIC_DAMAGE` included: each unit holds the slot's
/// `PersistentAreaAura`, ticking on its own clock. Only a slot naming no aura applies nothing.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:267-293, a `PersistentAreaAura` for every slot)
pub(crate) fn persistent_slot_holds_aura(
    spell: &crate::spells::SpellTemplate,
    slot: usize,
) -> bool {
    spell.apply_aura.get(slot).copied().unwrap_or(0) != 0
}

/// Whether a persistent area has reached its end time. The object re-collects its radius on every
/// update until then; the update that finds it expired still visits once, then deletes it.
/// upstream: `DynamicObject::Update` (`m_aliveTime < GetCurrentClockTime()` → `deleteThis`, after
/// the visit).
pub(crate) fn persistent_area_expired(now: Instant, ends_at: Instant) -> bool {
    now >= ends_at
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A bare position at (x, y, z) with default map/zone/orientation.
    fn at(x: f32, y: f32, z: f32) -> Position {
        Position {
            map: 0,
            zone: 0,
            x,
            y,
            z,
            orientation: 0.0,
        }
    }

    #[test]
    fn persistent_area_membership_is_a_full_3d_radius_check() {
        let center = at(0.0, 0.0, 0.0);

        // A unit inside the horizontal radius is in.
        assert!(persistent_within_radius(
            &center,
            &at(3.0, 4.0, 0.0),
            6.0,
            0.0
        ));
        // The same horizontal distance but separated vertically (a ledge) falls out.
        assert!(!persistent_within_radius(
            &center,
            &at(3.0, 4.0, 9.0),
            6.0,
            0.0
        ));
        // Just outside the radius is out — until the combat-reach pad widens it back in.
        assert!(!persistent_within_radius(
            &center,
            &at(7.0, 0.0, 0.0),
            6.0,
            0.0
        ));
        assert!(persistent_within_radius(
            &center,
            &at(7.0, 0.0, 0.0),
            6.0,
            2.0
        ));
    }

    #[test]
    fn persistent_area_expires_at_its_end_time() {
        let start = Instant::now();
        let ends_at = start + Duration::from_secs(8);

        assert!(
            !persistent_area_expired(start, ends_at),
            "a live area is not expired"
        );
        assert!(
            persistent_area_expired(ends_at, ends_at),
            "the area expires once now reaches its end time"
        );
    }
}
