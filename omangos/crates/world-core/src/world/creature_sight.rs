//! Creatures noticing creatures: `MoveInLineOfSight` for every unit a player does not drive.
//!
//! Upstream runs `MoveInLineOfSight` from the `UnitVisitObjectsInRangeNotifyEvent` a relocation
//! schedules, in both directions over every unit in reach, which is how a guard engages the mob
//! that wanders into town with no player near. The port's aggro scan looks outward from the players
//! and what they own, because most of a map's creatures are never anybody's enemy; this module is
//! the rest of it.
//!
//! It keeps that cost flat by never asking a creature what it can see until its surroundings say
//! the answer can be anything: on the [`AIRelocationNotifyDelay`] beat, [`MapState::creature_sight_sweep`]
//! takes the cells a player or active object keeps alive (upstream updates no creature elsewhere),
//! reduces each to the faction templates standing in it, and joins neighbouring cells on those
//! alone. The population of a cell does not enter into the join, and a wild camp whose factions
//! are at peace with everything around it costs one lookup per pair of templates. Only the
//! creatures that survive reach [`MapState::creatures_sighted_by`]'s per-unit walk.
//!
//! [`AIRelocationNotifyDelay`]: crate::config::Visibility::ai_relocation_notify_delay

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use foldhash::fast::RandomState;
use shared::ObjectGuid;
use tokio::time::Instant;

use super::{
    MapData, MapState, aggro_radius_with, auras, can_initiate_attack, distance_3d,
    pet_aggro_radius, pets,
};
use crate::entities::Entity;
use crate::maps::{CELLS_PER_MAP, CellPair, Map};

/// upstream: classic/src/game/Entities/Unit.h `MAX_CREATURE_ATTACK_RADIUS`
const MAX_CREATURE_ATTACK_RADIUS: f32 = 45.0;
/// How far above a melee creature a flier stays out of its sight.
/// upstream: classic/src/game/Entities/Creature.h `CREATURE_Z_ATTACK_RANGE_MELEE`
const CREATURE_Z_ATTACK_RANGE_MELEE: f32 = 3.0;
/// The same for a ranged creature.
/// upstream: classic/src/game/Entities/Creature.h `CREATURE_Z_ATTACK_RANGE_RANGED`
const CREATURE_Z_ATTACK_RANGE_RANGED: f32 = 15.0;

