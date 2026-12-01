//! The caster-relative spell target-location modes: "put this cast's ground point a fixed bearing
//! off the caster's own facing".
//!
//! Nine implicit-target values in `Spell.dbc` name a destination the caster carries with it rather
//! than one the client clicked: the four diagonals of the shaman totem square
//! (`TARGET_LOCATION_CASTER_FRONT_RIGHT` .. `_FRONT_LEFT`, 41-44), the four cardinals
//! (`TARGET_LOCATION_CASTER_FRONT` .. `_RIGHT`, 47-50), and `TARGET_LOCATION_UNIT_MINION_POSITION`
//! (32). All nine resolve through one arm of the reference's `Spell::SetTargetMap`, which projects
//! `radius` yards along `caster orientation + a per-mode offset` and then hands the result to
//! [`GetFirstCollisionPosition`](super::collision_position) — so a totem dropped with the shaman's
//! back to a wall lands beside the wall instead of inside it.
//!
//! This module is that arm. [`caster_relative_angle`] is the reference's inner `switch` verbatim
//! (fallthrough and all); [`MapState::caster_relative_destination`] is the outer arm plus the two
//! lines of `Spell::GetSpellRangeAndRadius` that feed it a radius.
//!
//! **What this is not.** `TARGET_LOCATION_CASTER_FRONT_LEAP` (55) is *not* a sibling of these,
//! despite the name — it is a separate `SetTargetMap` case with its own liquid/slope stepping walk
//! (`Spell.cpp:1850-1990`), it shares no code with this arm, and exactly one 1.12 spell uses it
//! (1953, Blink). It is deliberately out of scope here.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:1787-1816)

use shared::ObjectGuid;

use super::aoe_leeway::AoeLeeway;
use super::{Entity, MapState};
use crate::spells::{self, SpellTemplate};

