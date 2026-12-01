//! `TARGET_UNIT_SCRIPT_NEAR_CASTER` (implicit target mode 38): resolving a cast to the creature its
//! `spell_script_target` rows name, and the search radius that resolution is bounded by.
//!
//! Mode 38 is the unit flavour of the script-target family — its gameobject sibling is mode 40,
//! [`MapState::script_target_gameobjects`](super::MapState::script_target_gameobjects) — and both
//! land in upstream's one `Spell::CheckScriptTargeting`. The `spell_script_target` rows are an
//! ENTRY FILTER laid over a radius-bounded search, never a search of their own: upstream reaches
//! `CheckScriptTargeting` from `Spell::SetTargetMap` carrying the `radius` that
//! `Spell::GetSpellRangeAndRadius` computed for that effect, and every arm inside either compares
//! against it (`IsWithinDistInMap(caster, radius)`) or hands it to a `Cell::VisitAllObjects` sweep.
//! A creature the rows name but the radius excludes is not a target — it is
//! `SPELL_FAILED_OUT_OF_RANGE`.
//!
//! This port had no radius here at all. The search was bounded only by the broad phase of
//! [`crate::maps::Map::entities_near`] — a 7×7 grid-cell box, upwards of 100 yards on an axis —
//! and no distance was ever compared to anything, so the nearest named creature won however far
//! away it stood. That is wider than upstream for essentially the whole live data set: 153 of the
//! 207 spells naming mode 38 in the 1.12 tables have `spell_script_target` rows to resolve, 121 of
//! those carry no `EffectRadiusIndex` and so search at their spell's maximum range, and those
//! range indices are ordinary combat ranges (index 13 for 42 of them, 6 for 31, 5 for 15, …)
//! rather than the no-limit sentinel.
//!
//! The sweep itself is radius-sized too ([`crate::maps::Map::entities_within`]): the broad-phase
//! box was also NARROWER than upstream where the radius is large — the no-limit sentinel's 200
//! yards and the zero arm's map visibility both reach past it — and upstream visits exactly the
//! cells the radius covers (`Cell::VisitAllObjects` / `Cell::VisitGridObjects`).
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2699-2921), reached
//! from the `TARGET_UNIT_SCRIPT_NEAR_CASTER` arm of `Spell::SetTargetMap` (:2675) with
//! `Spell::GetSpellRangeAndRadius`'s answer (:7495-7500)

use shared::ObjectGuid;

use super::MapState;
use super::aoe_leeway::with_aoe_leeway;
use super::geometry::distance_3d;
use crate::entities::Entity;
use crate::spells;