impl MapState {
    /// Runs `MoveInLineOfSight` for every creature that has someone to see, on the
    /// `AIRelocationNotifyDelay` beat. A pet looks through `PetAI`, a charm that kept its AI through
    /// [`acquire_targets_of_charmed`](Self::acquire_targets_of_charmed), a companion is passive and
    /// a totem sees nobody. A guardian looks like anyone: `GuardianAI` inherits the base
    /// `MoveInLineOfSight`, and its summon leaves the react state at aggressive.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h
    /// `CreatureVisitObjectsNotifier::Visit(CreatureMapType&)` and `CreatureVisitCreatureWorker`,
    /// classic/src/game/Entities/Unit.cpp `UnitVisitObjectsInRangeNotifyEvent::Execute`
    /// (:10932-10947), classic/src/game/AI/BaseAI/TotemAI.cpp `TotemAI::IsVisible` (:117),
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonCritter` (:5101-5103)
    pub(super) fn creature_sight_sweep(&mut self, interval: Duration, now: Instant) {
        if self
            .sim
            .respawn
            .next_creature_sight
            .is_some_and(|at| now < at)
        {
            return;
        }
        self.sim.respawn.next_creature_sight = Some(now + interval);
        let in_dungeon = self.map_is_dungeon();
        for scanner in self.creature_sight_candidates() {
            let companion = self
                .sim
                .guardian_owner
                .get(&scanner)
                .is_some_and(|owner| self.sim.summons.companions.get(owner) == Some(&scanner));
            if self.sim.controlled.get(scanner).is_some() || companion || self.sim.is_totem(scanner)
            {
                continue;
            }
            let enemies = self.creatures_sighted_by(scanner, in_dungeon, now);
            self.act_on_sight(scanner, enemies, in_dungeon, now);
        }
    }

    /// The living creatures in a kept-alive cell with an enemy template within sight of the cell,
    /// in guid order: the only ones [`creatures_sighted_by`](Self::creatures_sighted_by) has
    /// anything to find for. The reach of the join is upstream's notifier radius for a creature of
    /// ordinary detection; one that detects further looks for itself.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `UnitVisitObjectsInRangeNotifyEvent::Execute`
    /// (`std::max(GetDetectionRange(), MAX_CREATURE_ATTACK_RADIUS) * RATE_CREATURE_AGGRO`), and the
    /// `CanAttackOnSight` → `IsEnemy` faction arm, here applied ahead of the unit walk
    pub(super) fn creature_sight_candidates(&mut self) -> Vec<ObjectGuid> {
        let cells = self.sim.map.occupied_cells_seen_from(self.live_positions());
        let aggro_rate = self.sim.config.rate.creature.aggro;
        let reach = Map::cells_spanned_by(MAX_CREATURE_ATTACK_RADIUS * aggro_rate);
        let beyond_reach = |range: f32| range > MAX_CREATURE_ATTACK_RADIUS;
        let far_entries: HashSet<u32, RandomState> = self
            .sim
            .detection_ranges
            .iter()
            .filter(|&(_, &range)| beyond_reach(range))
            .map(|(&entry, _)| entry)
            .collect();
        let mut candidates: Vec<ObjectGuid> = self
            .sim
            .detection_range_overrides
            .iter()
            .filter(|&(_, &range)| beyond_reach(range))
            .map(|(&creature, _)| creature)
            .collect();
        let mut enmity = std::mem::take(&mut self.sim.respawn.faction_enmity);
        let templates: HashMap<CellPair, Vec<u32>, RandomState> = cells
            .iter()
            .map(|&cell| (cell, self.templates_in_cell(cell)))
            .collect();
        let mut armed: Vec<u32> = Vec::new();
        for (&cell, here) in &templates {
            armed.clear();
            let (x0, x1) = sweep_span(cell.x, reach);
            let (y0, y1) = sweep_span(cell.y, reach);
            for &faction in here {
                let mut hostile_to = |other: u32| {
                    *enmity
                        .entry((faction, other))
                        .or_insert_with(|| self.sim.dbc.is_hostile(faction, other))
                };
                // A neighbour outside the kept-alive cells is still there to be seen.
                let enemy_near = (x0..=x1).any(|x| {
                    (y0..=y1).any(|y| {
                        let cell = CellPair { x, y };
                        match templates.get(&cell) {
                            Some(there) => there.iter().any(|&other| hostile_to(other)),
                            None => self
                                .sim
                                .map
                                .creatures_in_cell(cell)
                                .any(|c| c.health > 0 && hostile_to(c.faction)),
                        }
                    })
                });
                if enemy_near {
                    armed.push(faction);
                }
            }
            if armed.is_empty() && far_entries.is_empty() {
                continue;
            }
            candidates.extend(
                self.sim
                    .map
                    .creatures_in_cell(cell)
                    .filter(|creature| {
                        creature.health > 0
                            && (armed.contains(&creature.faction)
                                || far_entries.contains(&creature.entry))
                    })
                    .map(|creature| creature.guid),
            );
        }
        self.sim.respawn.faction_enmity = enmity;
        candidates.sort_unstable_by_key(|guid| guid.raw());
        candidates.dedup();
        candidates
    }

    /// The distinct faction templates of the living creatures in `cell`.
    fn templates_in_cell(&self, cell: CellPair) -> Vec<u32> {
        let mut factions: Vec<u32> = self
            .sim
            .map
            .creatures_in_cell(cell)
            .filter(|creature| creature.health > 0)
            .map(|creature| creature.faction)
            .collect();
        factions.sort_unstable();
        factions.dedup();
        factions
    }

    /// The tail of `MoveInLineOfSight` for what `scanner` sighted: an enemy it can reach is
    /// attacked while it has no victim and no combat, and on a dungeon map every further one is
    /// engaged without changing the victim. Anywhere else the first one ends the look.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:98-101,
    /// `isInAccessablePlaceFor`) and `UnitAI::DetectOrAttack` (:533-547)
    pub(super) fn act_on_sight(
        &mut self,
        scanner: ObjectGuid,
        enemies: Vec<ObjectGuid>,
        in_dungeon: bool,
        now: Instant,
    ) {
        for enemy in enemies {
            if !self.is_in_accessible_place_for(enemy, scanner) {
                continue;
            }
            if !self.sim.melee.state.contains_key(&scanner)
                && !self.sim.unit_in_combat(scanner.raw())
            {
                self.begin_attack(scanner, enemy, now);
            } else if in_dungeon {
                self.engage_in_combat_with(scanner, enemy, now);
            } else {
                break;
            }
        }
    }

    /// Whether `creature` runs `GuardAI`, which looks with no regard for its react state or for
    /// being neutral to all, and stops at a victim on any map: a guard with neither an `EventAI`
    /// nor a script of its own.
    ///
    /// upstream: classic/src/game/AI/CreatureAISelector.cpp `FactorySelector::selectAI` (:45-64)
    /// and classic/src/game/AI/BaseAI/GuardAI.cpp `GuardAI::MoveInLineOfSight` (:36-92)
    fn runs_guard_ai(&self, creature: ObjectGuid) -> bool {
        matches!(self.sim.map.get(creature), Some(Entity::Creature(c)) if c.guard)
            && !self.sim.ai.contains_key(&creature)
            && !self.sim.scripts.creatures.contains_key(&creature)
    }

    /// `scanner`'s own gates on `MoveInLineOfSight`: whether it looks around at all.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:68-90) and
    /// classic/src/game/AI/BaseAI/GuardAI.cpp `GuardAI::MoveInLineOfSight` (:36-42), behind
    /// classic/src/game/Grids/GridNotifiersImpl.h `CreatureVisitCreatureWorker`
    fn looks_around(&self, scanner: ObjectGuid, in_dungeon: bool, now: Instant) -> bool {
        let Some(Entity::Creature(me)) = self.sim.map.get(scanner) else {
            return false;
        };
        let guard_ai = self.runs_guard_ai(scanner);
        let react = self
            .sim
            .react_states
            .get(&scanner)
            .copied()
            .unwrap_or(pets::REACT_AGGRESSIVE);
        let suspended = self
            .sim
            .respawn
            .aggro_suspended_until
            .get(&scanner)
            .is_some_and(|&until| now < until);
        let fighting = self.sim.melee.state.contains_key(&scanner);
        me.health != 0
            && (guard_ai
                || (react == pets::REACT_AGGRESSIVE && !self.sim.dbc.is_neutral_to_all(me.faction)))
            && !suspended
            && can_initiate_attack(me.unit_flags)
            && !(fighting && (guard_ai || !in_dungeon))
            && !self.sim.sight_suspended(scanner)
            && !self.sim.script_sees_for_itself(scanner)
    }

    /// The creatures `scanner` would act on sight of, in `entities_within` order: those it may
    /// attack on sight, inside its aggro radius for them, visible to it, in line of sight, and not
    /// already on its threat list. `scanner`'s own gates come first: it must be able
    /// to open a fight (aggressive, not a non-combat marker, not fresh off a respawn, not evading
    /// or under crowd control), and only on a dungeon map does it look further while it holds a
    /// victim.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:68-102) over
    /// classic/src/game/Entities/Unit.cpp `Unit::GetAttackDistance` (:11768-11807), behind
    /// classic/src/game/Grids/GridNotifiersImpl.h `UnitVisitObjectsNotifierWorker` (the
    /// `LOST_CONTROL`, evade and `IsVisible` gates)
    pub(super) fn creatures_sighted_by(
        &self,
        scanner: ObjectGuid,
        in_dungeon: bool,
        now: Instant,
    ) -> Vec<ObjectGuid> {
        if !self.looks_around(scanner, in_dungeon, now) {
            return Vec::new();
        }
        let Some(Entity::Creature(me)) = self.sim.map.get(scanner) else {
            return Vec::new();
        };
        let detection = self.sim.creature_detection_range(scanner);
        let aggro_rate = self.sim.config.rate.creature.aggro;
        let detect_mod =
            self.sim
                .aura
                .book
                .modifier_total(scanner, auras::AURA_MOD_DETECT_RANGE, 0);
        let los = match self.nav.as_ref() {
            Some(nav) => nav.los_view(),
            None => nav::LosView::empty(),
        };
        let can_fly = self
            .sim
            .inhabit_types
            .get(&me.entry)
            .is_some_and(|inhabit| inhabit & crate::entities::INHABIT_AIR != 0)
            || me.hover;
        let flier_clearance = if self.sim.ranged.is_ranged_unit(scanner) {
            CREATURE_Z_ATTACK_RANGE_RANGED
        } else {
            CREATURE_Z_ATTACK_RANGE_MELEE
        };
        let sight = self.ai_sight_distance(scanner);
        let radius = detection.max(MAX_CREATURE_ATTACK_RADIUS) * aggro_rate;
        let threat_list = self.sim.threat_state.table.get(&scanner);
        self.sim
            .map
            .entities_within(&me.position, radius)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Creature(other) if other.guid != scanner => Some(other),
                _ => None,
            })
            .filter(|other| {
                let enemy = other.guid;
                let distance = distance_3d(&me.position, &other.position);
                if distance > radius
                    || distance > sight
                    || threat_list.is_some_and(|list| list.contains_key(&enemy))
                    || (other.hover
                        && !can_fly
                        && (me.position.z - other.position.z).abs() > flier_clearance)
                    || !self.can_attack_on_sight(scanner, enemy)
                {
                    return false;
                }
                let enemy_mod =
                    self.sim
                        .aura
                        .book
                        .modifier_total(enemy, auras::AURA_MOD_DETECTED_RANGE, 0);
                let client_driven = self.client_controlling(enemy).is_some();
                let aggro_radius = if self.player_controlled(enemy) && !client_driven {
                    pet_aggro_radius
                } else {
                    aggro_radius_with
                };
                distance
                    <= aggro_radius(
                        detection,
                        aggro_rate,
                        detect_mod + enemy_mod,
                        self.sim.level_for_target(enemy, scanner),
                        self.sim.level_for_target(scanner, enemy),
                    )
                    && self.visible_to_creature(enemy, scanner)
                    && los.line_of_sight(
                        (me.position.x, me.position.y, me.position.z + 2.0),
                        (other.position.x, other.position.y, other.position.z + 2.0),
                        nav::IGNORE_M2,
                    )
            })
            .map(|other| other.guid)
            .collect()
    }
}

impl MapData {
    /// Whether `creature` is in no state to look at all, whoever it would be looking at: out of
    /// control, stunned, or evading. Reads off this `Sync` view so the player's scan can ask it
    /// from the parallel compute.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `UnitVisitObjectsNotifierWorker`
    /// (`UNIT_STAT_LOST_CONTROL`, `IsInEvadeMode`) and the `UNIT_STAT_STUNNED` arm of
    /// classic/src/game/Entities/Creature.cpp `Creature::CanInitiateAttack` (:2273)
    pub(super) fn sight_suspended(&self, creature: ObjectGuid) -> bool {
        self.in_evade_mode(creature)
            || self.evading_home(creature)
            || self.flagged_crowd_controlled(creature)
            || self.aura.crowd_controlled(creature)
    }

    /// upstream: classic/src/game/Combat/CombatManager.h `CombatManager::IsInEvadeMode`
    pub(super) fn in_evade_mode(&self, unit: ObjectGuid) -> bool {
        self.melee.evade_timer.contains_key(&unit)
    }

    /// upstream: `UNIT_STAT_RETREATING`'s sibling in `MoveTargetedHome`: the home run after an evade.
    pub(super) fn evading_home(&self, unit: ObjectGuid) -> bool {
        self.motion_state
            .arrivals
            .get(&unit)
            .is_some_and(|&(move_type, ..)| move_type == crate::scripts::HOME_MOTION_TYPE)
            && !self.melee.state.contains_key(&unit)
    }

    /// Whether the unit flags hold a stun, confusion or fear.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::IsCrowdControlled`
    pub(super) fn flagged_crowd_controlled(&self, unit: ObjectGuid) -> bool {
        /// upstream: Unit.h `UNIT_FLAG_STUNNED` (`:484`).
        const UNIT_FLAG_STUNNED: u32 = 0x0004_0000;
        /// upstream: Unit.h `UNIT_FLAG_CONFUSED` (`:487`).
        const UNIT_FLAG_CONFUSED: u32 = 0x0040_0000;
        /// upstream: Unit.h `UNIT_FLAG_FLEEING` (`:488`).
        const UNIT_FLAG_FLEEING: u32 = 0x0080_0000;
        self.map.get(unit).is_some_and(|entity| {
            entity.unit_flags() & (UNIT_FLAG_STUNNED | UNIT_FLAG_CONFUSED | UNIT_FLAG_FLEEING) != 0
        })
    }

