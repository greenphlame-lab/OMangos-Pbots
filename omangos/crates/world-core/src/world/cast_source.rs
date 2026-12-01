//! A cast's source location, apart from its casting object: `SpellCastTargets::m_srcPos` under
//! `TARGET_FLAG_SOURCE_LOCATION`.
//!
//! Most casts carry none, and their `PUSH_SRC_CENTER` spheres (`TARGET_ENUM_UNITS_*_AOE_AT_SRC_LOC`)
//! and `TARGET_LOS_SRC` sight tests then measure from the casting object. Upstream sets one apart
//! from the caster in a handful of places, which this module ports:
//!
//! * an aura's periodic trigger whose spell carries the flag takes its target's position (or, with
//!   none, its caster's) — `Aura::CastTriggeredSpell`, which sets the destination the same way;
//! * `Unit::CastSpell(x, y, z)` of a spell carrying the flag takes the point;
//! * a dbscript `SCRIPT_COMMAND_CAST_SPELL` of such a spell takes the script's source.
//!
//! `TARGET_LOCATION_CASTER_SRC` overrides whatever source the cast carries with the casting
//! object's own spot as `Spell::SetTargetMap` walks the effects in order, so a sphere after such a
//! mode measures from the casting object again.
//!
//! The source rides [`super::cast_state::CastState::sources`], keyed by the casting unit and set
//! only for the duration of the cast that carries it ([`MapState::execute_triggered_at_points`]).
//!
//! upstream: classic/src/game/Spells/Spell.h `SpellCastTargets` (`m_srcPos`, `setSource`),
//! `SpellNotifierCreatureAndPlayer` (`PUSH_SRC_CENTER`); classic/src/game/Spells/Spell.cpp
//! `Spell::SetTargetMap` (`TARGET_LOCATION_CASTER_SRC`, :2407-2413), `Spell::CheckTarget`
//! (`TARGET_LOS_SRC`, :7026-7030)

use shared::ObjectGuid;

use super::MapState;
use crate::spells::{self, SpellTemplate};

/// A point on the map.
pub(super) type Point = (f32, f32, f32);

/// The points a cast's target block carries apart from its units: `SpellCastTargets::m_destPos`
/// under `TARGET_FLAG_DEST_LOCATION` and `m_srcPos` under `TARGET_FLAG_SOURCE_LOCATION`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct CastPoints {
    /// The destination, if the block carries one.
    pub(super) dest: Option<Point>,
    /// The source location, if the block carries one.
    pub(super) source: Option<Point>,
}

/// `TARGET_LOCATION_CASTER_SRC`. upstream: classic/src/game/Spells/SpellTargetDefines.h (:46)
const TARGET_LOCATION_CASTER_SRC: u32 = 22;

/// `Unit::CastSpell(x, y, z)`'s target block for `spell`: the point is the destination when the
/// spell's `Targets` carry `TARGET_FLAG_DEST_LOCATION`, the source when they carry
/// `TARGET_FLAG_SOURCE_LOCATION`, and the destination when they carry neither. Answers
/// `(destination, source)`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell(float x, float y, float z, …)`
/// (:1620-1627)
pub(super) fn point_cast_targets(
    spell: &SpellTemplate,
    point: Point,
) -> (Option<Point>, Option<Point>) {
    let dest = spell.targets & spells::TARGET_FLAG_DEST_LOCATION != 0;
    let source = spell.targets & spells::TARGET_FLAG_SOURCE_LOCATION != 0;
    ((dest || !source).then_some(point), source.then_some(point))
}

/// Whether `TARGET_LOCATION_CASTER_SRC` has reset the cast's source to the casting object by the
/// time `Spell::SetTargetMap` fills effect `slot`'s `which` side: a slot before it names the mode
/// on either side, or this slot's A side does and `which` is B.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (each effect's A, then its
/// B) over `Spell::SetTargetMap` (`TARGET_LOCATION_CASTER_SRC`, :2407-2413)
fn source_reset_before(spell: &SpellTemplate, slot: usize, target_b: bool) -> bool {
    let names =
        |modes: &[u32; 3], index: usize| modes.get(index) == Some(&TARGET_LOCATION_CASTER_SRC);
    (0..slot).any(|index| {
        spell.effect.get(index).copied().unwrap_or(0) != 0
            && (names(&spell.implicit_target_a, index) || names(&spell.implicit_target_b, index))
    }) || (target_b && names(&spell.implicit_target_a, slot))
}