/// `TARGET_LOCATION_UNIT_MINION_POSITION` — the pet/minion spawn slot. The reference's comment on
/// it is "unknown how pet summon is different - maybe some formation support?", and the answer is
/// that it *isn't*: its `case` label sets a different source object and then **falls through** into
/// `TARGET_LOCATION_CASTER_LEFT`, so the bearing is the caster's left either way.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:56)
const TARGET_LOCATION_UNIT_MINION_POSITION: u32 = 32;
/// `TARGET_LOCATION_CASTER_FRONT_RIGHT` — the totem square's earth corner.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:65)
const TARGET_LOCATION_CASTER_FRONT_RIGHT: u32 = 41;
/// `TARGET_LOCATION_CASTER_BACK_RIGHT` — the totem square's water corner.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:66)
const TARGET_LOCATION_CASTER_BACK_RIGHT: u32 = 42;
/// `TARGET_LOCATION_CASTER_BACK_LEFT` — the totem square's air corner.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:67)
const TARGET_LOCATION_CASTER_BACK_LEFT: u32 = 43;
/// `TARGET_LOCATION_CASTER_FRONT_LEFT` — the totem square's fire corner.
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellTarget` (:68)
const TARGET_LOCATION_CASTER_FRONT_LEFT: u32 = 44;
/// `TARGET_LOCATION_CASTER_FRONT`. upstream: SpellTargetDefines.h `SpellTarget` (:71)
const TARGET_LOCATION_CASTER_FRONT: u32 = 47;
/// `TARGET_LOCATION_CASTER_BACK`. upstream: SpellTargetDefines.h `SpellTarget` (:72)
const TARGET_LOCATION_CASTER_BACK: u32 = 48;
/// `TARGET_LOCATION_CASTER_LEFT`. upstream: SpellTargetDefines.h `SpellTarget` (:73)
const TARGET_LOCATION_CASTER_LEFT: u32 = 49;
/// `TARGET_LOCATION_CASTER_RIGHT`. upstream: SpellTargetDefines.h `SpellTarget` (:74)
const TARGET_LOCATION_CASTER_RIGHT: u32 = 50;

/// The radius a zero-radius caster-relative slot falls back to — the reference's "All shaman totems
/// have 0 radius - need to override with proper value" patch, and the reason a totem lands two yards
/// out rather than on top of its shaman.
/// upstream: the `radius = 2.f` literal in `Spell::GetSpellRangeAndRadius` (:7542)
const ZERO_RADIUS_DEFAULT: f32 = 2.0;

/// The one `EffectRadiusIndex` the zero-radius default refuses to override. **Dead in 1.12**: no
/// slot naming any of these nine modes carries radius index 36 in the classic DB, so the guard never
/// fires. Ported anyway because it is the reference's condition, not ours to simplify away.
/// upstream: the `m_spellInfo->EffectRadiusIndex[effIndex] != 36` guard (:7541)
const RADIUS_INDEX_NO_OVERRIDE: u32 = 36;

/// The "no range limit" sentinel a bad `SpellRange`/`SpellRadius` row carries, and the reach the
/// reference substitutes for it on a destination target.
/// upstream: the `radius == 50000.f` safety arm of `Spell::GetSpellRangeAndRadius` (:7508-7519)
const NO_RANGE_LIMIT: f32 = 50_000.0;
/// What a `TARGET_TYPE_LOCATION_DEST` mode gets instead of [`NO_RANGE_LIMIT`].
/// upstream: the `radius = 3.0f` literal (:7518)
const NO_RANGE_LIMIT_DEST_RADIUS: f32 = 3.0;

/// The bearing offset, in radians, added to the caster's orientation for target `mode` — or `None`
/// when `mode` is not one of the nine this arm handles.
///
/// This is the reference's inner `switch` transcribed exactly, including the piece that reads as a
/// bug and is not: `TARGET_LOCATION_UNIT_MINION_POSITION`'s `case` has **no `break`**. It assigns
/// the source object and then falls into `TARGET_LOCATION_CASTER_LEFT`, so a minion position is the
/// caster's left. Writing it as a plain `π/2` here is that fallthrough, not a guess.
///
/// Note the two conventions in play. The diagonals are expressed as positive multiples of π going
/// counter-clockwise (front-left `0.25π`, back-left `0.75π`, back-right `1.25π`, front-right
/// `1.75π`), while the cardinals use the signed form (`left = +π/2`, `right = -π/2`). `1.75π` and
/// `-0.25π` are the same bearing; the reference writes both, and so does this.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:1799-1810)
pub(crate) fn caster_relative_angle(mode: u32) -> Option<f32> {
    use std::f32::consts::PI;
    let offset = match mode {
        TARGET_LOCATION_CASTER_FRONT_LEFT => PI * 0.25,
        TARGET_LOCATION_CASTER_BACK_LEFT => PI * 0.75,
        TARGET_LOCATION_CASTER_BACK_RIGHT => PI * 1.25,
        TARGET_LOCATION_CASTER_FRONT_RIGHT => PI * 1.75,
        TARGET_LOCATION_CASTER_FRONT => 0.0,
        TARGET_LOCATION_CASTER_BACK => PI,
        // The fallthrough pair: 32 has no `break` of its own and lands on 49's body.
        TARGET_LOCATION_UNIT_MINION_POSITION | TARGET_LOCATION_CASTER_LEFT => PI / 2.0,
        TARGET_LOCATION_CASTER_RIGHT => -PI / 2.0,
        _ => return None,
    };
    Some(offset)
}

/// Whether `mode` takes the zero-radius → [`ZERO_RADIUS_DEFAULT`] patch.
///
/// `TARGET_LOCATION_UNIT_MINION_POSITION` is **excluded**, and that exclusion is load-bearing rather
/// than an oversight: the reference's `switch` at `GetSpellRangeAndRadius:7531` lists only the eight
/// front/back/left/right modes. 241 of the 361 mode-32 slots in the 1.12 DB have radius index 0 on a
/// self-range spell, so they resolve at radius 0 — a minion position that is simply the caster's own
/// spot, collision-clamped. Widening the patch to cover 32 would shove every one of those summons
/// two yards to the caster's left.
///
/// upstream: the `case` list of `Spell::GetSpellRangeAndRadius`'s zero-radius arm (:7533-7540)
fn takes_zero_radius_default(mode: u32) -> bool {
    matches!(
        mode,
        TARGET_LOCATION_CASTER_FRONT_RIGHT
            | TARGET_LOCATION_CASTER_BACK_RIGHT
            | TARGET_LOCATION_CASTER_BACK_LEFT
            | TARGET_LOCATION_CASTER_FRONT_LEFT
            | TARGET_LOCATION_CASTER_FRONT
            | TARGET_LOCATION_CASTER_BACK
            | TARGET_LOCATION_CASTER_LEFT
            | TARGET_LOCATION_CASTER_RIGHT
    )
}

impl MapState {
    /// The ground destination `spell` names relative to `caster`, or `None` when none of its effect
    /// slots uses one of the nine caster-relative modes.
    ///
    /// The scan order is the reference's `Spell::FillTargetMap`: effect slots 0, 1, 2, and within
    /// each slot implicit target A then B, skipping any slot whose effect is `SPELL_EFFECT_NONE`.
    /// **The last match wins**, because each match is a `m_targets.setDestination()` call onto the
    /// one destination a `Spell` object owns and later calls overwrite earlier ones. Exactly one
    /// 1.12 spell makes that observable — 10869, Summon Embers, whose slot 0 asks for front-left and
    /// slot 1 for front-right; both of its guardians spawn at the front-right point.
    ///
    /// The destination this returns also **overrides** any point the client clicked. The reference's
    /// `TARGET_LOCATION_CASTER_DEST` case is guarded on `!(m_targetMask & TARGET_FLAG_DEST_LOCATION)`
    /// and these nine are not, so a caster-relative mode always writes. (The same asymmetry is why
    /// Summon Embers' third slot, a `TARGET_LOCATION_CASTER_DEST`, is inert: `setDestination` sets
    /// that mask bit, so by slot 2 the guard is already closed.)
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:1787-1816) and
    /// `Spell::FillTargetMap` (:542-591)
    pub(crate) fn caster_relative_destination(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
    ) -> Option<(f32, f32, f32)> {
        let orientation = self.sim.map.get(caster).map(Entity::position)?.orientation;
        // Slot order 0..2, target A before target B, last match wins — see the doc comment.
        let matched = (0..spells::MAX_EFFECT_INDEX).flat_map(|slot| {
            // `if (m_spellInfo->Effect[i] == SPELL_EFFECT_NONE) continue;` — an empty effect slot is
            // skipped outright, so its implicit targets (which some rows use as scratch storage for
            // a triggered spell's dummy effect) never reach `SetTargetMap`.
            let live = spell.effect.get(slot).copied().unwrap_or(0) != 0;
            let a = spell.implicit_target_a.get(slot).copied().unwrap_or(0);
            let b = spell.implicit_target_b.get(slot).copied().unwrap_or(0);
            [(slot, a), (slot, b)]
                .into_iter()
                .filter(move |_| live)
                .filter(|&(_, mode)| caster_relative_angle(mode).is_some())
        });
        let (slot, mode) = matched.last()?;
        let angle = orientation + caster_relative_angle(mode)?;
        let radius = self.caster_relative_radius(caster, spell, slot, mode);
        // `caster->GetFirstCollisionPosition(pos, radius, angle)`. The reference picks the source
        // object with `GetCastingObject()` for mode 32 and `m_trueCaster` otherwise; that call only
        // ever diverges when the cast's ORIGINAL caster is a gameobject or a dynamic object, neither
        // of which this port can key a cast on (`sim.cast.dests` is keyed by the casting unit), so
        // the two collapse to `caster` here.
        // upstream: `Spell::GetCastingObject` (:7387-7397)
        let at = self.first_collision_position(caster, radius, angle)?;
        Some((at.x, at.y, at.z))
    }

    /// The projection distance for a caster-relative slot: `Spell::GetSpellRangeAndRadius` restricted
    /// to the `TARGET_TYPE_LOCATION_DEST` path these nine modes all take.
    ///
    /// The reference's order, reproduced: the effect's `EffectRadiusIndex` if it has one, **else the
    /// spell's own max range** — then the 50,000 sentinel and zero-radius patches, and only then the
    /// caster's `SPELLMOD_RADIUS` talents, the moving-caster `AOE_LEEWAY`, and any script override.
    ///
    /// [`MapState::spell_gather_radius`] is the port's existing spelling of the same reference
    /// function and is deliberately **not** reused: it floors the max-range arm with
    /// `.max(MELEE_RANGE)`, a documented non-upstream addition, which would lift every zero-radius
    /// totem slot to melee range and stop the `radius == 0` patch below from ever firing. The
    /// shaman's totems would then drop five yards out instead of two.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7495-7555)
    fn caster_relative_radius(
        &mut self,
        caster: ObjectGuid,
        spell: &SpellTemplate,
        slot: usize,
        mode: u32,
    ) -> f32 {
        let radius_index = spell.radius_index.get(slot).copied().unwrap_or(0);
        // `if (EffectRadiusIndex) GetSpellRadius(...) else GetSpellMaxRange(rangeIndex)`.
        let base = if radius_index == 0 {
            self.sim.dbc.spell_range_max(spell.range_index)
        } else {
            self.sim.dbc.spell_radius(radius_index)
        };
        let patched = if base >= NO_RANGE_LIMIT {
            // Every one of these modes is `TARGET_TYPE_LOCATION_DEST` with a non-script filter, so
            // the sentinel arm always resolves to the 3-yard branch.
            NO_RANGE_LIMIT_DEST_RADIUS
        } else if base == 0.0
            && takes_zero_radius_default(mode)
            && radius_index != RADIUS_INDEX_NO_OVERRIDE
        {
            ZERO_RADIUS_DEFAULT
        } else {
            base
        };
        // `ApplySpellMod(SPELLMOD_RADIUS)`, then `AOE_LEEWAY`, then `SpellScript::OnRadiusCalculate`,
        // in that order and all AFTER the patches above — the reference applies them at :7551, :7558
        // and :7583, downstream of the `switch` at :7531. The mod owner is `controlling_player`
        // because the reference reads `GetAffectiveCaster()->GetSpellModOwner()`, which is how a
        // totem inherits its shaman's talents; the leeway's own gate reads the casting unit instead.
        //
        // The leeway is why a running caster's minion lands two yards to its LEFT rather than on its
        // own feet: `TARGET_LOCATION_UNIT_MINION_POSITION` is excluded from the zero-radius patch
        // above but not from this one, and 241 of its 361 slots in the 1.12 data resolve at radius 0.
        self.modded_effect_radius(spell.id, patched, caster, caster, slot, AoeLeeway::Applies)
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;

    use super::super::harness::TestMap;
    use super::*;

    /// Puts `who`'s last movement packet into the running state the `AOE_LEEWAY` gate reads.
    ///
    /// The client half of `Unit::IsMoving()` is the stored `moveFlags` word tested against
    /// `movementFlagsMask`, so a fixture makes a player run by writing the word a running client
    /// sends — not by poking the follow generator's separate `player_moving` bookkeeping.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `Unit::IsMoving` (:1785)
    fn set_running(fixture: &mut TestMap, who: shared::ObjectGuid) {
        fixture.map().sim.movement_info.insert(
            who,
            wire::MovementInfo {
                flags: wire::MOVEFLAG_FORWARD,
                ..wire::MovementInfo::default()
            },
        );
    }

    /// Every mode's bearing, against the reference's `switch` arm by arm.
    #[test]
    fn each_mode_takes_its_reference_bearing() {
        // Arrange / Act / Assert: the eight cardinal+diagonal modes.
        assert_eq!(caster_relative_angle(47), Some(0.0), "FRONT is dead ahead");
        assert_eq!(caster_relative_angle(48), Some(PI), "BACK is behind");
        assert_eq!(caster_relative_angle(49), Some(PI / 2.0), "LEFT is +90");
        assert_eq!(caster_relative_angle(50), Some(-PI / 2.0), "RIGHT is -90");
        assert_eq!(caster_relative_angle(44), Some(PI * 0.25), "FRONT_LEFT");
        assert_eq!(caster_relative_angle(43), Some(PI * 0.75), "BACK_LEFT");
        assert_eq!(caster_relative_angle(42), Some(PI * 1.25), "BACK_RIGHT");
        assert_eq!(caster_relative_angle(41), Some(PI * 1.75), "FRONT_RIGHT");
    }

    /// The reference's missing `break`: mode 32 shares `TARGET_LOCATION_CASTER_LEFT`'s body. Pinning
    /// it because it looks like a typo and a "tidy-up" would silently move 352 spells' minions.
    #[test]
    fn a_minion_position_falls_through_to_the_caster_left_bearing() {
        assert_eq!(
            caster_relative_angle(32),
            caster_relative_angle(49),
            "MINION_POSITION has no break of its own and lands on CASTER_LEFT"
        );
        assert_eq!(caster_relative_angle(32), Some(PI / 2.0));
    }

    /// The modes this arm does NOT own, including the two that sit inside the 41..50 span and the
    /// `_LEAP` mode the name suggests belongs here.
    #[test]
    fn the_span_is_not_contiguous_and_excludes_leap() {
        for mode in [45, 46, 55, 0, 18, 17, 9, 63] {
            assert_eq!(
                caster_relative_angle(mode),
                None,
                "mode {mode} is not a caster-relative destination"
            );
        }
    }

    /// The zero-radius patch covers the eight but not mode 32 — the reference's `switch` lists only
    /// the eight, and 241 mode-32 slots in the 1.12 DB would move if it did.
    #[test]
    fn the_zero_radius_default_skips_the_minion_position() {
        for mode in [41, 42, 43, 44, 47, 48, 49, 50] {
            assert!(
                takes_zero_radius_default(mode),
                "mode {mode} takes the 2yd default"
            );
        }
        assert!(
            !takes_zero_radius_default(32),
            "MINION_POSITION resolves at its own radius, which is 0 for most of the 1.12 data"
        );
    }

    /// A wall quad at x = 1.0 spanning z = -10..10 — inside the two yards a zero-radius totem slot
    /// projects, so the clamp is observable.
    const WALL_AT_1: [[(f32, f32, f32); 3]; 2] = [
        [(1.0, -20.0, -10.0), (1.0, 20.0, -10.0), (1.0, 20.0, 10.0)],
        [(1.0, -20.0, -10.0), (1.0, 20.0, 10.0), (1.0, -20.0, 10.0)],
    ];

    /// `SPELL_EFFECT_SUMMON_WILD` — any non-zero effect makes a slot live; this is the one the real
    /// mode-41..44 rows carry. upstream: SpellEffectDefines.h (:67)
    const EFFECT_SUMMON_WILD: i32 = 41;

    /// A spell whose effect slots carry `effects` and whose implicit target A slots carry `targets`,
    /// on a self-range row with no radius index — the shape every shaman totem actually has.
    fn spell_with(effects: [i32; 3], targets: [u32; 3]) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = 5_000;
        spell.effect = effects;
        spell.implicit_target_a = targets;
        spell.radius_index = [0; 3];
        // `SpellRange.dbc` index 1 is "Self": max range 0, which is what drives the zero-radius
        // default below.
        spell.range_index = 1;
        spell
    }

    /// The end-to-end shape: a zero-radius `TARGET_LOCATION_CASTER_FRONT` slot on a self-range spell
    /// projects two yards along the caster's facing.
    #[tokio::test]
    async fn a_zero_radius_front_slot_projects_two_yards_ahead() {
        // Arrange: caster at the origin facing +X, one summon effect targeting CASTER_FRONT.
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 0, 0]);
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        // Act
        let dest = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("the caster is on the map and the spell names mode 47");

        // Assert
        assert!(
            (dest.0 - 2.0).abs() < 1e-2 && dest.1.abs() < 1e-2,
            "a zero-radius FRONT slot lands two yards ahead, got {dest:?}"
        );
    }

    /// The whole reason this resolves through `GetFirstCollisionPosition` rather than raw
    /// trigonometry: the projected point is written straight into a creature spawn, so a caster with
    /// its back to a wall must not place the summon inside the masonry.
    ///
    /// Uses `with_los_occluders` deliberately — a `nav: None` map answers every raycast permissively
    /// under ADR 0005, so this assertion would pass with the clamp deleted.
    #[tokio::test]
    async fn a_destination_projected_into_a_wall_is_clamped_to_the_near_side() {
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 0, 0]);
        let arrange = |occluders: &[[(f32, f32, f32); 3]]| {
            let mut fixture = TestMap::new().with_los_occluders(occluders);
            let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);
            (fixture, caster)
        };

        let (mut open, caster) = arrange(&[]);
        let clear = open
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        let (mut walled, caster) = arrange(&WALL_AT_1);
        let clamped = walled
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        assert!(
            clamped.0 < 1.0,
            "the destination must stop on the near side of the wall, got {clamped:?}"
        );
        assert!(
            clamped.0 < clear.0,
            "the wall must actually shorten the projection, got {clamped:?} vs {clear:?}"
        );
    }

    /// `FillTargetMap` walks slot 0, 1, 2 and writes the destination on every match, so the LAST one
    /// stands. Summon Embers (10869) is the only 1.12 spell where that is observable.
    #[tokio::test]
    async fn the_last_matching_slot_wins() {
        // Summon Embers' shape: slot 0 front-left (44), slot 1 front-right (41).
        let spell = spell_with([EFFECT_SUMMON_WILD, EFFECT_SUMMON_WILD, 0], [44, 41, 0]);
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let dest = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        // Front-right is orientation + 1.75π, i.e. -45 degrees: +x and -y. Front-left would be +y.
        assert!(
            dest.1 < 0.0,
            "slot 1's front-right must overwrite slot 0's front-left, got {dest:?}"
        );
    }

    /// An empty effect slot is skipped by `FillTargetMap`, so its implicit targets never resolve —
    /// which matters because several rows park scratch target values in dead slots.
    #[tokio::test]
    async fn an_empty_effect_slot_contributes_no_destination() {
        // Slot 0 is live and asks for FRONT; slot 1 has NO effect but names BACK.
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 48, 0]);
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let dest = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        assert!(
            dest.0 > 0.0,
            "the dead BACK slot must not overwrite the live FRONT slot, got {dest:?}"
        );
    }

    /// The radius is `EffectRadiusIndex` when the slot has one — the zero-radius 2-yard default is a
    /// fallback, not the rule. Ten "Summon Player" rows ride mode 47 on radius index 13 (10 yd), so
    /// getting this wrong would land every summoned player on top of the summoner.
    #[tokio::test]
    async fn a_slot_with_a_radius_index_projects_at_that_radius_not_the_default() {
        let mut spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 0, 0]);
        spell.radius_index = [13, 0, 0];
        let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_spell_radius(13, 10.0));
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let dest = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        assert!(
            (dest.0 - 10.0).abs() < 1e-2,
            "radius index 13 projects ten yards, not the 2-yard default, got {dest:?}"
        );
    }

    /// The max-range arm: a slot with NO radius index takes the spell's own `rangeIndex` max range,
    /// and only a max range of zero falls through to the 2-yard default. This is the half
    /// [`MapState::spell_gather_radius`] cannot supply — its `.max(MELEE_RANGE)` floor would answer
    /// 5 yards for the totem rows below and never reach the default at all.
    #[tokio::test]
    async fn a_slot_without_a_radius_index_takes_the_spells_max_range() {
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 0, 0]);
        let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_spell_range(1, 0.0, 30.0));
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let dest = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");

        assert!(
            (dest.0 - 30.0).abs() < 1e-2,
            "a radius-less slot projects at the spell's max range, got {dest:?}"
        );
    }

    /// The shaman's four totems form a SQUARE around him, and which corner each takes is decided
    /// entirely by the implicit target on its effect slot: fire (`SUMMON_TOTEM_SLOT1`) front-left,
    /// earth (slot2) front-right, water (slot3) back-right, air (slot4) back-left. Deriving the
    /// bearing from the totem slot index instead — which the dead `angle` local in
    /// `EffectSummonTotem` invites — rotates the square and puts the two back totems in front.
    #[tokio::test]
    async fn the_four_totem_modes_land_on_the_four_corners_of_a_square() {
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        // Facing +X, so "front" is +x, "left" is +y.
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);
        let corner = |fixture: &mut TestMap, mode: u32| {
            let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [mode, 0, 0]);
            fixture
                .map()
                .caster_relative_destination(caster, &spell)
                .expect("resolved")
        };

        // Fire, mode 44 — front-left.
        let fire = corner(&mut fixture, 44);
        assert!(fire.0 > 0.0 && fire.1 > 0.0, "fire is front-left: {fire:?}");
        // Earth, mode 41 — front-right.
        let earth = corner(&mut fixture, 41);
        assert!(
            earth.0 > 0.0 && earth.1 < 0.0,
            "earth is front-right: {earth:?}"
        );
        // Water, mode 42 — back-right.
        let water = corner(&mut fixture, 42);
        assert!(
            water.0 < 0.0 && water.1 < 0.0,
            "water is back-right: {water:?}"
        );
        // Air, mode 43 — back-left.
        let air = corner(&mut fixture, 43);
        assert!(air.0 < 0.0 && air.1 > 0.0, "air is back-left: {air:?}");
    }

    /// The resolution has to be WIRED into the cast, not merely resolvable: `execute_cast` publishes
    /// it as the cast's destination before any effect runs, so every dest-reading effect sees it.
    ///
    /// Driven through the real "Summon Player" shape — effect 43
    /// (`SPELL_EFFECT_TELEPORT_UNITS_FACE_CASTER`), implicit target A `TARGET_UNIT_ENEMY` and
    /// implicit target **B** `TARGET_LOCATION_CASTER_FRONT` on radius index 13 — which is what the
    /// ten 1.12 `Summon Player` rows (20279, 20311, 20477, …) carry. It exercises the B slot and the
    /// radius-index arm at once, and its effect is one of the few dest consumers that relocates
    /// something synchronously.
    #[tokio::test]
    async fn a_cast_publishes_its_caster_relative_destination_to_the_effects() {
        /// `SPELL_EFFECT_TELEPORT_UNITS_FACE_CASTER`. upstream: SpellEffectDefines.h (:69)
        const TELEPORT_UNITS_FACE_CASTER: i32 = 43;
        const SUMMON_PLAYER: u32 = 20_279;

        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SUMMON_PLAYER;
        spell.effect = [TELEPORT_UNITS_FACE_CASTER, 0, 0];
        spell.implicit_target_a = [spells::TARGET_UNIT_ENEMY, 0, 0];
        spell.implicit_target_b = [47, 0, 0];
        spell.radius_index = [13, 0, 0];

        let mut fixture = TestMap::new()
            .with_spells([spell])
            .with_dbc(|dbc| dbc.push_spell_radius(13, 10.0));
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);
        let victim = fixture.spawn_player(|player| {
            player.name = "Summoned".to_owned();
            player.position.x = 200.0;
        });

        super::super::cast_state::execute_cast(
            fixture.map(),
            caster,
            SUMMON_PLAYER,
            victim,
            0,
            None,
            None,
            false,
        );

        let at = fixture
            .map()
            .sim
            .map
            .get(victim)
            .map(Entity::position)
            .expect("the victim is on the map");
        assert!(
            (at.x - 10.0).abs() < 1e-2 && at.y.abs() < 1e-2,
            "the summoned player lands ten yards in front of the summoner, got {at:?}"
        );
    }

    /// The consuming half: a totem is planted on the cast's destination, not on a bearing worked out
    /// from its slot number. The summon itself loads off-task (it needs a creature template from the
    /// DB), so the placement is asserted at the seam that decides it.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonTotem` (:4505-4507)
    #[tokio::test]
    async fn a_totem_is_planted_on_the_casts_destination() {
        let mut fixture = TestMap::new();
        let shaman = fixture.spawn_player(|player| player.position.orientation = 1.25);
        fixture
            .map()
            .sim
            .cast
            .dests
            .insert(shaman, (3.0, -4.0, 5.0));

        let at = fixture
            .map()
            .totem_spawn_position(shaman)
            .expect("the shaman is on the map");

        assert!(
            (at.x - 3.0).abs() < 1e-3 && (at.y + 4.0).abs() < 1e-3 && (at.z - 5.0).abs() < 1e-3,
            "the totem takes the cast's destination, got {at:?}"
        );
        assert!(
            (at.orientation - 1.25).abs() < 1e-3,
            "and the OWNER's orientation, not the bearing it was projected along, got {at:?}"
        );
    }

    /// Without a destination the totem falls back to its owner's own spot — upstream's
    /// default-constructed `m_destPos` would be the map origin, which is worse than useless.
    #[tokio::test]
    async fn a_totem_with_no_destination_falls_back_to_its_owner() {
        let mut fixture = TestMap::new();
        let shaman = fixture.spawn_player(|player| player.position.x = 12.0);

        let at = fixture
            .map()
            .totem_spawn_position(shaman)
            .expect("the shaman is on the map");

        assert!(
            (at.x - 12.0).abs() < 1e-3,
            "no destination means the owner's own spot, got {at:?}"
        );
    }

    /// `AOE_LEEWAY` reaches this arm too: the projection distance is the same `radius` local the
    /// area gathers use, so a running caster throws its destination two yards further out.
    ///
    /// The gate is `IsMoving() && !IsWalking()` on the CASTING unit, and both halves are asserted —
    /// a walking caster is moving and still gets nothing.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7557-7559)
    #[tokio::test]
    async fn a_running_caster_projects_two_yards_further() {
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [47, 0, 0]);
        let mut fixture = TestMap::new()
            .with_los_occluders(&[])
            .with_dbc(|dbc| dbc.push_spell_range(1, 0.0, 10.0));
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let standing = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");
        assert!(
            (standing.0 - 10.0).abs() < 1e-2,
            "a stationary caster projects the bare 10 yd, got {standing:?}"
        );

        set_running(&mut fixture, caster);
        let running = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");
        assert!(
            (running.0 - 12.0).abs() < 1e-2,
            "a running caster projects 10 + AOE_LEEWAY = 12 yd, got {running:?}"
        );

        fixture.map().sim.player_walking.insert(caster, true);
        let walking = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");
        assert!(
            (walking.0 - 10.0).abs() < 1e-2,
            "a WALKING caster is moving but not running — back to 10 yd, got {walking:?}"
        );
    }

    /// The leeway's most surprising consequence, and the reason it is applied to *this* arm rather
    /// than only to the area gathers: `TARGET_LOCATION_UNIT_MINION_POSITION` is excluded from the
    /// zero-radius patch but NOT from the leeway, so a running summoner's minion lands two yards to
    /// its left instead of on its own feet.
    ///
    /// 241 of the 361 mode-32 slots in the 1.12 data resolve at radius 0, so this is the common
    /// shape rather than a corner.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7531-7559) —
    /// the `case` list at :7533 omits mode 32; the leeway at :7558 has no such list
    #[tokio::test]
    async fn a_running_summoners_minion_position_moves_off_the_caster() {
        // Mode 32 on a self-range, radius-index-0 slot: the 361-slot shape.
        let spell = spell_with([EFFECT_SUMMON_WILD, 0, 0], [32, 0, 0]);
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        let standing = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");
        assert!(
            standing.0.abs() < 1e-2 && standing.1.abs() < 1e-2,
            "a stationary summoner's minion slot is its own spot, got {standing:?}"
        );

        set_running(&mut fixture, caster);
        let running = fixture
            .map()
            .caster_relative_destination(caster, &spell)
            .expect("resolved");
        // Mode 32 falls through to CASTER_LEFT, and the caster faces +X, so "left" is +Y.
        assert!(
            (running.1 - 2.0).abs() < 1e-2 && running.0.abs() < 1e-2,
            "a running summoner's minion slot is AOE_LEEWAY to its left, got {running:?}"
        );
    }

    /// A spell naming none of the nine modes resolves nothing at all, so it leaves whatever ground
    /// point the client (or a bot) supplied alone.
    #[tokio::test]
    async fn a_spell_without_a_caster_relative_mode_resolves_nothing() {
        let spell = spell_with(
            [EFFECT_SUMMON_WILD, 0, 0],
            [spells::TARGET_UNIT_CASTER, 0, 0],
        );
        let mut fixture = TestMap::new().with_los_occluders(&[]);
        let caster = fixture.spawn_player(|player| player.position.orientation = 0.0);

        assert_eq!(
            fixture.map().caster_relative_destination(caster, &spell),
            None,
            "no caster-relative mode means no destination"
        );
    }
}