    /// Whether `creature`'s script does its own looking.
    /// [`CreatureScript::sees_for_itself`](crate::scripts::CreatureScript::sees_for_itself).
    pub(super) fn script_sees_for_itself(&self, creature: ObjectGuid) -> bool {
        self.scripts
            .creatures
            .get(&creature)
            .is_some_and(|script| script.sees_for_itself())
    }
}

/// The cells `reach` to either side of `cell`, kept on the map.
fn sweep_span(cell: u32, reach: u32) -> (u32, u32) {
    (
        cell.saturating_sub(reach),
        (cell + reach).min(CELLS_PER_MAP - 1),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use shared::ObjectGuid;
    use tokio::time::Instant;

    use crate::entities::Creature;
    use crate::spells;
    use crate::world::harness::TestMap;
    use crate::world::pets;
    use dbc::Dbc;

    /// The town's faction template: hostile to [`MONSTER`] alone.
    const TOWN: u32 = 11;
    /// The wild's faction template: hostile to nobody but players.
    const MONSTER: u32 = 14;
    /// A third party, at peace with both.
    const NEUTRAL: u32 = 7;
    /// `CREATURE_EXTRA_FLAG_NO_AGGRO_ON_SIGHT`.
    const NO_AGGRO_ON_SIGHT: u32 = 0x2;
    const INTERVAL: Duration = Duration::from_secs(1);

    fn town_factions(dbc: &mut Dbc) {
        dbc.push_faction_template(TOWN, 0, 0b0010, 0b0010, 0b1000);
        dbc.push_faction_template(MONSTER, 0, 0b1000, 0b1000, 0b0001);
        dbc.push_faction_template(NEUTRAL, 0, 0b0100, 0b0100, 0b0001);
    }

    fn town_map() -> TestMap {
        TestMap::new().with_dbc(town_factions)
    }

    fn spawn(
        fixture: &mut TestMap,
        faction: u32,
        x: f32,
        build: impl FnOnce(&mut Creature),
    ) -> ObjectGuid {
        fixture.spawn_creature(|creature| {
            creature.faction = faction;
            creature.health = 1_000;
            creature.max_health = 1_000;
            creature.position.x = x;
            build(creature);
        })
    }

    fn victim_of(fixture: &mut TestMap, creature: ObjectGuid) -> Option<ObjectGuid> {
        fixture
            .map()
            .sim
            .melee
            .state
            .get(&creature)
            .map(|fight| fight.target)
    }

    fn sweep(fixture: &mut TestMap, now: Instant) {
        fixture.map().creature_sight_sweep(INTERVAL, now);
    }

    /// **The defect.** A guard sees a hostile mob with no player's scan to carry it: the sweep
    /// starts from the cells a player keeps alive, 80 yards off here, well outside either's aggro
    /// radius of him, and neither the guard nor the mob is hostile to him.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `CreatureVisitCreatureWorker` →
    /// classic/src/game/AI/BaseAI/GuardAI.cpp `GuardAI::MoveInLineOfSight` (:83-91)
    #[tokio::test]
    async fn a_guard_engages_a_hostile_mob_on_sight() {
        // Arrange
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 80.0);
        let guard = spawn(&mut fixture, TOWN, 0.0, |creature| creature.guard = true);
        let mob = spawn(&mut fixture, MONSTER, 10.0, |_| {});

        // Act
        fixture.map().acquire_targets(Instant::now());

        // Assert
        assert_eq!(victim_of(&mut fixture, guard), Some(mob));
        assert!(
            fixture.map().sim.unit_in_combat(mob.raw()),
            "AttackStart engages both sides"
        );
    }

    /// The mob's own end of the walk runs too: nothing about this is guards' work.
    /// `MoveInLineOfSight` is directional, so the side that holds no enmity does not open.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `CreatureVisitCreatureWorker` (both
    /// directions) over classic/src/game/Entities/Relations.cpp `Unit::CanAttackOnSight` (:1160)
    #[tokio::test]
    async fn enmity_on_sight_runs_one_way() {
        // Arrange: the mob's template names the town's group; the town's names nobody here.
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(TOWN, 0, 0b0010, 0b0010, 0);
            dbc.push_faction_template(MONSTER, 0, 0b1000, 0b1000, 0b0010);
        });
        fixture.spawn_player(|player| player.position.x = 80.0);
        let town = spawn(&mut fixture, TOWN, 0.0, |_| {});
        let mob = spawn(&mut fixture, MONSTER, 10.0, |_| {});

        // Act
        sweep(&mut fixture, Instant::now());

        // Assert
        assert_eq!(victim_of(&mut fixture, mob), Some(town));
        assert_eq!(
            victim_of(&mut fixture, town),
            None,
            "and takes no victim of its own"
        );
    }

    /// No player, no active object: nothing updates, and so nothing fights.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Update` (only the cells around
    /// `m_mapRefManager` and `m_activeNonPlayers` are visited)
    #[tokio::test]
    async fn creatures_nobody_keeps_alive_do_not_look() {
        // Arrange
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 4_000.0);
        let guard = spawn(&mut fixture, TOWN, 0.0, |_| {});
        spawn(&mut fixture, MONSTER, 10.0, |_| {});

        // Act
        sweep(&mut fixture, Instant::now());

        // Assert
        assert_eq!(victim_of(&mut fixture, guard), None);
    }

    /// Each of `MoveInLineOfSight`'s own gates: no-aggro and defensive spawns stay out of it, a
    /// passing mob beyond the aggro radius is not seen, a mob immune to NPCs cannot be attacked,
    /// and a fresh respawn has not noticed anyone yet.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:86-96,
    /// `HasReactState(REACT_AGGRESSIVE)`, `CanInitiateAttack`), classic/src/game/AI/BaseAI/
    /// CreatureAI.cpp `CreatureAI::CreatureAI` (:39-42), classic/src/game/Entities/Unit.cpp
    /// `Unit::GetAttackDistance` and `Unit::CanAttack` (Relations.cpp:376)
    #[tokio::test]
    async fn the_gates_of_a_creatures_sight_hold() {
        const IMMUNE_TO_NPC: u32 = 0x0000_0200;
        const SPAWN_DEFENSIVE: u32 = 0x0400_0000;
        type Build = fn(&mut Creature);
        let now = Instant::now();
        let cases: [(&str, Build, f32, Build); 5] = [
            (
                "no aggro",
                |c| c.extra_flags = NO_AGGRO_ON_SIGHT,
                10.0,
                |_| {},
            ),
            (
                "defensive",
                |c| c.static_flags[1] = SPAWN_DEFENSIVE,
                10.0,
                |_| {},
            ),
            ("out of radius", |_| {}, 40.0, |_| {}),
            ("immune", |_| {}, 10.0, |c| c.unit_flags = IMMUNE_TO_NPC),
            ("control", |_| {}, 10.0, |_| {}),
        ];
        for (name, scanner_build, at, target_build) in cases {
            let mut fixture = town_map();
            fixture.spawn_player(|player| player.position.x = 80.0);
            let scanner = spawn(&mut fixture, TOWN, 0.0, scanner_build);
            spawn(&mut fixture, MONSTER, at, target_build);
            fixture.map().init_creature_ai(scanner, 0, now);
            if name == "control" {
                sweep(&mut fixture, now);
                assert!(victim_of(&mut fixture, scanner).is_some(), "{name}");
            } else {
                sweep(&mut fixture, now);
                assert_eq!(victim_of(&mut fixture, scanner), None, "{name}");
            }
        }

        // A respawn's aggro delay.
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 80.0);
        let scanner = spawn(&mut fixture, TOWN, 0.0, |_| {});
        spawn(&mut fixture, MONSTER, 10.0, |_| {});
        fixture
            .map()
            .sim
            .respawn
            .aggro_suspended_until
            .insert(scanner, now + INTERVAL);
        sweep(&mut fixture, now);
        assert_eq!(victim_of(&mut fixture, scanner), None, "suspended");
    }

    /// `GuardAI` never asks about the react state: a no-aggro guard with neither `EventAI` nor a
    /// script still looks, which an ordinary creature in the same spawn does not.
    ///
    /// upstream: classic/src/game/AI/BaseAI/GuardAI.cpp `GuardAI::MoveInLineOfSight` (:36-92)
    #[tokio::test]
    async fn guard_ai_looks_whatever_its_react_state() {
        // Arrange
        let now = Instant::now();
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 80.0);
        let guard = spawn(&mut fixture, TOWN, 0.0, |creature| {
            creature.guard = true;
            creature.extra_flags = NO_AGGRO_ON_SIGHT;
        });
        let mob = spawn(&mut fixture, MONSTER, 10.0, |_| {});
        fixture.map().init_creature_ai(guard, 0, now);

        // Act
        sweep(&mut fixture, now);

        // Assert
        assert_eq!(
            fixture.map().sim.react_states.get(&guard),
            Some(&pets::REACT_DEFENSIVE),
            "the constructor's REACT_DEFENSIVE stands"
        );
        assert_eq!(victim_of(&mut fixture, guard), Some(mob));
    }

    /// A monster standing `distance` yards from a level-one player it is hostile to, for the
    /// player's scan.
    fn hostile_pair(
        distance: f32,
        build: impl FnOnce(&mut Creature),
    ) -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(TOWN, 0, 0b0010, 0b0010, 0);
            dbc.push_faction_template(MONSTER, 0, 0b1000, 0b1000, 0b0010);
        });
        let player = fixture.spawn_player(|player| {
            player.position.x = distance;
            player.charm_faction = Some(TOWN);
        });
        let monster = spawn(&mut fixture, MONSTER, 0.0, build);
        (fixture, player, monster)
    }

    /// A marker aura of `kind` with base value `value`.
    fn aura_spell(id: u32, kind: u32, value: i32) -> spells::SpellTemplate {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [kind, 0, 0];
        spell.base_points = [value, 0, 0];
        spell
    }

    fn give_aura(fixture: &mut TestMap, unit: ObjectGuid, spell: &spells::SpellTemplate) {
        let now = Instant::now();
        let rolled = [(0, spell.base_points[0].unsigned_abs()), (0, 0), (0, 0)];
        fixture
            .map()
            .sim
            .aura
            .book
            .apply_passive(unit, spell, rolled, now.into(), None, None);
    }

    /// `UnitVisitObjectsNotifierWorker` gates every look, the player's end of the walk as much as
    /// the creature's: a creature out of control or evading is nobody's scanner, and
    /// `CanInitiateAttack` refuses a stunned one.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `PlayerVisitCreatureWorker` (:59-65),
    /// classic/src/game/Entities/Creature.cpp `Creature::CanInitiateAttack` (:2271-2283)
    #[tokio::test]
    async fn a_creature_out_of_action_does_not_open_on_a_player() {
        const UNIT_FLAG_STUNNED: u32 = 0x0004_0000;
        const UNIT_FLAG_CONFUSED: u32 = 0x0040_0000;
        const UNIT_FLAG_FLEEING: u32 = 0x0080_0000;
        let now = Instant::now();
        for flag in [UNIT_FLAG_STUNNED, UNIT_FLAG_CONFUSED, UNIT_FLAG_FLEEING] {
            // Arrange
            let (mut fixture, _, monster) = hostile_pair(5.0, |c| c.unit_flags |= flag);

            // Act
            fixture.map().acquire_targets(now);

            // Assert
            assert_eq!(victim_of(&mut fixture, monster), None, "flag {flag:#x}");
        }

        // Arrange: evading.
        let (mut fixture, _, monster) = hostile_pair(5.0, |_| {});
        fixture.map().sim.melee.evade_timer.insert(monster, now);

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), None, "evading");

        // Arrange: the control.
        let (mut fixture, player, monster) = hostile_pair(5.0, |_| {});

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), Some(player));
    }

    /// A water-only creature leaves the player on the bank alone.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:98-99) over
    /// classic/src/game/Entities/Unit.cpp `Unit::isInAccessablePlaceFor` (:4460-4465)
    #[tokio::test]
    async fn a_swimmer_does_not_open_on_a_player_on_land() {
        const SWIMMER: u32 = 90_521;
        // Arrange
        let now = Instant::now();
        let (mut fixture, _, monster) = hostile_pair(5.0, |c| c.entry = SWIMMER);
        fixture.map().sim.inhabit_types = std::sync::Arc::new(std::collections::HashMap::from([(
            SWIMMER,
            crate::entities::INHABIT_WATER,
        )]));

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), None);
    }

    /// A script whose `MoveInLineOfSight` does not chain to the base is the whole of that
    /// creature's look: neither end of the walk may open a fight for it, and it answers no help
    /// check either, which sits in the same base call.
    ///
    /// upstream: `npc_isillienAI::MoveInLineOfSight` ("attack only on request") in
    /// `western_plaguelands.cpp`, classic/src/game/AI/BaseAI/UnitAI.cpp (:83-84)
    #[tokio::test]
    async fn a_script_with_its_own_sight_opens_on_nobody() {
        struct OwnSight;
        impl crate::scripts::CreatureScript for OwnSight {
            fn sees_for_itself(&self) -> bool {
                true
            }
        }
        let now = Instant::now();

        // Arrange: a player in reach.
        let (mut fixture, _, monster) = hostile_pair(5.0, |_| {});
        fixture
            .map()
            .sim
            .scripts
            .creatures
            .insert(monster, Box::new(OwnSight));

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), None, "the player's scan");

        // Arrange: an enemy creature in reach.
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 80.0);
        let town = spawn(&mut fixture, TOWN, 0.0, |_| {});
        spawn(&mut fixture, MONSTER, 10.0, |_| {});
        fixture
            .map()
            .sim
            .scripts
            .creatures
            .insert(town, Box::new(OwnSight));

        // Act
        sweep(&mut fixture, now);

        // Assert
        assert_eq!(victim_of(&mut fixture, town), None, "the creature sweep");

        // Arrange: a friend fighting beside it.
        let mut fixture = town_map();
        let foe = spawn(&mut fixture, MONSTER, 3.0, |_| {});
        let friend = spawn(&mut fixture, TOWN, 0.0, |_| {});
        let neighbour = spawn(&mut fixture, TOWN, 1.0, |_| {});
        fixture
            .map()
            .sim
            .scripts
            .creatures
            .insert(neighbour, Box::new(OwnSight));
        fixture.map().begin_attack(friend, foe, now);

        // Act
        fixture.map().check_for_help(now + Duration::from_secs(10));

        // Assert
        assert_eq!(victim_of(&mut fixture, neighbour), None, "the help check");
    }

    /// A player's Mechanical Dragonling goes for what it sees: a guardian keeps
    /// `UnitAI::m_reactState`'s `REACT_AGGRESSIVE`, because `Spell::EffectSummonGuardian` is the one
    /// summon that names no react state, and `GuardianAI` inherits `MoveInLineOfSight`. A
    /// companion is set passive and does not.
    ///
    /// upstream: classic/src/game/AI/BaseAI/GuardianAI.h (:31), classic/src/game/AI/BaseAI/UnitAI.cpp
    /// (:51), classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonGuardian` (:2978-2979),
    /// `Spell::EffectSummonCritter` (:5101-5103)
    #[tokio::test]
    async fn a_guardian_looks_for_itself_and_a_companion_does_not() {
        let now = Instant::now();
        let arrange = |companion: bool| {
            let mut fixture = town_map();
            let owner = fixture.spawn_player(|player| player.position.x = 80.0);
            let guardian = spawn(&mut fixture, TOWN, 0.0, |_| {});
            let mob = spawn(&mut fixture, MONSTER, 10.0, |_| {});
            fixture.map().sim.guardian_owner.insert(guardian, owner);
            if companion {
                fixture.map().sim.summons.companions.insert(owner, guardian);
            }
            (fixture, guardian, mob)
        };

        // Arrange
        let (mut fixture, guardian, mob) = arrange(false);

        // Act
        sweep(&mut fixture, now);

        // Assert
        assert_eq!(victim_of(&mut fixture, guardian), Some(mob));

        // Arrange
        let (mut fixture, companion, _) = arrange(true);

        // Act
        sweep(&mut fixture, now);

        // Assert
        assert_eq!(victim_of(&mut fixture, companion), None);
    }

    /// `IsVisible` is the whole of `IsVisibleForOrDetect`, not its stealth half: an invisible mob
    /// is no sighting for a creature that cannot detect it, and a detecting one sees it. 39 live
    /// spells carry the aura, and pets use it (the imp's Phase Shift).
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::IsVisible` (:662-665) over
    /// classic/src/game/Entities/Unit.cpp `Unit::IsVisibleForOrDetect` (:8214-8240)
    #[tokio::test]
    async fn an_invisible_creature_is_no_sighting_unless_detected() {
        const AURA_MOD_INVISIBILITY: u32 = 18;
        const AURA_MOD_INVISIBILITY_DETECTION: u32 = 19;
        let invisibility = aura_spell(90_522, AURA_MOD_INVISIBILITY, 300);
        let detection = aura_spell(90_523, AURA_MOD_INVISIBILITY_DETECTION, 300);
        let now = Instant::now();
        for detects in [false, true] {
            // Arrange
            let mut fixture = town_map();
            fixture.spawn_player(|player| player.position.x = 80.0);
            let town = spawn(&mut fixture, TOWN, 0.0, |_| {});
            let mob = spawn(&mut fixture, MONSTER, 10.0, |_| {});
            give_aura(&mut fixture, mob, &invisibility);
            if detects {
                give_aura(&mut fixture, town, &detection);
            }

            // Act
            sweep(&mut fixture, now);

            // Assert
            assert_eq!(victim_of(&mut fixture, town), detects.then_some(mob));
        }
    }

    /// The player's scan asks the same question: an invisibility potion hides its drinker.
    ///
    /// upstream: classic/src/game/Grids/GridNotifiersImpl.h `PlayerVisitCreatureWorker` (:63)
    #[tokio::test]
    async fn an_invisible_player_draws_no_aggro() {
        const AURA_MOD_INVISIBILITY: u32 = 18;
        // Arrange
        let (mut fixture, player, monster) = hostile_pair(5.0, |_| {});
        give_aura(
            &mut fixture,
            player,
            &aura_spell(90_522, AURA_MOD_INVISIBILITY, 300),
        );

        // Act
        fixture.map().acquire_targets(Instant::now());

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), None);
    }

    /// Stealth is "always invisible from back", and is lost the moment anybody attacks the unit.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsVisibleForOrDetect` (:8260-8274)
    #[tokio::test]
    async fn stealth_hides_from_behind_until_somebody_attacks() {
        const AURA_MOD_STEALTH: u32 = 16;
        let stealth = aura_spell(90_524, AURA_MOD_STEALTH, 0);
        let now = Instant::now();
        let arrange = |x: f32| {
            let (mut fixture, player, monster) = hostile_pair(x, |c| c.position.orientation = 0.0);
            give_aura(&mut fixture, player, &stealth);
            (fixture, player, monster)
        };

        // Arrange: in the open, in front of it.
        let (mut fixture, player, monster) = arrange(5.0);

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), Some(player), "in front");

        // Arrange: behind it.
        let (mut fixture, _, monster) = arrange(-5.0);

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), None, "behind");

        // Arrange: behind it, with a fight on.
        let (mut fixture, player, monster) = arrange(-5.0);
        let attacker = fixture.spawn_creature(|creature| creature.position.x = -6.0);
        fixture.map().begin_attack(attacker, player, now);

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(
            victim_of(&mut fixture, monster),
            Some(player),
            "an attacker gives the stealther away"
        );
    }

    /// A stealther past its plain detection range but inside the alert margin of a
    /// player-controlled unit is seen: level 1, strength 0 is 9 yards, and the margin takes that
    /// to 9 * 1.08 + 1.5.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsVisibleForOrDetect` (:8277),
    /// classic/src/game/Entities/ObjectVisibility.cpp `VisibilityData::GetStealthVisibilityDistance`
    /// (:182-184)
    #[tokio::test]
    async fn a_player_stealther_is_found_at_the_alert_range() {
        const AURA_MOD_STEALTH: u32 = 16;
        let stealth = aura_spell(90_524, AURA_MOD_STEALTH, 0);
        let (mut fixture, player, monster) = hostile_pair(11.0, |c| {
            c.level = 1;
            c.position.orientation = 0.0;
        });
        if let Some(crate::entities::Entity::Player(entity)) = fixture.map().sim.map.get_mut(player)
        {
            entity.level = 1;
        }
        give_aura(&mut fixture, player, &stealth);

        // Act
        fixture.map().acquire_targets(Instant::now());

        // Assert
        assert_eq!(victim_of(&mut fixture, monster), Some(player));
    }

    /// A help check and an assistance call take `detect = false`: a neighbour that cannot see the
    /// attacker stays out of it, however close it stands.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::CheckForHelp` (:510),
    /// classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::HandleAssistanceCall` (:223-233)
    #[tokio::test]
    async fn nobody_answers_a_fight_against_what_they_cannot_see() {
        const AURA_MOD_STEALTH: u32 = 16;
        // Arrange
        let stealth = aura_spell(90_524, AURA_MOD_STEALTH, 0);
        let now = Instant::now();
        let mut fixture = town_map();
        let foe = spawn(&mut fixture, MONSTER, 3.0, |_| {});
        let friend = spawn(&mut fixture, TOWN, 0.0, |_| {});
        let neighbour = spawn(&mut fixture, TOWN, 1.0, |_| {});
        fixture.map().begin_attack(friend, foe, now);
        give_aura(&mut fixture, foe, &stealth);

        // Act
        fixture.map().check_for_help(now + Duration::from_secs(10));
        fixture
            .map()
            .handle_assistance_call(neighbour, friend, foe, now);

        // Assert
        assert_eq!(victim_of(&mut fixture, neighbour), None);
    }

    /// A no-aggro hostile leaves a player alone too: the player's scan reads the same react state.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::CreatureAI` (:39-40) →
    /// classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:86)
    #[tokio::test]
    async fn a_no_aggro_creature_does_not_open_on_a_player() {
        // Arrange
        let now = Instant::now();
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(MONSTER, 0, 0b1000, 0b1000, 0b0001);
        });
        fixture.spawn_player(|player| player.position.x = 5.0);
        let quiet = spawn(&mut fixture, MONSTER, 0.0, |creature| {
            creature.extra_flags = NO_AGGRO_ON_SIGHT;
        });
        fixture.map().init_creature_ai(quiet, 0, now);

        // Act
        fixture.map().acquire_targets(now);

        // Assert
        assert_eq!(victim_of(&mut fixture, quiet), None);
    }

    /// On a dungeon map a creature keeps looking through a fight and engages what it sees without
    /// changing its victim; elsewhere the victim ends the look.
    ///
    /// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::MoveInLineOfSight` (:77) and
    /// `UnitAI::DetectOrAttack` (:546-547)
    #[tokio::test]
    async fn only_a_dungeon_creature_looks_past_its_victim() {
        /// `Ragefire Chasm`, as the fixture's dungeon.
        const DUNGEON: u32 = 389;
        for dungeon in [false, true] {
            // Arrange
            let now = Instant::now();
            let mut fixture = if dungeon {
                TestMap::new()
                    .with_dbc(|dbc| {
                        town_factions(dbc);
                        dbc.push_map(DUNGEON, 1, false);
                    })
                    .with_map_id(DUNGEON, 1)
            } else {
                town_map()
            };
            fixture.spawn_player(|player| player.position.x = 80.0);
            let fighter = spawn(&mut fixture, TOWN, 0.0, |_| {});
            let first = spawn(&mut fixture, MONSTER, 10.0, |_| {});
            fixture.map().begin_attack(fighter, first, now);
            let second = spawn(&mut fixture, MONSTER, -10.0, |_| {});

            // Act
            sweep(&mut fixture, now);

            // Assert
            assert_eq!(victim_of(&mut fixture, fighter), Some(first));
            let engaged = fixture
                .map()
                .sim
                .threat_state
                .table
                .get(&fighter)
                .is_some_and(|list| list.contains_key(&second));
            assert_eq!(engaged, dungeon, "dungeon: {dungeon}");
        }
    }

    /// A guard kills what it engages: the fight runs through the ordinary melee beat, the victim
    /// dies to it, and the guard has nothing left to hold it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::AttackerStateUpdate`, reached from
    /// classic/src/game/AI/BaseAI/GuardAI.cpp `GuardAI::MoveInLineOfSight`'s `AttackStart`
    #[tokio::test]
    async fn a_guard_fights_its_sighting_to_the_end() {
        // Arrange
        let mut now = Instant::now();
        let mut fixture = town_map();
        fixture.spawn_player(|player| player.position.x = 60.0);
        spawn(&mut fixture, TOWN, 0.0, |creature| {
            creature.guard = true;
            creature.health = 100_000;
            creature.max_health = 100_000;
            creature.min_damage = 500.0;
            creature.max_damage = 500.0;
        });
        let mob = spawn(&mut fixture, MONSTER, 2.0, |creature| {
            creature.health = 10;
            creature.max_health = 10;
        });

        // Act
        fixture.map().acquire_targets(now);
        for _ in 0..60 {
            now += Duration::from_millis(500);
            fixture.map().resolve_combat(now);
            if fixture
                .map()
                .sim
                .map
                .get(mob)
                .is_none_or(|m| m.health() == 0)
            {
                break;
            }
        }

        // Assert
        assert!(
            fixture
                .map()
                .sim
                .map
                .get(mob)
                .is_none_or(|m| m.health() == 0),
            "the mob died to the guard"
        );
    }

    /// **The cost.** Thousands of creatures at peace with their surroundings cost the sweep no unit
    /// walk at all, however many players stand among them: the join reads templates, one enmity
    /// lookup per pair, and hands back only the two neighbours at war. The count of candidates is
    /// what [`creatures_sighted_by`](crate::world::MapState::creatures_sighted_by) is called for.
    #[tokio::test]
    async fn a_peaceful_crowd_costs_the_sweep_no_unit_walk() {
        // Arrange: a 90-by-90 block of one peaceful template, the two hostiles far off in a corner.
        let mut fixture = town_map();
        for ix in 0..90_u8 {
            for iy in 0..90_u8 {
                spawn(&mut fixture, NEUTRAL, f32::from(ix) * 8.0, |creature| {
                    creature.position.y = f32::from(iy) * 8.0;
                });
            }
        }
        for ix in 0..50_u16 {
            fixture.spawn_player(|player| {
                player.position.x = f32::from(ix * 7);
                player.position.y = f32::from(ix * 7);
            });
        }
        let town = spawn(&mut fixture, TOWN, 3_000.0, |_| {});
        spawn(&mut fixture, MONSTER, 3_010.0, |_| {});
        fixture.spawn_player(|player| player.position.x = 3_005.0);

        // Act
        let candidates = fixture.map().creature_sight_candidates();

        // Assert
        assert_eq!(
            candidates,
            vec![town],
            "of 8,100 creatures one has an enemy beside it, and the mob's enmity is for players"
        );
        assert!(
            fixture.map().sim.respawn.faction_enmity.len() <= 9,
            "three templates ask at most nine pairs, whatever the population"
        );
    }
}