impl MapState {
    /// Resolves a `TARGET_UNIT_SCRIPT_NEAR_CASTER` (38) cast to the creature its
    /// `spell_script_target` rows name **within the effect's search radius** of the caster —
    /// Gothik's relay finding its anchor spawns, a quest item finding the mob it is used on — or
    /// the reason the cast fails when there is none. A spell that does not use mode 38 keeps
    /// `target`.
    ///
    /// **The rows.** Only the rows the effect may use count (`inverseEffectMask`), and the search
    /// kind is the LAST such row's type, as upstream's collection loop leaves it: by entry for a
    /// living creature (1) or a corpse (2), by spawn guid (3), a gameobject by entry (0) or by
    /// spawn guid (4), or a string id (5). A spell naming mode 38 with no rows at all fails with
    /// `BAD_TARGETS`.
    ///
    /// **Gameobject and string-id rows.** A gameobject row set looks for the named objects within
    /// the radius; a string-id one for the creatures, then the objects, carrying that tag. The
    /// creature a string id finds is the cast's target like any other. An object found leaves the
    /// unit target alone — upstream files it in the effect's gameobject list, which no handler of
    /// the three classic mode-38 gameobject effects reads (Fires of Plaguewood's and Toss Fuel on
    /// Bonfire's second `DUMMY`s and Fire Cannon's script effect have none) — and finding NOTHING
    /// fails the cast exactly as a creature search does.
    ///
    /// **The pick.** The cast's own target wins when it qualifies — the right entry or spawn, in
    /// the right live state, and within the radius — otherwise the nearest qualifying creature in
    /// the radius. An `SPELL_ATTR_EX_EXCLUDE_CASTER` spell never picks the caster. No mode-38 spell
    /// in the 1.12 data chains past one target, so one target is the whole answer. With nobody,
    /// the cast fails: `OUT_OF_RANGE` when a qualifying creature stood just outside the radius,
    /// else `BAD_TARGETS`.
    ///
    /// **The radius.** It comes from the effect that names the mode, the way
    /// `Spell::GetSpellRangeAndRadius` fills the `radius` argument `Spell::SetTargetMap` then hands
    /// to `CheckScriptTargeting`: the effect's `SpellRadius.dbc` row, or the spell's maximum range
    /// when that index is zero — which it is for 121 of the 153 live target-38 spells, so the range
    /// arm is the common one, not the exception. `CheckScriptTargeting`'s own two substitutions
    /// follow: the no-limit sentinel becomes 200 yards (except for a by-guid search, which then
    /// resolves its spawns off the map with no distance test), and a zero becomes the map's default
    /// visibility distance. This is the same chain
    /// [`script_target_gameobjects`](MapState::script_target_gameobjects) runs for the
    /// gameobject-flavoured mode 40, and the leeway sits in the same place for the same reason
    /// (see that function's note on the ordering quirk this port does not reproduce).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2699-2921),
    /// reached from the `TARGET_UNIT_SCRIPT_NEAR_CASTER` arm of `Spell::SetTargetMap` (:2675-2686)
    /// with `Spell::GetSpellRangeAndRadius`'s answer (:7495-7500)
    #[expect(
        clippy::too_many_lines,
        reason = "one CheckScriptTargeting pass: rows, radius, explicit target, search, verdict"
    )]
    pub(super) fn resolve_script_near_caster(
        &self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        target: ObjectGuid,
    ) -> Result<ObjectGuid, spells::CastFailure> {
        const SCRIPT_NEAR_CASTER: u32 = 38;
        /// `SpellTargetType`. upstream: classic/src/game/Spells/SpellMgr.h (:1770-1778).
        const TYPE_CREATURE: u8 = 1;
        const TYPE_DEAD: u8 = 2;
        const TYPE_CREATURE_GUID: u8 = 3;
        const TYPE_GAMEOBJECT: u8 = 0;
        const TYPE_GAMEOBJECT_GUID: u8 = 4;
        const TYPE_STRING_ID: u8 = 5;
        /// The "no range limit" sentinel a `SpellRange`/`SpellRadius` row carries, and the reach
        /// `CheckScriptTargeting` substitutes for it. upstream: its `if (radius == 50000.f)` arm.
        const NO_RANGE_LIMIT: f32 = 50_000.0;
        const SCRIPT_TARGET_FALLBACK_RADIUS: f32 = 200.0;
        /// upstream: classic/src/game/Entities/ObjectDefines.h `DEFAULT_VISIBILITY_DISTANCE` (:38).
        const DEFAULT_VISIBILITY_DISTANCE: f32 = 100.0;
        /// upstream: classic/src/game/Entities/ObjectDefines.h `DEFAULT_VISIBILITY_INSTANCE` (:39).
        const DEFAULT_VISIBILITY_INSTANCE: f32 = 170.0;

        // WHICH effect names the mode: upstream runs `SetTargetMap` once per effect index, and the
        // radius it resolves is that index's own `EffectRadiusIndex`. The first such slot is the
        // one this single-target resolution answers for.
        let Some(slot) = (0..spell.implicit_target_a.len()).find(|&i| {
            spell.implicit_target_a.get(i).copied() == Some(SCRIPT_NEAR_CASTER)
                || spell.implicit_target_b.get(i).copied() == Some(SCRIPT_NEAR_CASTER)
        }) else {
            return Ok(target);
        };
        let script_targets = self.sim.spell_store.script_targets(spell.id);
        // "creature are not defined in `spell_script_target`" → SPELL_FAILED_BAD_TARGETS.
        if script_targets.is_empty() {
            return Err(spells::CastFailure::BAD_TARGETS);
        }
        // `if (i_spellST->CanNotHitWithSpellEffect(effIndex)) continue;` — and the type is the
        // last row the loop kept.
        let rows: Vec<&spells::ScriptTarget> = script_targets
            .iter()
            .filter(|st| st.inverse_effect_mask & (1 << slot) == 0)
            .collect();
        let Some(kind) = rows.last().map(|st| st.kind) else {
            return Err(spells::CastFailure::BAD_TARGETS);
        };
        if !matches!(
            kind,
            TYPE_CREATURE
                | TYPE_DEAD
                | TYPE_CREATURE_GUID
                | TYPE_GAMEOBJECT
                | TYPE_GAMEOBJECT_GUID
                | TYPE_STRING_ID
        ) {
            return Ok(target);
        }
        let entries: Vec<u32> = rows.iter().map(|st| st.target_entry).collect();
        let by_guid = matches!(kind, TYPE_CREATURE_GUID | TYPE_GAMEOBJECT_GUID);
        let Some(origin) = self.sim.map.get(caster).map(Entity::position) else {
            return Err(spells::CastFailure::BAD_TARGETS);
        };
        // upstream: `GetSpellRangeAndRadius` — the effect's radius, else the spell's max range.
        let mut radius = self
            .sim
            .dbc
            .spell_radius(spell.radius_index.get(slot).copied().unwrap_or(0));
        if radius <= 0.0 {
            radius = self.sim.dbc.spell_range_max(spell.range_index);
        }
        // The sentinel arm, with its exemption: a by-spawn-guid search keeps 50,000, which
        // upstream reads as "resolve the guid off the map, no distance test at all" (its "only guid
        // scripting" branch). upstream: `if (type != SPELL_TARGET_TYPE_CREATURE_GUID && …)` (:2746).
        let guid_scripting = radius >= NO_RANGE_LIMIT && by_guid;
        if radius >= NO_RANGE_LIMIT && !by_guid {
            radius = SCRIPT_TARGET_FALLBACK_RADIUS;
        }
        // …and the zero arm: a self-ranged, radiusless effect searches as far as the map can see.
        // upstream: `radius = GetMap()->IsDungeon() ? DEFAULT_VISIBILITY_INSTANCE :
        // DEFAULT_VISIBILITY_DISTANCE` (:2749-2750), where `MapEntry::IsDungeon` is instance-or-raid
        // and so excludes a battleground.
        if radius <= 0.0 {
            let dungeon = matches!(self.sim.dbc.map_instance_type(self.sim.map_id), Some(1 | 2));
            radius = if dungeon {
                DEFAULT_VISIBILITY_INSTANCE
            } else {
                DEFAULT_VISIBILITY_DISTANCE
            };
        }
        // The `AOE_LEEWAY` tail — the caster here is the casting unit, as upstream's `m_caster` is.
        let radius = with_aoe_leeway(radius, self.unit_moving_not_walking(caster));
        if matches!(kind, TYPE_GAMEOBJECT | TYPE_GAMEOBJECT_GUID) {
            return self
                .script_near_caster_gameobject(caster, &origin, &entries, by_guid, radius, target);
        }
        if kind == TYPE_STRING_ID {
            return self
                .script_near_caster_string_id(caster, spell, &origin, &entries, radius, target);
        }
        let names = |creature: &crate::entities::Creature| {
            let key = if by_guid {
                creature.guid.counter()
            } else {
                creature.entry
            };
            entries.contains(&key)
        };
        // `(alive && IsAlive()) || (!alive && IsCorpse())`, alive meaning "not the DEAD type".
        let live_state_ok = |creature: &crate::entities::Creature| {
            if kind == TYPE_DEAD {
                creature.health == 0
            } else {
                creature.health > 0
            }
        };
        let excluded = |guid: ObjectGuid| {
            guid == caster && spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0
        };
        let mut out_of_range = false;
        // The cast's own target first: `(CREATURE && IsAlive()) || (DEAD && IsCorpse())` and
        // `IsWithinDistInMap(caster, radius)` (bounding radii on both sides).
        if let Some(Entity::Creature(explicit)) = self.sim.map.get(target)
            && names(explicit)
            && matches!(kind, TYPE_CREATURE | TYPE_DEAD)
            && live_state_ok(explicit)
        {
            let reach = radius
                + self.sim.unit_bounding_radius(caster)
                + self.sim.unit_bounding_radius(target);
            if distance_3d(&origin, &explicit.position) < reach {
                if !excluded(target) {
                    return Ok(target);
                }
            } else {
                out_of_range = true;
            }
        }
        // Otherwise the nearest qualifying creature: by guid off the map for "only guid
        // scripting", else `AllCreatureEntriesWithLiveStateInObjectRangeCheck` —
        // `IsWithinCombatDistInMap(u, radius)` (combat reach on both sides, 3D).
        let mut best: Option<(ObjectGuid, f32)> = None;
        if guid_scripting {
            for &counter in &entries {
                if let Some(&guid) = self.sim.spawns.creature_guids.get(&counter)
                    && let Some(at) = self.sim.map.get(guid).map(Entity::position)
                    && !excluded(guid)
                {
                    let dist = distance_3d(&origin, &at);
                    if best.is_none_or(|(_, best_dist)| dist < best_dist) {
                        best = Some((guid, dist));
                    }
                }
            }
        } else {
            // The sweep covers the radius itself — up to 200 yards for the sentinel, the map's
            // visibility for a zero — not the visibility broad-phase box, which stops short of
            // both. upstream: `Cell::VisitAllObjects(caster, searcher, radius)`, whose cell area is
            // `radius + caster->GetObjectBoundingRadius()` (`Cell::Visit`, CellImpl.h:54-57).
            let sweep = radius + self.sim.unit_bounding_radius(caster);
            for entity in self.sim.map.entities_within(&origin, sweep) {
                let Entity::Creature(creature) = entity else {
                    continue;
                };
                if !names(creature) || !live_state_ok(creature) {
                    continue;
                }
                let dist = distance_3d(&origin, &creature.position);
                let reach = radius + self.combat_reach(caster) + self.combat_reach(creature.guid);
                if dist >= reach {
                    out_of_range = true;
                    continue;
                }
                if excluded(creature.guid) {
                    continue;
                }
                if best.is_none_or(|(_, best_dist)| dist < best_dist) {
                    best = Some((creature.guid, dist));
                }
            }
        }
        match best {
            Some((guid, _)) => Ok(guid),
            None if out_of_range => Err(spells::CastFailure::OUT_OF_RANGE),
            None => Err(spells::CastFailure::BAD_TARGETS),
        }
    }

    /// The gameobject arm of [`resolve_script_near_caster`](Self::resolve_script_near_caster):
    /// the named objects (by entry, or by spawn guid) within `radius` of the caster. Any found
    /// keeps the cast's unit `target`; none fails it with `BAD_TARGETS` — upstream reports
    /// `OUT_OF_RANGE` only from its creature searches, never from this one.
    ///
    /// Both searches measure with `_IsWithinDist`: the radius widened by both objects' combat
    /// reach — the caster's, plus a gameobject's `0` — and compared strictly.
    ///
    /// Only objects standing in the world count: a despawned one is off the map. Upstream's
    /// searches here (`AllGameObjectEntriesListInObjectRangeCheck`, `Map::GetGameObject`) have no
    /// `IsSpawned` test and let an unspawned object satisfy the cast — fixed here, see
    /// `UPSTREAM_BUGS.md` (Script-targeted gameobject searches pick unspawned objects).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting`
    /// (`SPELL_TARGET_TYPE_GAMEOBJECT` / `_GAMEOBJECT_GUID`: `AllGameObjectEntriesListInObjectRangeCheck`
    /// / `GetGameObject(guid)` + `IsWithinDist(m_trueCaster, radius)`); classic/src/game/Entities/
    /// Object.cpp `WorldObject::_IsWithinDist` (:1361-1368)
    fn script_near_caster_gameobject(
        &self,
        caster: ObjectGuid,
        origin: &crate::entities::Position,
        entries: &[u32],
        by_guid: bool,
        radius: f32,
        target: ObjectGuid,
    ) -> Result<ObjectGuid, spells::CastFailure> {
        let reach = radius + self.combat_reach(caster);
        let in_reach = |at: &crate::entities::Position| distance_3d(origin, at) < reach;
        let found = if by_guid {
            entries.iter().any(|counter| {
                self.sim
                    .spawns
                    .gameobject_guids
                    .get(counter)
                    .and_then(|&guid| self.sim.map.get(guid))
                    .is_some_and(|entity| in_reach(&entity.position()))
            })
        } else {
            // A sweep over the radius itself, not the visibility broad-phase box. upstream:
            // `Cell::VisitGridObjects(m_trueCaster, checker, radius)`.
            self.sim
                .map
                .entities_within(origin, reach)
                .into_iter()
                .any(|entity| match entity {
                    Entity::GameObject(go) => entries.contains(&go.entry) && in_reach(&go.position),
                    _ => false,
                })
        };
        if found {
            Ok(target)
        } else {
            Err(spells::CastFailure::BAD_TARGETS)
        }
    }

    /// The string-id arm of [`resolve_script_near_caster`](Self::resolve_script_near_caster): the
    /// creatures, then the gameobjects, tagged with one of `string_ids` — by their spawn template or
    /// their spawn group ([`MapState::string_id_tagged`]). The nearest
    /// tagged creature within combat reach of `radius` is the target; with none, a tagged object
    /// within `radius` keeps the cast's own target; with neither the cast fails, `OUT_OF_RANGE`
    /// when something tagged stood outside the radius.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting`
    /// (`SPELL_TARGET_TYPE_STRING_ID`: `GetCreatures(stringId)` / `GetGameObjects(stringId)` with
    /// `IsWithinCombatDistInMap(caster, radius, true)` / `IsWithinDist(caster, radius, true)`)
    fn script_near_caster_string_id(
        &self,
        caster: ObjectGuid,
        spell: &spells::SpellTemplate,
        origin: &crate::entities::Position,
        string_ids: &[u32],
        radius: f32,
        target: ObjectGuid,
    ) -> Result<ObjectGuid, spells::CastFailure> {
        let tagged = self.string_id_tagged(string_ids);
        let mut out_of_range = false;
        let mut best: Option<(ObjectGuid, f32)> = None;
        let mut object_found = false;
        for guid in tagged {
            match self.sim.map.get(guid) {
                Some(Entity::Creature(creature)) => {
                    let dist = distance_3d(origin, &creature.position);
                    let reach = radius + self.combat_reach(caster) + self.combat_reach(guid);
                    if dist >= reach {
                        out_of_range = true;
                    } else if !(guid == caster
                        && spell.attributes_ex & spells::SPELL_ATTR_EX_EXCLUDE_CASTER != 0)
                        && best.is_none_or(|(_, best_dist)| dist < best_dist)
                    {
                        best = Some((guid, dist));
                    }
                }
                // `gameObject->IsWithinDist(caster, radius, true)`: the caster's combat reach
                // widens it as for the creatures above (the object's own is `0`), strictly.
                Some(Entity::GameObject(go)) => {
                    if distance_3d(origin, &go.position) < radius + self.combat_reach(caster) {
                        object_found = true;
                    } else {
                        out_of_range = true;
                    }
                }
                _ => {}
            }
        }
        match best {
            Some((guid, _)) => Ok(guid),
            None if object_found => Ok(target),
            None if out_of_range => Err(spells::CastFailure::OUT_OF_RANGE),
            None => Err(spells::CastFailure::BAD_TARGETS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities;
    use crate::world::harness::TestMap;

    /// `EffectImplicitTargetA[0]` = `TARGET_UNIT_SCRIPT_NEAR_CASTER`.
    const TARGET_UNIT_SCRIPT_NEAR_CASTER: u32 = 38;
    /// The `SpellRange.dbc` index the fixture spell carries, and the reach it is given below.
    const RANGE_INDEX: u32 = 13;
    const RANGE_MAX: f32 = 30.0;
    /// The fixture spell — a real mode-38 spell id, so the shape is not invented.
    const SPELL: u32 = 27_808;
    /// The `spell_script_target` row's `targetEntry`: the anchor creature's template.
    const ANCHOR_ENTRY: u32 = 16_137;

    /// A mode-38 spell with no `EffectRadiusIndex`, so its search reach is the spell's max range —
    /// the shape 121 of the 153 resolvable target-38 spells in the 1.12 data have.
    fn script_targeted_spell() -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = SPELL;
        spell.effect = [6, 0, 0]; // APPLY_AURA — the effect itself is irrelevant to the targeting
        spell.implicit_target_a = [TARGET_UNIT_SCRIPT_NEAR_CASTER, 0, 0];
        spell.range_index = RANGE_INDEX;
        spell
    }

    /// The fixture: a caster, a bystander standing in for whatever target the cast arrived with,
    /// and one anchor creature `distance` yards down the x axis. Answers `(picked, anchor,
    /// bystander)`.
    fn resolve_at(distance: f32, running: bool) -> (ObjectGuid, ObjectGuid, ObjectGuid) {
        let mut fixture =
            TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, RANGE_MAX));
        fixture.map().sim.spell_store = std::sync::Arc::new(
            spells::SpellStore::from_templates([script_targeted_spell()]).with_script_targets([(
                SPELL,
                spells::ScriptTarget {
                    kind: 1, // SPELL_TARGET_TYPE_CREATURE
                    target_entry: ANCHOR_ENTRY,
                    inverse_effect_mask: 0,
                },
            )]),
        );
        let caster = fixture.spawn_player(|_| {});
        let bystander = fixture.spawn_player(|_| {});
        let anchor = fixture.spawn_creature(|creature: &mut entities::Creature| {
            creature.entry = ANCHOR_ENTRY;
            creature.position.x = distance;
        });
        if running {
            // The client half of `Unit::IsMoving()` is the stored `moveFlags` word read against
            // `movementFlagsMask`, so a running caster is one whose last packet carried
            // `MOVEFLAG_FORWARD`. upstream: classic/src/game/Entities/Unit.h `Unit::IsMoving` (:1785)
            fixture.map().sim.movement_info.insert(
                caster,
                wire::MovementInfo {
                    flags: wire::MOVEFLAG_FORWARD,
                    ..wire::MovementInfo::default()
                },
            );
        }
        // `IsWithinCombatDistInMap`: the radius is measured past both units' combat reach, so the
        // anchor stands `distance` yards beyond the reaches.
        let reach = fixture.map().combat_reach(caster) + fixture.map().combat_reach(anchor);
        if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(anchor) {
            creature.position.x = distance + reach;
        }
        let spell = script_targeted_spell();
        let picked = fixture
            .map()
            .resolve_script_near_caster(caster, &spell, bystander)
            .unwrap_or(bystander);
        (picked, anchor, bystander)
    }

    /// A mode-38 effect whose rows name a GAMEOBJECT (Toss Fuel on Bonfire, 28806) needs that object
    /// within its radius: with it there the cast goes ahead on its own target, without it the cast
    /// fails `BAD_TARGETS` — it does not quietly keep the target it arrived with.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting`
    /// (`SPELL_TARGET_TYPE_GAMEOBJECT` → `AllGameObjectEntriesListInObjectRangeCheck`; the empty
    /// result's `return foundButOutOfRange ? SPELL_FAILED_OUT_OF_RANGE : SPELL_FAILED_BAD_TARGETS`)
    #[tokio::test]
    async fn a_gameobject_script_target_must_stand_within_the_radius() {
        /// The bonfire's gameobject entry.
        const BONFIRE: u32 = 181_288;
        let resolve = |distance: f32| {
            let mut fixture =
                TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, RANGE_MAX));
            fixture.map().sim.spell_store = std::sync::Arc::new(
                spells::SpellStore::from_templates([script_targeted_spell()]).with_script_targets(
                    [(
                        SPELL,
                        spells::ScriptTarget {
                            kind: 0, // SPELL_TARGET_TYPE_GAMEOBJECT
                            target_entry: BONFIRE,
                            inverse_effect_mask: 0,
                        },
                    )],
                ),
            );
            let caster = fixture.spawn_player(|_| {});
            let bystander = fixture.spawn_player(|_| {});
            fixture.spawn_gameobject(|go| {
                go.entry = BONFIRE;
                go.position.x = distance;
            });
            let spell = script_targeted_spell();
            (
                fixture
                    .map()
                    .resolve_script_near_caster(caster, &spell, bystander),
                bystander,
            )
        };
        let (near, bystander) = resolve(10.0);
        assert_eq!(
            near,
            Ok(bystander),
            "the bonfire is in reach: the cast goes ahead"
        );
        let (far, _) = resolve(RANGE_MAX + 10.0);
        assert_eq!(
            far,
            Err(spells::CastFailure::BAD_TARGETS),
            "no bonfire in reach: the cast fails"
        );
    }

    /// The gameobject reach is `IsWithinDist`'s: the radius widened by both objects' combat reach
    /// (the caster's, plus a gameobject's `0`), compared strictly — by entry
    /// (`AllGameObjectEntriesListInObjectRangeCheck` → `IsWithinDistInMap`) and by spawn guid
    /// (`go->IsWithinDist(m_trueCaster, radius)`) alike. A bonfire half the caster's reach past the
    /// bare range is therefore in reach, and one a reach and a half past it is not.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2756-2770);
    /// classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist` (:1361-1368)
    #[tokio::test]
    async fn a_gameobject_script_target_reach_adds_the_casters_combat_reach() {
        const BONFIRE: u32 = 181_288;
        /// `SPELL_TARGET_TYPE_GAMEOBJECT` / `SPELL_TARGET_TYPE_GAMEOBJECT_GUID`.
        const BY_ENTRY: u8 = 0;
        const BY_GUID: u8 = 4;
        let resolve = |kind: u8, past_range_in_reaches: f32| {
            let mut fixture =
                TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, RANGE_MAX));
            let caster = fixture.spawn_player(|_| {});
            let bystander = fixture.spawn_player(|_| {});
            let reach = fixture.map().combat_reach(caster);
            assert!(reach > 0.0, "the fixture caster has a hitbox");
            let bonfire = fixture.spawn_gameobject(|go| {
                go.entry = BONFIRE;
                go.position.x = RANGE_MAX + reach * past_range_in_reaches;
            });
            let target_entry = if kind == BY_GUID {
                bonfire.counter()
            } else {
                BONFIRE
            };
            fixture.map().sim.spell_store = std::sync::Arc::new(
                spells::SpellStore::from_templates([script_targeted_spell()]).with_script_targets(
                    [(
                        SPELL,
                        spells::ScriptTarget {
                            kind,
                            target_entry,
                            inverse_effect_mask: 0,
                        },
                    )],
                ),
            );
            let spell = script_targeted_spell();
            let resolved = fixture
                .map()
                .resolve_script_near_caster(caster, &spell, bystander);
            (resolved, bystander)
        };
        for kind in [BY_ENTRY, BY_GUID] {
            let (inside, bystander) = resolve(kind, 0.5);
            assert_eq!(
                inside,
                Ok(bystander),
                "kind {kind}: half a combat reach past the range is in reach"
            );
            let (outside, _) = resolve(kind, 1.5);
            assert_eq!(
                outside,
                Err(spells::CastFailure::BAD_TARGETS),
                "kind {kind}: a reach and a half past the range is not"
            );
        }
    }

    /// A string-id row finds a gameobject through the spawn group that carries the tag, and the
    /// object's reach is `IsWithinDist(caster, radius, true)`'s like the by-entry and by-guid arms:
    /// the radius widened by the caster's combat reach (an object's own is `0`), compared strictly.
    /// A tagged object half the caster's reach past the bare range keeps the cast on its target;
    /// one a reach and a half past it fails the cast `OUT_OF_RANGE`, since something tagged stood
    /// just outside.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting`
    /// (`SPELL_TARGET_TYPE_STRING_ID`: `GetGameObjects(stringId)` + `IsWithinDist(caster, radius,
    /// true)`, and the `foundButOutOfRange` verdict); classic/src/game/Entities/Object.cpp
    /// `WorldObject::_IsWithinDist` (:1361-1368)
    #[tokio::test]
    async fn a_string_id_gameobject_target_reach_adds_the_casters_combat_reach() {
        const BONFIRE: u32 = 181_288;
        /// `SPELL_TARGET_TYPE_STRING_ID`.
        const BY_STRING_ID: u8 = 5;
        /// The tag the spawn group carries, and the row's `targetEntry`.
        const STRING_ID: u32 = 4_242;
        const GROUP: u32 = 31;
        let resolve = |past_range_in_reaches: f32| {
            let mut fixture =
                TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, RANGE_MAX));
            let caster = fixture.spawn_player(|_| {});
            let bystander = fixture.spawn_player(|_| {});
            let reach = fixture.map().combat_reach(caster);
            assert!(reach > 0.0, "the fixture caster has a hitbox");
            let bonfire = fixture.spawn_gameobject(|go| {
                go.entry = BONFIRE;
                go.position.x = RANGE_MAX + reach * past_range_in_reaches;
            });
            let counter = bonfire.counter();
            fixture
                .map()
                .sim
                .spawns
                .gameobject_guids
                .insert(counter, bonfire);
            fixture.map().sim.spawn_groups =
                crate::spawn_groups::SpawnGroupStore::from_groups(vec![
                    crate::spawn_groups::SpawnGroup {
                        id: GROUP,
                        name: "Bonfires".to_owned(),
                        creatures: false,
                        max_count: 0,
                        flags: 0,
                        members: vec![crate::spawn_groups::Member {
                            guid: counter,
                            own_entry: BONFIRE,
                            has_spawn_entry: false,
                            chance: 0,
                            slot_id: -1,
                        }],
                        random_entries: Vec::new(),
                        spawn_entries: std::collections::HashMap::new(),
                        respawn_override: None,
                        worldstate_condition: 0,
                        worldstate_expression: 0,
                        string_id: STRING_ID,
                        linked_groups: Vec::new(),
                        formation: None,
                    },
                ]);
            fixture.map().sim.spell_store = std::sync::Arc::new(
                spells::SpellStore::from_templates([script_targeted_spell()]).with_script_targets(
                    [(
                        SPELL,
                        spells::ScriptTarget {
                            kind: BY_STRING_ID,
                            target_entry: STRING_ID,
                            inverse_effect_mask: 0,
                        },
                    )],
                ),
            );
            let spell = script_targeted_spell();
            let resolved = fixture
                .map()
                .resolve_script_near_caster(caster, &spell, bystander);
            (resolved, bystander)
        };
        let (inside, bystander) = resolve(0.5);
        assert_eq!(
            inside,
            Ok(bystander),
            "half a combat reach past the range is in reach"
        );
        let (outside, _) = resolve(1.5);
        assert_eq!(
            outside,
            Err(spells::CastFailure::OUT_OF_RANGE),
            "a reach and a half past the range is not, and it stood just outside"
        );
    }

    /// Inside the spell's maximum range, the script row wins over whatever the client sent.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2789)
    #[tokio::test]
    async fn a_script_target_inside_the_spells_range_is_chosen() {
        let (picked, anchor, _) = resolve_at(RANGE_MAX - 5.0, false);
        assert_eq!(
            picked, anchor,
            "the named creature is within the search radius, so it is the target"
        );
    }

    /// …and outside it, it is not a target at all. This is the assertion the missing radius made
    /// impossible: before it, the anchor won at any distance the broad phase happened to return.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` — the
    /// `foundButOutOfRange` arm (:2790-2791, :2915).
    #[tokio::test]
    async fn a_script_target_beyond_the_spells_range_is_not_chosen() {
        let (picked, anchor, _) = resolve_at(RANGE_MAX + 20.0, false);
        assert_ne!(
            picked, anchor,
            "a named creature past the search radius is out of range, not a target"
        );
    }

    /// The `AOE_LEEWAY` tail rides this radius like every other one out of
    /// `GetSpellRangeAndRadius`. The anchor sits one yard past the range: out of reach standing
    /// still, in reach running.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetSpellRangeAndRadius` (:7557-7559)
    #[tokio::test]
    async fn a_running_casters_script_search_gains_the_aoe_leeway() {
        let (standing, anchor, _) = resolve_at(RANGE_MAX + 1.0, false);
        assert_ne!(
            standing, anchor,
            "a stationary caster gets the bare range and cannot reach one yard past it"
        );
        let (moving, anchor, _) = resolve_at(RANGE_MAX + 1.0, true);
        assert_eq!(
            moving, anchor,
            "a running caster's search gains AOE_LEEWAY, exactly as its radii do"
        );
    }

    /// A fixture with the script-targeted spell resolving `rows`, a player caster at the origin,
    /// and `creatures` of `(entry, x, alive)` down the x axis. Answers the resolution and the
    /// creatures' guids in order.
    fn resolve_rows(
        rows: Vec<spells::ScriptTarget>,
        creatures: &[(u32, f32, bool)],
    ) -> (Result<ObjectGuid, spells::CastFailure>, Vec<ObjectGuid>) {
        let mut fixture =
            TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, RANGE_MAX));
        fixture.map().sim.spell_store = std::sync::Arc::new(
            spells::SpellStore::from_templates([script_targeted_spell()])
                .with_script_targets(rows.into_iter().map(|row| (SPELL, row))),
        );
        let caster = fixture.spawn_player(|_| {});
        let guids: Vec<ObjectGuid> = creatures
            .iter()
            .map(|&(entry, x, alive)| {
                fixture.spawn_creature(|creature: &mut entities::Creature| {
                    creature.entry = entry;
                    creature.position.x = x;
                    creature.health = u32::from(alive) * 100;
                })
            })
            .collect();
        let spell = script_targeted_spell();
        let resolved = fixture
            .map()
            .resolve_script_near_caster(caster, &spell, caster);
        (resolved, guids)
    }

    fn row(kind: u8, inverse_effect_mask: u32) -> spells::ScriptTarget {
        spells::ScriptTarget {
            kind,
            target_entry: ANCHOR_ENTRY,
            inverse_effect_mask,
        }
    }

    /// A `SPELL_TARGET_TYPE_CREATURE` row wants a LIVING creature: an Empty Leaden Collection Phial
    /// used beside a fresh Irradiated Invader corpse 3 yd away and a living one 10 yd away takes
    /// the living one.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2780-2806 —
    /// `AllCreatureEntriesWithLiveStateInObjectRangeCheck(.., alive = type != DEAD, ..)`)
    #[tokio::test]
    async fn a_creature_row_skips_corpses() {
        let (resolved, guids) = resolve_rows(
            vec![row(1, 0)],
            &[(ANCHOR_ENTRY, 3.0, false), (ANCHOR_ENTRY, 10.0, true)],
        );
        assert_eq!(resolved.ok(), guids.get(1).copied());
    }

    /// A `SPELL_TARGET_TYPE_DEAD` row wants a corpse (Atal'ai Corpse Eater's Corpse Eat).
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2780-2806)
    #[tokio::test]
    async fn a_dead_row_finds_a_corpse() {
        let (resolved, guids) = resolve_rows(
            vec![row(2, 0)],
            &[(ANCHOR_ENTRY, 3.0, true), (ANCHOR_ENTRY, 10.0, false)],
        );
        assert_eq!(resolved.ok(), guids.get(1).copied());
    }

    /// With no qualifying creature the cast FAILS — `OUT_OF_RANGE` when one stood just past the
    /// radius, `BAD_TARGETS` when there was none — instead of landing on whatever it was aimed at.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2911-2916)
    #[tokio::test]
    async fn an_unresolved_script_target_fails_the_cast() {
        let (resolved, _) = resolve_rows(vec![row(1, 0)], &[(ANCHOR_ENTRY, 3.0, false)]);
        assert_eq!(resolved, Err(spells::CastFailure::BAD_TARGETS));
        let (resolved, _) = resolve_rows(vec![row(1, 0)], &[(ANCHOR_ENTRY, 45.0, true)]);
        assert_eq!(resolved, Err(spells::CastFailure::OUT_OF_RANGE));
    }

    /// The no-limit sentinel searches 200 yards, and the search VISITS that far: a named creature
    /// and a named object 180 yards out — well past the map's 7×7-cell broad-phase box — are
    /// found. upstream: `Cell::VisitAllObjects(caster, searcher, radius)` /
    /// `Cell::VisitGridObjects(m_trueCaster, checker, radius)`, whose cell area is the radius
    /// itself (`Cell::CalculateCellArea`), not the visibility neighbourhood.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2744-2747,
    /// :2767-2769, :2797-2799)
    #[tokio::test]
    async fn a_sentinel_range_search_reaches_past_the_broad_phase_box() {
        /// The `SpellRange.dbc` "no range limit" row's max range.
        const NO_RANGE_LIMIT: f32 = 50_000.0;
        const FAR: f32 = 180.0;
        const OBJECT_ENTRY: u32 = 181_288;
        let resolve = |kind: u8, entry: u32, object: bool| {
            let mut fixture = TestMap::new()
                .with_dbc(|dbc| dbc.push_spell_range(RANGE_INDEX, 0.0, NO_RANGE_LIMIT));
            fixture.map().sim.spell_store = std::sync::Arc::new(
                spells::SpellStore::from_templates([script_targeted_spell()]).with_script_targets(
                    [(
                        SPELL,
                        spells::ScriptTarget {
                            kind,
                            target_entry: entry,
                            inverse_effect_mask: 0,
                        },
                    )],
                ),
            );
            let caster = fixture.spawn_player(|_| {});
            let bystander = fixture.spawn_player(|_| {});
            let found = if object {
                fixture.spawn_gameobject(|go| {
                    go.entry = entry;
                    go.position.x = FAR;
                })
            } else {
                fixture.spawn_creature(|creature: &mut entities::Creature| {
                    creature.entry = entry;
                    creature.position.x = FAR;
                })
            };
            let spell = script_targeted_spell();
            let resolved = fixture
                .map()
                .resolve_script_near_caster(caster, &spell, bystander);
            (resolved, found, bystander)
        };
        let (resolved, anchor, _) = resolve(1, ANCHOR_ENTRY, false);
        assert_eq!(
            resolved,
            Ok(anchor),
            "a named creature 180 yd out is inside the 200 yd sentinel search"
        );
        let (resolved, _, bystander) = resolve(0, OBJECT_ENTRY, true);
        assert_eq!(
            resolved,
            Ok(bystander),
            "a named object 180 yd out is inside the 200 yd sentinel search"
        );
    }

    /// A row whose `inverseEffectMask` excludes the effect is not used for it.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckScriptTargeting` (:2723-2725 —
    /// `CanNotHitWithSpellEffect(effIndex)`)
    #[tokio::test]
    async fn a_row_masked_off_the_effect_is_not_used() {
        let (resolved, _) = resolve_rows(vec![row(1, 0b001)], &[(ANCHOR_ENTRY, 3.0, true)]);
        assert_eq!(resolved, Err(spells::CastFailure::BAD_TARGETS));
    }
}