impl MapState {
    /// The source point effect `slot`'s `which` side measures from: the source the cast carries,
    /// unless `TARGET_LOCATION_CASTER_SRC` has reset it to the casting object; `None` for the
    /// casting object's own spot.
    pub(super) fn cast_source_point(
        &self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        slot: usize,
        target_b: bool,
    ) -> Option<Point> {
        let point = self.sim.cast.sources.get(&caster).copied()?;
        (!source_reset_before(spell, slot, target_b)).then_some(point)
    }

    /// A triggered cast of `spell_id` by `caster` at `target` carrying `dest` and `source` — each
    /// set for this cast alone and the caster's previous ones restored after, as every nested
    /// cast's are. The cast names `target` unless the caller marked it otherwise
    /// ([`super::cast_state::mark_next_cast_at_unit_by_default`]). Answers whether the cast went off.
    pub(super) fn execute_triggered_at_points(
        &mut self,
        caster: ObjectGuid,
        spell_id: u32,
        target: ObjectGuid,
        dest: Option<Point>,
        source: Option<Point>,
    ) -> bool {
        self.with_cast_points(caster, CastPoints { dest, source }, |world| {
            super::cast_state::mark_next_cast_at_unit_by_default(world);
            super::cast_state::execute_cast_reporting(
                world, caster, spell_id, target, 0, None, None, true,
            )
        })
    }

    /// Runs `cast` with `points` as `caster`'s cast destination and source — each set for this cast
    /// alone, and the caster's previous ones restored after, as every nested cast's are.
    pub(super) fn with_cast_points<R>(
        &mut self,
        caster: ObjectGuid,
        points: CastPoints,
        cast: impl FnOnce(&mut Self) -> R,
    ) -> R {
        // A fresh `SpellCastTargets`: what an outer cast by the same caster carries is not this
        // cast's.
        let previous_dest = match points.dest {
            Some(point) => self.sim.cast.dests.insert(caster, point),
            None => self.sim.cast.dests.remove(&caster),
        };
        let previous_source = match points.source {
            Some(point) => self.sim.cast.sources.insert(caster, point),
            None => self.sim.cast.sources.remove(&caster),
        };
        let result = cast(self);
        match previous_dest {
            Some(point) => self.sim.cast.dests.insert(caster, point),
            None => self.sim.cast.dests.remove(&caster),
        };
        match previous_source {
            Some(point) => self.sim.cast.sources.insert(caster, point),
            None => self.sim.cast.sources.remove(&caster),
        };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{TARGET_LOCATION_CASTER_SRC, point_cast_targets, source_reset_before};
    use crate::spells::{self, SpellTemplate};

    /// `CastSpell(x, y, z)`: the point is the destination for a dest-flagged spell, the source for
    /// a source-flagged one, both for a spell carrying both, and the destination for one carrying
    /// neither. upstream: classic/src/game/Entities/Unit.cpp (:1620-1627)
    #[test]
    fn a_point_cast_puts_the_point_where_the_spells_targets_ask() {
        let point = (1.0, 2.0, 3.0);
        let with = |targets: u32| {
            let mut spell = SpellTemplate::test_zeroed();
            spell.targets = targets;
            point_cast_targets(&spell, point)
        };
        assert_eq!(with(spells::TARGET_FLAG_DEST_LOCATION), (Some(point), None));
        assert_eq!(
            with(spells::TARGET_FLAG_SOURCE_LOCATION),
            (None, Some(point))
        );
        assert_eq!(
            with(spells::TARGET_FLAG_DEST_LOCATION | spells::TARGET_FLAG_SOURCE_LOCATION),
            (Some(point), Some(point))
        );
        assert_eq!(with(0), (Some(point), None));
    }

    /// `TARGET_LOCATION_CASTER_SRC` resets the source for what `SetTargetMap` fills after it: its
    /// own slot's B side and every later slot, never its own A side or an earlier slot.
    #[test]
    fn caster_src_resets_the_source_for_what_follows_it() {
        let mut spell = SpellTemplate::test_zeroed();
        spell.effect = [6, 6, 6];
        spell.implicit_target_a = [15, TARGET_LOCATION_CASTER_SRC, 15];
        assert!(!source_reset_before(&spell, 0, true));
        assert!(!source_reset_before(&spell, 1, false));
        assert!(source_reset_before(&spell, 1, true));
        assert!(source_reset_before(&spell, 2, false));
    }
}
