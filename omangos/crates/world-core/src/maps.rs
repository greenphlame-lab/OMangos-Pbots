//! Map-owned entity state and the grid that spatially indexes it.
//!
//! upstream: classic/src/game/Maps/{Map,GridDefines}.h
//!
//! A [`Map`] owns the entities currently on one map instance (per ADR 0001, a single task owns this
//! and mutates it without locks). Entities are indexed into a 1024×1024 grid of cells so visibility
//! and (later) creature/AI queries are broad-phased by locality instead of scanning every entity.
//!
//! This module is the **pure state**: add/remove/move and the visibility query. The async map task
//! and packet emission that drive it live in the session/world layer.

pub mod grid;

use std::collections::{HashMap, HashSet};

use foldhash::fast::RandomState;

use shared::ObjectGuid;

use crate::entities::{Creature, Entity, Position};

// Grid constants, ported from cmangos. upstream: classic/src/game/Maps/GridDefines.h
const MAX_NUMBER_OF_GRIDS: u32 = 64;
/// Cells per grid side (vanilla uses 16).
const MAX_NUMBER_OF_CELLS: u32 = 16;
const SIZE_OF_GRIDS: f64 = 533.333_33;
const SIZE_OF_GRID_CELL: f64 = SIZE_OF_GRIDS / MAX_NUMBER_OF_CELLS as f64;
const CENTER_GRID_CELL_OFFSET: f64 = SIZE_OF_GRID_CELL / 2.0;
/// Number of cells along each map axis (`64 * 16 = 1024`).
pub const CELLS_PER_MAP: u32 = MAX_NUMBER_OF_GRIDS * MAX_NUMBER_OF_CELLS;
const CENTER_GRID_CELL_ID: f64 = (CELLS_PER_MAP / 2) as f64;

/// Half a map's side in yards (`SIZE_OF_GRIDS * MAX_NUMBER_OF_GRIDS / 2`) — a coordinate axis runs
/// from `-MAP_HALFSIZE` to `+MAP_HALFSIZE`. upstream: GridDefines.h `MAP_HALFSIZE`.
const MAP_HALFSIZE: f64 = SIZE_OF_GRIDS * MAX_NUMBER_OF_GRIDS as f64 / 2.0;

/// Whether `(x, y, z)` is a position the grid can hold: finite on every axis, and within half a
/// grid-cell of the map's extent on the two indexed axes. A computed position that fails this is
/// discarded rather than applied — the reference's guard against a NaN or runaway interpolation
/// reaching `Map`.
///
/// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord(float x, float y, float z)`
#[must_use]
pub fn is_valid_map_coord(x: f32, y: f32, z: f32) -> bool {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the bound is a compile-time constant well inside f32 range"
    )]
    let limit = (MAP_HALFSIZE - 0.5) as f32;
    x.is_finite() && x.abs() <= limit && y.is_finite() && y.abs() <= limit && z.is_finite()
}

/// Broad-phase visibility radius, in cells.
///
/// Vanilla's default continent visibility is ~90 yards; at a 33.3-yard cell that is 3 cells, so two
/// entities within this many cells of each other are visibility candidates (final range is distance-
/// checked when that matters).
pub const VISIBILITY_CELL_RADIUS: u32 = 3;

/// A per-object visibility-distance override tier (a large boss/object stays visible past the
/// map-wide distance). The yard value each tier maps to is [`VisibilityDistanceType::yards`].
/// upstream: ObjectVisibility.h `VisibilityDistanceType` + the `VisibilityDistances` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityDistanceType {
    /// 25 yards. upstream: `VISIBILITY_DISTANCE_TINY`.
    Tiny,
    /// 50 yards. upstream: `VISIBILITY_DISTANCE_SMALL`.
    Small,
    /// 200 yards (`CreatureStaticFlags::LARGE_AOI`). upstream: `VISIBILITY_DISTANCE_LARGE`.
    Large,
    /// 400 yards (`CreatureStaticFlags3::GIGANTIC_AOI`). upstream: `VISIBILITY_DISTANCE_GIGANTIC`.
    Gigantic,
    /// The grid cap, 533.33 yards (`CreatureStaticFlags3::INFINITE_AOI`). upstream:
    /// `MAX_VISIBILITY_DISTANCE` (`SIZE_OF_GRIDS`).
    Infinite,
}

impl VisibilityDistanceType {
    /// The override distance in yards. upstream: the `VisibilityDistances[]` table in
    /// ObjectVisibility.cpp.
    #[must_use]
    pub fn yards(self) -> f32 {
        match self {
            Self::Tiny => 25.0,
            Self::Small => 50.0,
            Self::Large => 200.0,
            Self::Gigantic => 400.0,
            // SIZE_OF_GRIDS — the broad-phase grid is 533.33 yards across.
            Self::Infinite => 533.333_3,
        }
    }
}

/// A cell coordinate on a map's `CELLS_PER_MAP`-square grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellPair {
    /// Cell index along X (`0..CELLS_PER_MAP`).
    pub x: u32,
    /// Cell index along Y (`0..CELLS_PER_MAP`).
    pub y: u32,
}

/// Computes the grid cell containing world coordinates `(x, y)`.
///
/// upstream: classic/src/game/Maps/GridDefines.h `ComputeCellPair`
#[must_use]
pub fn cell_of(x: f32, y: f32) -> CellPair {
    CellPair {
        x: coord(x),
        y: coord(y),
    }
}

/// The grid cell containing `(x, y)`, or `None` when the point falls off the map.
///
/// upstream: the `p.x_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP || p.y_coord >= …` guard the reference
/// repeats in `Map::Add`/`Map::Remove`/`Map::MessageBroadcast`. Its `CellPair` holds `uint32`, so a
/// negative `int` result wraps to a huge value and that single `>=` rejects both ends of the axis;
/// this returns `None` for the same inputs (including a non-finite coordinate, which the reference
/// converts to an out-of-range `int`).
#[must_use]
fn checked_cell_of(x: f32, y: f32) -> Option<CellPair> {
    Some(CellPair {
        x: checked_coord(x)?,
        y: checked_coord(y)?,
    })
}

/// The raw (unclamped, unchecked) cell index for one axis, as cmangos's `Compute` computes it:
/// truncate toward zero after the half-cell shift. Off-map inputs come back negative or `>=`
/// [`CELLS_PER_MAP`], and a non-finite input comes back non-finite.
fn cell_index(v: f32) -> f64 {
    let offset = (f64::from(v) - CENTER_GRID_CELL_OFFSET) / SIZE_OF_GRID_CELL;
    (offset + CENTER_GRID_CELL_ID + 0.5).trunc()
}

/// One axis of [`checked_cell_of`]: `None` unless the index lands on the map.
// The range test rejects everything the cast could truncate or sign-flip (and any NaN, which fails
// every comparison), so the surviving value is an integral `f64` in `[0, CELLS_PER_MAP)`.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn checked_coord(v: f32) -> Option<u32> {
    let cell = cell_index(v);
    (cell >= 0.0 && cell < f64::from(CELLS_PER_MAP)).then_some(cell as u32)
}

/// One axis of [`cell_of`], mirroring cmangos's `Compute` (truncate toward zero, then clamp on-map).
// The result is clamped to `[0, CELLS_PER_MAP - 1]` (an integral, non-negative `f64`) before the cast,
// so the truncation and sign-loss the cast could cause cannot occur here.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn coord(v: f32) -> u32 {
    cell_index(v).clamp(0.0, f64::from(CELLS_PER_MAP - 1)) as u32
}

/// The entities currently present on one map instance, indexed by grid cell.
///
/// The grid maps use `foldhash` rather than the std `SipHash`: the keys are server-minted integer ids
/// (`ObjectGuid`, `CellPair`), never attacker-controlled, and a CPU profile under bot load showed
/// `SipHash` dominating the per-tick `entities_near` scan (~a third of server CPU). `foldhash` is
/// several times faster for these small integer keys.
#[derive(Debug)]
pub struct Map {
    id: u32,
    entities: HashMap<ObjectGuid, Entity, RandomState>,
    cells: HashMap<CellPair, HashSet<ObjectGuid, RandomState>, RandomState>,
    /// Broad-phase visibility radius in cells (`Visibility.Distance.*` converted to cells).
    visibility_cell_radius: u32,
    /// Game objects whose collision model may need (re-)placing in the map's dynamic line-of-sight
    /// tree: every one that entered or left the map since the queue was last drained.
    ///
    /// The reference hangs those two operations off `GameObject::AddToWorld` /
    /// `RemoveFromWorld`, which are the *same* two moments as `Map::Add`/`Map::Remove` here — but
    /// the dynamic tree lives on `MapState` (it needs the nav data), while this grid is inside the
    /// `Sync` `MapData`. Recording the guid is how the two halves meet: `MapState` drains this once
    /// a tick, so the work is proportional to the churn, not to how many objects the map holds.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::AddToWorld` /
    /// `GameObject::RemoveFromWorld` (`InsertGameObjectModel` / `RemoveGameObjectModel`)
    collision_model_changes: Vec<ObjectGuid>,
    /// Objects inside their `Map::Add` window: added to the world during the current map-loop
    /// iteration, whose creates go out as `UPDATETYPE_CREATE_OBJECT2`. The reference raises
    /// `m_itsNewObject` only around the visibility update `Map::Add<T>` runs synchronously; here the
    /// spawn paths refresh their observers in the same iteration, which then closes the window
    /// ([`Map::end_new_object_window`]). An object that already exists and walks into view later is a
    /// plain `CREATE_OBJECT`. A player is never marked: `Map::Add(Player*)` does not raise the flag.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Add<T>` (:502-504);
    /// classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer` (:166-180)
    new_objects: HashSet<ObjectGuid, RandomState>,
    /// The `GAMEOBJECT_TYPE_TRANSPORT` objects (elevators, lifts) on the map — the ones whose
    /// `GameObject::Update` moves them every tick, so the tick can visit them without scanning every
    /// entity. upstream: the `ElevatorTransport` instances `GameObject::CreateGameObject` makes.
    elevators: HashSet<ObjectGuid, RandomState>,
}

/// The broad-phase cell radius approximating `distance` yards (at least one cell). The coarse
/// cell-box visibility has no per-yard final filter, so the *nearest* whole cell count best matches
/// the intended distance (`100` yd → 3 cells, the prior hardcoded radius). upstream:
/// `Visibility.Distance.*` over the grid cell size.
#[must_use]
pub fn cell_radius_for_distance(distance: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small positive cell count"
    )]
    let cells = (f64::from(distance.max(0.0)) / SIZE_OF_GRID_CELL).round() as u32;
    cells.max(1)
}

impl Map {
    /// Creates an empty map with the given map id and the default continent visibility radius.
    #[must_use]
    pub fn new(id: u32) -> Self {
        Self::with_visibility(id, VISIBILITY_CELL_RADIUS)
    }

    /// Creates an empty map whose broad-phase visibility spans `visibility_cell_radius` cells
    /// (`Visibility.Distance.*` for this map kind, via [`cell_radius_for_distance`]).
    #[must_use]
    pub fn with_visibility(id: u32, visibility_cell_radius: u32) -> Self {
        Self {
            id,
            entities: HashMap::default(),
            cells: HashMap::default(),
            visibility_cell_radius: visibility_cell_radius.max(1),
            collision_model_changes: Vec::new(),
            new_objects: HashSet::default(),
            elevators: HashSet::default(),
        }
    }

    /// The map's id.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Number of entities (players and creatures) on the map.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    /// Whether the map has no entities.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Borrows an entity by guid, if present.
    #[must_use]
    pub fn get(&self, guid: ObjectGuid) -> Option<&Entity> {
        self.entities.get(&guid)
    }

    /// Mutably borrows an entity by guid, if present.
    ///
    /// Do not change the entity's position through this handle — the grid index would go stale. Use
    /// [`Map::update_position`] for movement; this is for in-place mutation like health.
    pub fn get_mut(&mut self, guid: ObjectGuid) -> Option<&mut Entity> {
        self.entities.get_mut(&guid)
    }

    /// Iterates every entity on the map (administrative scans; gameplay paths use the grid).
    pub fn iter(&self) -> impl Iterator<Item = &Entity> {
        self.entities.values()
    }

    /// Adds an entity at its current position, indexing it into the grid.
    ///
    /// An off-map coordinate is refused (logged, not added), matching the reference's guard. The
    /// player overload carries no such guard upstream, so a player still enters — see
    /// [`Map::off_map_cell`].
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Add<T>`
    pub fn add(&mut self, entity: Entity) {
        let guid = entity.guid();
        let position = entity.position();
        let cell = match checked_cell_of(position.x, position.y) {
            Some(cell) => cell,
            None => match self.off_map_cell("Map::Add", &entity) {
                Some(cell) => cell,
                None => return,
            },
        };
        if guid.is_game_object() {
            self.collision_model_changes.push(guid);
        }
        // `Map::Add<T>` raises `m_itsNewObject` around its visibility update; the player overload
        // does not. upstream: classic/src/game/Maps/Map.cpp `Map::Add<T>` (:502-504).
        if !entity.is_player() {
            self.new_objects.insert(guid);
        }
        if let Entity::GameObject(object) = &entity
            && object.go_type == crate::entities::go_type::TRANSPORT
        {
            self.elevators.insert(guid);
        }
        self.cells.entry(cell).or_default().insert(guid);
        self.entities.insert(guid, entity);
    }

    /// Swaps an entity's stored value for `entity` (same guid) without entering the world anew: a
    /// morph or a morph revert re-stores the creature, which upstream does in place
    /// (`Creature::UpdateEntry`) with no `Map::Add`, so its next create keeps whatever update type
    /// the object already had.
    pub fn replace(&mut self, entity: Entity) {
        let guid = entity.guid();
        let was_new = self.new_objects.contains(&guid);
        self.remove(guid);
        self.add_existing(entity);
        if was_new {
            self.new_objects.insert(guid);
        }
    }

    /// Re-stores an entity that never left the world (a storage round-trip, not a spawn): indexed
    /// like [`Map::add`], but outside any `Map::Add` window.
    pub fn add_existing(&mut self, entity: Entity) {
        let guid = entity.guid();
        self.add(entity);
        self.new_objects.remove(&guid);
    }

    /// Opens the `Map::Add` window for an object that is not a grid entity (a corpse, bones, a
    /// dynamic object) as it enters the world.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Add<T>` (:502-504) for `Corpse` /
    /// `DynamicObject`
    pub fn mark_new_object(&mut self, guid: ObjectGuid) {
        self.new_objects.insert(guid);
    }

    /// Whether `guid` is inside its `Map::Add` window, so a create built for it now is
    /// `UPDATETYPE_CREATE_OBJECT2`.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer`
    /// (`if (m_itsNewObject)`, :166-180)
    #[must_use]
    pub fn is_new_object(&self, guid: ObjectGuid) -> bool {
        self.new_objects.contains(&guid)
    }

    /// Closes every open `Map::Add` window: the spawn's synchronous visibility update is over.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Add<T>` (`obj->SetItsNewObject(false)`, :504)
    pub fn end_new_object_window(&mut self) {
        self.new_objects.clear();
    }

    /// Removes an entity, returning it (e.g. to persist a player on logout). `None` if absent.
    ///
    /// An entity whose coordinates have drifted off the map is logged, as the reference logs it,
    /// and still removed from the border cell [`Map::update_position`] clamped it into. The
    /// reference returns before unlinking it, so the object is never deleted; see
    /// `UPSTREAM_BUGS.md` (An object off the grid is never removed from the map).
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Remove<T>` / `Map::Remove(Player*, bool)`
    pub fn remove(&mut self, guid: ObjectGuid) -> Option<Entity> {
        let entity = self.entities.get(&guid)?;
        let position = entity.position();
        if checked_cell_of(position.x, position.y).is_none() {
            tracing::error!(
                map = self.id,
                guid = %guid,
                x = position.x,
                y = position.y,
                "Map::Remove: object has invalid coordinates"
            );
        }
        let cell = cell_of(position.x, position.y);
        let entity = self.entities.remove(&guid)?;
        self.new_objects.remove(&guid);
        self.elevators.remove(&guid);
        if guid.is_game_object() {
            self.collision_model_changes.push(guid);
        }
        self.deindex(guid, cell);
        Some(entity)
    }

    /// The `GAMEOBJECT_TYPE_TRANSPORT` objects (elevators) on the map.
    pub fn elevators(&self) -> impl Iterator<Item = ObjectGuid> + '_ {
        self.elevators.iter().copied()
    }

    /// Takes the game objects whose collision model needs (re-)placing since the last call.
    ///
    /// upstream: the `InsertGameObjectModel`/`RemoveGameObjectModel` pair in
    /// `GameObject::AddToWorld` / `GameObject::RemoveFromWorld`
    pub fn drain_collision_model_changes(&mut self) -> Vec<ObjectGuid> {
        std::mem::take(&mut self.collision_model_changes)
    }

    /// Queues `guid` for a collision-model refresh — the reference's `UpdateCollisionState` (a door
    /// changing `GOState`) and `UpdateModelPosition`, neither of which goes through `Map::Add`.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UpdateCollisionState`
    pub fn touch_collision_model(&mut self, guid: ObjectGuid) {
        if guid.is_game_object() {
            self.collision_model_changes.push(guid);
        }
    }

    /// Reports an entity added at coordinates off the grid and decides whether it is still
    /// indexed. `None` refuses the add, as the reference's `sLog.outError` + early return does for
    /// every object type it templates over.
    ///
    /// A player is the exception: `Map::Add(Player*)` has no such gate, so a corrupt player
    /// position keeps the player in the world. The reference then builds a
    /// `Cell` from the out-of-range pair and indexes through it, which is undefined behaviour we
    /// cannot reproduce; the nearest defined equivalent is the clamped border cell, which keeps the
    /// observable ("the player is still on the map") and drops only the memory unsafety.
    fn off_map_cell(&self, operation: &str, entity: &Entity) -> Option<CellPair> {
        let position = entity.position();
        if !entity.is_player() {
            tracing::error!(
                operation,
                map = self.id,
                guid = %entity.guid(),
                x = position.x,
                y = position.y,
                "object has invalid coordinates"
            );
            return None;
        }
        tracing::error!(
            operation,
            map = self.id,
            guid = %entity.guid(),
            x = position.x,
            y = position.y,
            "player has invalid coordinates"
        );
        Some(cell_of(position.x, position.y))
    }

    /// Updates an entity's position, re-indexing it if it crossed a cell boundary.
    ///
    /// Returns `false` if no such entity is on the map.
    pub fn update_position(&mut self, guid: ObjectGuid, position: Position) -> bool {
        // A game object that moves must re-place its collision model.
        // upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UpdateModelPosition`
        if guid.is_game_object() {
            self.collision_model_changes.push(guid);
        }
        let Some(entity) = self.entities.get_mut(&guid) else {
            return false;
        };
        let old = cell_of(entity.position().x, entity.position().y);
        let new = cell_of(position.x, position.y);
        entity.set_position(position);
        if old != new {
            self.deindex(guid, old);
            self.cells.entry(new).or_default().insert(guid);
        }
        true
    }

    /// Whether two map positions fall in the same visibility grid cell. The cell is the
    /// broad-phase grain of the visibility system, so a unit that moves without leaving its cell
    /// has not changed which observers can see it — a caller advancing a unit can skip the
    /// (per-observer) visibility refresh until the unit crosses a cell. upstream: the
    /// `old_cell == new_cell` short-circuit in `Map::CreatureRelocation` before
    /// `CreatureCellRelocation`/`UpdateObjectVisibility`.
    #[must_use]
    pub fn same_cell(a: &Position, b: &Position) -> bool {
        cell_of(a.x, a.y) == cell_of(b.x, b.y)
    }

    /// Every entity standing in the grid at `pair`, in a stable order.
    ///
    /// A grid is 16×16 of this index's cells ([`grid::GridPair::cell_bounds`]), so this walks that
    /// block of [`Self::cells`]. It is the port's stand-in for the `NGridType`'s own cell array,
    /// which is what the reference's grid visitors iterate — `ObjectGridStoper`, the respawn mover
    /// and `ObjectGridUnloader` all reach their objects that way.
    ///
    /// Sorted so an unload is reproducible: the cell sets are `foldhash` sets, whose iteration order
    /// is not stable across runs, and a grid teardown must not depend on it.
    ///
    /// upstream: classic/src/framework/GameSystem/NGrid.h `NGrid::Visit` /
    /// classic/src/game/Grids/ObjectGridLoader.h `ObjectGridUnloader::UnloadN`'s cell walk
    #[must_use]
    pub fn guids_in_grid(&self, pair: grid::GridPair) -> Vec<ObjectGuid> {
        let (min, max) = pair.cell_bounds();
        let mut found = Vec::new();
        for x in min.x..=max.x.min(CELLS_PER_MAP - 1) {
            for y in min.y..=max.y.min(CELLS_PER_MAP - 1) {
                if let Some(guids) = self.cells.get(&CellPair { x, y }) {
                    found.extend(guids.iter().copied());
                }
            }
        }
        found.sort_unstable();
        found
    }

    /// The entities whose cell is within [`VISIBILITY_CELL_RADIUS`] of `position` (the entering/moving
    /// entity sees, and is seen by, these). Includes an entity standing at `position` itself.
    #[must_use]
    pub fn entities_near(&self, position: &Position) -> Vec<&Entity> {
        let center = cell_of(position.x, position.y);
        let max = CELLS_PER_MAP - 1;
        let radius = self.visibility_cell_radius;
        let x0 = center.x.saturating_sub(radius);
        let x1 = (center.x + radius).min(max);
        let y0 = center.y.saturating_sub(radius);
        let y1 = (center.y + radius).min(max);
        // One scan of the neighbourhood, not two. This is the hottest lookup path in the server (one
        // call per entity per tick, ~millions/min); the earlier version pre-scanned every cell just to
        // size `found`, which hashed each `CellPair` a *second* time — ~half the neighbourhood's cell
        // lookups showed up in the flamegraph. Instead, look each occupied cell up once and `reserve`
        // its occupancy before extending: the append can't realloc within a cell (capacity is already
        // ≥ its guid count), and `reserve`'s amortized growth bounds cross-cell reallocs to a handful
        // — trading one redundant hash-scan of the whole rectangle for a couple of pointer memcpys.
        let mut found: Vec<&Entity> = Vec::new();
        for x in x0..=x1 {
            for y in y0..=y1 {
                if let Some(guids) = self.cells.get(&CellPair { x, y }) {
                    found.reserve(guids.len());
                    found.extend(guids.iter().filter_map(|g| self.entities.get(g)));
                }
            }
        }
        found
    }

    /// The occupied cells a viewer standing at any of `viewers` keeps alive: those within
    /// the visibility radius of it, each once, in a stable order. It is the port's stand-in for
    /// the cell visit `Map::Update` runs around every player and active object, which is all that
    /// ever updates a creature.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Update` (the `GetVisibilityDistance` cell
    /// walks over `m_mapRefManager` and `m_activeNonPlayers`)
    #[must_use]
    pub fn occupied_cells_seen_from(
        &self,
        viewers: impl IntoIterator<Item = (f32, f32)>,
    ) -> Vec<CellPair> {
        let centers: HashSet<CellPair, RandomState> =
            viewers.into_iter().map(|(x, y)| cell_of(x, y)).collect();
        let max = CELLS_PER_MAP - 1;
        let radius = self.visibility_cell_radius;
        let mut seen: HashSet<CellPair, RandomState> = HashSet::default();
        for center in centers {
            for x in center.x.saturating_sub(radius)..=(center.x + radius).min(max) {
                for y in center.y.saturating_sub(radius)..=(center.y + radius).min(max) {
                    let cell = CellPair { x, y };
                    if self.cells.contains_key(&cell) {
                        seen.insert(cell);
                    }
                }
            }
        }
        let mut seen: Vec<CellPair> = seen.into_iter().collect();
        seen.sort_unstable_by_key(|cell| (cell.x, cell.y));
        seen
    }

    /// The creatures standing in `cell`.
    pub fn creatures_in_cell(&self, cell: CellPair) -> impl Iterator<Item = &Creature> {
        self.cells
            .get(&cell)
            .into_iter()
            .flatten()
            .filter_map(|guid| match self.entities.get(guid) {
                Some(Entity::Creature(creature)) => Some(creature),
                _ => None,
            })
    }

    /// How many cells `yards` spans, rounded up: what a search of that reach has to walk to either
    /// side of its own.
    #[must_use]
    pub fn cells_spanned_by(yards: f32) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small positive cell count, capped to the map's cell span"
        )]
        let cells = (f64::from(yards.max(0.0)) / SIZE_OF_GRID_CELL)
            .ceil()
            .min(f64::from(CELLS_PER_MAP)) as u32;
        cells
    }

    /// Every entity in the cells that a circle of `range` yards around `position` touches — the
    /// broad phase of a search whose reach is its own, not the map's visibility (a script's 200-yard
    /// grid search). Callers still filter by exact distance. upstream: classic/src/game/Grids/
    /// CellImpl.h `Cell::Visit(…, radius)` (the cell area is sized by the search radius).
    ///
    /// Every script range search goes through here. A radius that fits inside the visibility
    /// neighbourhood walks a rectangle no larger than [`Self::entities_near`]'s (a 30-yard search
    /// walks 3×3 cells, not the visibility square), so the common case stays as cheap as the
    /// visibility walk; only a search wider than visibility (a 533-yard sweep, 17×17 cells)
    /// walks further, and it pays one hash probe per extra cell.
    #[must_use]
    pub fn entities_within(&self, position: &Position, range: f32) -> Vec<&Entity> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small positive cell count, capped to the map's cell span"
        )]
        let radius = (f64::from(range.max(0.0)) / SIZE_OF_GRID_CELL)
            .ceil()
            .min(f64::from(CELLS_PER_MAP)) as u32;
        let center = cell_of(position.x, position.y);
        let max = CELLS_PER_MAP - 1;
        let x0 = center.x.saturating_sub(radius);
        let x1 = (center.x + radius).min(max);
        let y0 = center.y.saturating_sub(radius);
        let y1 = (center.y + radius).min(max);
        let mut found: Vec<&Entity> = Vec::new();
        // A rectangle with more cells than the map has occupied ones — the 50,000-yard "no limit"
        // sentinel of Heigan's three-slot Plague Wave covers all 262,144 — walks the occupied
        // cells instead of probing every one. Same cells, same order (X-major, as below), so the
        // answer is identical; only the empty probes are skipped.
        let span = u64::from(x1 - x0 + 1) * u64::from(y1 - y0 + 1);
        if span > self.cells.len() as u64 {
            let mut occupied: Vec<(&CellPair, &HashSet<ObjectGuid, RandomState>)> = self
                .cells
                .iter()
                .filter(|(cell, _)| (x0..=x1).contains(&cell.x) && (y0..=y1).contains(&cell.y))
                .collect();
            occupied.sort_unstable_by_key(|(cell, _)| (cell.x, cell.y));
            for (_, guids) in occupied {
                found.reserve(guids.len());
                found.extend(guids.iter().filter_map(|g| self.entities.get(g)));
            }
            return found;
        }
        for x in x0..=x1 {
            for y in y0..=y1 {
                if let Some(guids) = self.cells.get(&CellPair { x, y }) {
                    // As in `entities_near`: size each cell's append up front.
                    found.reserve(guids.len());
                    found.extend(guids.iter().filter_map(|g| self.entities.get(g)));
                }
            }
        }
        found
    }

    /// Whether any entity in the broad-phase neighbourhood of `position` satisfies `pred`, without
    /// materialising the neighbourhood. Same cell walk as [`Self::entities_near`], but it short-
    /// circuits on the first match and never allocates — for the callers that only need a yes/no
    /// ("is a player watching?"), not the list. When a match exists it usually stops after a handful
    /// of entities; when none does it costs the same scan as `entities_near` minus the `Vec` build.
    pub fn any_entity_near(
        &self,
        position: &Position,
        mut pred: impl FnMut(&Entity) -> bool,
    ) -> bool {
        let center = cell_of(position.x, position.y);
        let max = CELLS_PER_MAP - 1;
        let radius = self.visibility_cell_radius;
        let x0 = center.x.saturating_sub(radius);
        let x1 = (center.x + radius).min(max);
        let y0 = center.y.saturating_sub(radius);
        let y1 = (center.y + radius).min(max);
        for x in x0..=x1 {
            for y in y0..=y1 {
                if let Some(guids) = self.cells.get(&CellPair { x, y }) {
                    for g in guids {
                        if self.entities.get(g).is_some_and(&mut pred) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Removes `guid` from the cell index, dropping the cell entry if it becomes empty.
    fn deindex(&mut self, guid: ObjectGuid, cell: CellPair) {
        if let Some(set) = self.cells.get_mut(&cell) {
            set.remove(&guid);
            if set.is_empty() {
                self.cells.remove(&cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{Appearance, Player, Stats};

    fn entity_at(counter: u32, x: f32, y: f32) -> Entity {
        Entity::Player(player_at(counter, x, y))
    }

    #[test]
    fn a_grid_lookup_returns_its_own_cells_and_no_others() {
        // Three entities: two in the centre grid (opposite corners of its cell block) and one a
        // whole grid over. The unload passes walk this, so a lookup that leaked a neighbour would
        // tear down entities the grid does not own.
        // A whole grid over on X. `SIZE_OF_GRIDS` is 533.333…, so a literal keeps the test free of
        // a lossy-cast allow while still landing unambiguously in the next grid.
        const NEXT_GRID_X: f32 = 5.0 + 600.0;
        let mut map = Map::new(0);
        map.add(entity_at(1, 5.0, 5.0));
        map.add(entity_at(2, 500.0, 500.0));
        map.add(entity_at(3, NEXT_GRID_X, 5.0));

        let centre = grid::grid_of(5.0, 5.0);
        let over = grid::grid_of(NEXT_GRID_X, 5.0);
        assert_ne!(centre, over, "the third entity is genuinely next door");

        let found = map.guids_in_grid(centre);
        assert_eq!(found.len(), 2, "both centre-grid entities, and only those");
        assert!(found.iter().all(|guid| guid.counter() != 3));
        assert_eq!(map.guids_in_grid(over).len(), 1);
        // A grid nobody stands in is empty, not a panic.
        assert!(map.guids_in_grid(grid::GridPair { x: 0, y: 0 }).is_empty());
    }

    #[test]
    fn visibility_distance_converts_to_at_least_one_cell() {
        // ~33.3 yd cells, nearest whole count: 100 yd (continents) → 3, 170 yd (instances) → 5,
        // 533 yd (BG/arena) → 16.
        assert_eq!(cell_radius_for_distance(100.0), 3);
        assert_eq!(cell_radius_for_distance(170.0), 5);
        assert_eq!(cell_radius_for_distance(533.0), 16);
        // A tiny or zero distance still spans one cell (never zero).
        assert_eq!(cell_radius_for_distance(0.0), 1);
        assert_eq!(cell_radius_for_distance(5.0), 1);
    }

    #[expect(clippy::too_many_lines, reason = "a flat Player fixture literal")]
    fn player_at(counter: u32, x: f32, y: f32) -> Player {
        use shared::HighGuid;
        Player {
            instance_save_pending: false,
            used_talent_count: 0,
            action_bar: 0,
            honor: crate::honor::HonorState::default(),
            honor_victim_kills: crate::honor::TodayVictimKills::default(),
            guid: ObjectGuid::from_high_counter(HighGuid::Player, counter),
            is_bot: false,
            owned_character: false,
            bot_ai: crate::bot_host::BotAiSlot::default(),
            name: format!("P{counter}"),
            race: 1,
            class: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            level: 1,
            position: Position {
                map: 0,
                zone: 12,
                x,
                y,
                z: 0.0,
                orientation: 0.0,
            },
            health: 20,
            max_health: 20,
            base_health: 20,
            power: 0,
            max_power: 0,
            off_power: [0, 0],
            base_mana: 0,
            stats: Stats {
                strength: 1,
                agility: 1,
                stamina: 1,
                intellect: 1,
                spirit: 1,
            },
            player_flags: 0,
            unit_flags: crate::entities::UNIT_FLAG_PLAYER_CONTROLLED,
            pvp: crate::entities::PvpInfo::default(),
            at_login_flags: 0,
            xp: 0,
            money: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            pvp_death: false,
            cinematic_shown: true,
            guild_id: 0,
            guild_rank: 0,
            account_id: 0,
            ignores: Vec::new(),
            home: Position {
                map: 0,
                zone: 12,
                x,
                y,
                z: 0.0,
                orientation: 0.0,
            },
            stand_state: 0,
            shapeshift_form: 0,
            vis_flags: 0,
            explored_zones: Box::new([0; 64]),
            rest_bonus: 0.0,
            rest_source: 0,
            rest_trigger: 0,
            area_update_id: 0,
            rest_state: crate::entities::REST_STATE_NORMAL,
            bank_bag_slots: 0,
            reputations: std::collections::HashMap::new(),
            reputation_flags: std::collections::HashMap::new(),
            forced_reactions: std::collections::HashMap::new(),
            gm_level: 0,
            client_build: 0,
            locale: crate::locales::Locale::EnUs,
            dbc_locale: crate::locales::Locale::EnUs,
            gm_speed: 1.0,
            gm_speeds: crate::entities::GmSpeeds::default(),
            gm_chat: false,
            go_next_cursor: None,
            aboard: None,
            elevator: None,
            instance_id: None,
            logout_time: 0,
            bg_entry_point: None,
            bg_queue_slot: 0,
            bg_client_instance_id: 0,
            bg_formed_at: None,
            entered_instances: HashMap::new(),
            bound_soft_instances: HashMap::new(),
            transfer_origin: None,
            arrival_refused: false,
            instance_valid: true,
            homebind_timer_ms: 0,
            corpse: None,
            taximask: Box::new([0; 8]),
            taxi_path: String::new().into_boxed_str(),
            login_unix: 0,
            carried_buyback: crate::entities::CarriedBuyback::default(),
            total_played: 0,
            level_played: 0,
            last_played_update: 0,
            watched_faction: -1,
            ammo_id: 0,
            death_expire_time: 0,
            drunk: 0,
            sheath_state: 0,
            quest_log: Vec::new(),
            stored_auras: Vec::new(),
            stored_cooldowns: Vec::new(),
            completed_quests: std::collections::HashSet::new(),
            rewarded_repeatable_quests: std::collections::HashSet::new(),
            next_level_xp: 400,
            spells: Vec::new(),
            disabled_spells: Vec::new(),
            actions: Vec::new(),
            skills: Vec::new(),
            items: Vec::new(),
            restored_item_loot: Vec::new(),
            environment: crate::environment::PlayerEnvironment::default(),
            charm_faction: None,
        }
    }

    #[test]
    fn map_origin_is_the_centre_cell() {
        assert_eq!(cell_of(0.0, 0.0), CellPair { x: 512, y: 512 });
    }

    #[test]
    fn off_map_coordinates_clamp_into_range() {
        let far = cell_of(1.0e9, -1.0e9);
        assert_eq!(far.x, CELLS_PER_MAP - 1);
        assert_eq!(far.y, 0);
    }

    fn gameobject_at(counter: u32, x: f32, y: f32) -> Entity {
        use shared::HighGuid;
        Entity::GameObject(crate::entities::GameObject {
            guid: ObjectGuid::from_high_counter(HighGuid::GameObject, counter),
            entry: 1,
            position: position_at(x, y),
            rotation: [0.0; 4],
            display_id: 0,
            go_type: 3,
            faction: 0,
            flags: 0,
            size: 1.0,
            data: [0; 24],
            state: 0,
            anim_progress: 100,
            level: 0,
            hidden: false,
            active: false,
            respawn_secs: 0,
            script_spawn_secs: None,
        })
    }

    #[test]
    fn an_off_map_object_is_rejected_not_pinned_to_a_border_cell() {
        // Arrange: an object whose stored coordinates fall off the 1024-cell grid.
        let mut map = Map::new(0);

        // Act
        map.add(gameobject_at(1, 1.0e9, 1.0e9));

        // Assert: upstream logs and returns without adding, so the object never joins the grid.
        assert!(
            map.is_empty(),
            "an off-map object must not be pinned to the border cell"
        );
        assert!(
            map.entities_near(&position_at(17_000.0, 17_000.0))
                .is_empty(),
            "and it must not show up as a visibility candidate at the map edge"
        );
    }

    #[test]
    fn an_off_map_player_still_enters_the_map() {
        // Arrange: the player overload of `Map::Add` carries no coordinate gate upstream.
        let mut map = Map::new(0);

        // Act
        map.add(entity_at(1, 1.0e9, 1.0e9));

        // Assert: the player is on the map (kicking them out would be our own invention).
        assert_eq!(map.len(), 1);
    }

    /// An object that drifted off the grid is still removed, and leaves no stale guid in the border
    /// cell it was clamped into. Upstream's `Map::Remove<T>` logs the invalid cell and returns before
    /// unlinking, leaking the object; see `UPSTREAM_BUGS.md` (An object off the grid is never
    /// removed from the map).
    /// upstream: classic/src/game/Maps/Map.cpp `Map::Remove<T>` (:1087-1094)
    #[test]
    fn an_object_that_drifts_off_map_is_still_removed() {
        // Arrange: an object added on-map, then relocated off it.
        use shared::HighGuid;
        let mut map = Map::new(0);
        map.add(gameobject_at(1, 100.0, 100.0));
        let guid = ObjectGuid::from_high_counter(HighGuid::GameObject, 1);
        assert!(map.update_position(guid, position_at(1.0e9, 1.0e9)));

        // Act
        let removed = map.remove(guid);

        // Assert
        assert!(
            removed.is_some(),
            "an off-map object is still taken off the map, not leaked"
        );
        assert_eq!(map.len(), 0);
        assert!(
            map.cells.is_empty(),
            "and its clamped border cell no longer lists it"
        );
    }

    #[test]
    fn same_cell_tracks_the_visibility_grain() {
        // Arrange: two points within one 33yd cell, and one many cells away.
        let here = position_at(100.0, 100.0);
        let nudged = position_at(110.0, 105.0);
        let far = position_at(5000.0, 5000.0);
        // Act + Assert: a sub-cell nudge stays in the same cell; a long hop crosses one.
        assert!(Map::same_cell(&here, &nudged));
        assert!(!Map::same_cell(&here, &far));
    }

    fn position_at(x: f32, y: f32) -> Position {
        Position {
            map: 0,
            zone: 0,
            x,
            y,
            z: 0.0,
            orientation: 0.0,
        }
    }

    fn name_of(entity: &Entity) -> &str {
        match entity {
            Entity::Player(player) => player.name.as_str(),
            Entity::Creature(_) => "creature",
            Entity::GameObject(_) => "gameobject",
        }
    }

    #[test]
    fn added_entities_are_found_near_their_position() {
        // Arrange: two entities standing together, one far away.
        let mut map = Map::new(0);
        map.add(entity_at(1, 100.0, 100.0));
        map.add(entity_at(2, 110.0, 105.0)); // same cell as #1 (within 33yd)
        map.add(entity_at(3, 5000.0, 5000.0)); // many cells away

        // Act
        let near = map.entities_near(&player_at(1, 100.0, 100.0).position);

        // Assert
        assert_eq!(map.len(), 3);
        let names: HashSet<&str> = near.iter().map(|e| name_of(e)).collect();
        assert!(
            names.contains("P1") && names.contains("P2"),
            "co-located entities see each other"
        );
        assert!(
            !names.contains("P3"),
            "the distant entity is not a visibility candidate"
        );
    }

    #[test]
    fn any_entity_near_matches_the_scan_but_short_circuits() {
        let mut map = Map::new(0);
        map.add(entity_at(1, 100.0, 100.0));
        map.add(entity_at(2, 110.0, 105.0)); // same neighbourhood
        map.add(entity_at(3, 5000.0, 5000.0)); // far away

        let here = player_at(0, 100.0, 100.0).position;
        // A player is in range: agrees with the materialising scan.
        assert!(map.any_entity_near(&here, Entity::is_player));
        assert!(map.entities_near(&here).iter().any(|e| e.is_player()));
        // A predicate nothing satisfies scans the whole neighbourhood and still returns false.
        assert!(!map.any_entity_near(&here, |_| false));
        // No candidate near an empty region.
        let empty = player_at(0, 20000.0, 20000.0).position;
        assert!(!map.any_entity_near(&empty, Entity::is_player));
    }

    #[test]
    fn moving_across_cells_reindexes() {
        use shared::HighGuid;
        let mut map = Map::new(0);
        map.add(entity_at(1, 100.0, 100.0));
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);

        // Act: move far away.
        let moved = Position {
            x: 8000.0,
            y: 8000.0,
            ..player_at(1, 0.0, 0.0).position
        };
        assert!(map.update_position(guid, moved));

        // Assert: gone from the old neighbourhood, present at the new one.
        assert!(
            map.entities_near(&player_at(0, 100.0, 100.0).position)
                .is_empty()
        );
        assert_eq!(map.entities_near(&moved).len(), 1);
    }

    #[test]
    fn removing_an_entity_clears_it_from_the_grid() {
        use shared::HighGuid;
        let mut map = Map::new(0);
        map.add(entity_at(1, 100.0, 100.0));
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);

        assert!(map.remove(guid).is_some());
        assert!(map.is_empty());
        assert!(
            map.entities_near(&player_at(0, 100.0, 100.0).position)
                .is_empty()
        );
        assert!(map.remove(guid).is_none(), "removing twice is a no-op");
    }

    #[test]
    fn map_coord_validity_rejects_nans_infinities_and_runaway_axes() {
        assert!(is_valid_map_coord(0.0, 0.0, 0.0));
        assert!(is_valid_map_coord(-8000.0, 1500.0, -400.0), "a real spot");

        assert!(!is_valid_map_coord(f32::NAN, 0.0, 0.0), "a NaN x");
        assert!(!is_valid_map_coord(0.0, f32::NAN, 0.0), "a NaN y");
        assert!(!is_valid_map_coord(0.0, 0.0, f32::NAN), "a NaN z");
        assert!(!is_valid_map_coord(f32::INFINITY, 0.0, 0.0));
        assert!(
            !is_valid_map_coord(0.0, 0.0, f32::INFINITY),
            "z is finiteness-checked but not bounded"
        );
        assert!(
            is_valid_map_coord(0.0, 0.0, -1.0e9),
            "an absurd but finite z is accepted, as upstream's IsValidMapCoord(x, y, z) accepts it"
        );

        // The bound is half a map side less half a yard: 64 grids of 533.33 yards, halved.
        assert!(is_valid_map_coord(17_066.0, 0.0, 0.0), "just inside");
        assert!(!is_valid_map_coord(17_067.0, 0.0, 0.0), "just outside");
        assert!(!is_valid_map_coord(0.0, -17_067.0, 0.0), "and on -y");
    }

    /// The occupants of `map`'s cells inside the rectangle `entities_within` sizes for `range`,
    /// walked cell by cell, X-major — the reference answer the sweep must reproduce, in order.
    fn rectangle_walk(map: &Map, position: &Position, range: f32) -> Vec<ObjectGuid> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small positive cell count, capped to the map's cell span"
        )]
        let radius = (f64::from(range.max(0.0)) / SIZE_OF_GRID_CELL)
            .ceil()
            .min(f64::from(CELLS_PER_MAP)) as u32;
        let center = cell_of(position.x, position.y);
        let max = CELLS_PER_MAP - 1;
        let mut found = Vec::new();
        for x in center.x.saturating_sub(radius)..=(center.x + radius).min(max) {
            for y in center.y.saturating_sub(radius)..=(center.y + radius).min(max) {
                if let Some(guids) = map.cells.get(&CellPair { x, y }) {
                    found.extend(guids.iter().copied());
                }
            }
        }
        found
    }

    /// A sweep wider than the map (the 50,000-yard "no limit" sentinel a mode-51 gameobject
    /// script target visits with — Heigan's Plague Wave Effect 1-4, `EffectRadiusIndex` 28 on all
    /// three slots) answers exactly what the cell-by-cell walk does, in the same order, whether it
    /// covers the whole map or only part of it, and leaves out what stands outside a partial one.
    ///
    /// upstream: classic/src/game/Grids/CellImpl.h `Cell::Visit(…, radius)` — the cell area the
    /// radius covers, clamped to the map
    #[test]
    fn a_map_wide_sweep_finds_what_the_cell_walk_finds_in_the_same_order() {
        let mut map = Map::new(533);
        let spots = [
            (0.0, 0.0),
            (5.0, 5.0),
            (-3_000.0, 2_500.0),
            (2_500.0, -3_000.0),
            (16_000.0, 16_000.0),
            (-16_000.0, -16_000.0),
            (40.0, -40.0),
            (-40.0, 40.0),
        ];
        for (counter, &(x, y)) in (1_u32..).zip(spots.iter()) {
            map.add(entity_at(counter, x, y));
        }
        let origin = player_at(0, 0.0, 0.0).position;
        for range in [50_000.0, 5_000.0, 100.0, 10.0] {
            let swept: Vec<ObjectGuid> = map
                .entities_within(&origin, range)
                .iter()
                .map(|entity| entity.guid())
                .collect();
            assert_eq!(swept, rectangle_walk(&map, &origin, range), "range {range}");
        }
        assert_eq!(map.entities_within(&origin, 50_000.0).len(), spots.len());
        assert!(
            map.entities_within(&origin, 5_000.0)
                .iter()
                .all(|entity| entity.position().x.abs() < 10_000.0),
            "a partial sweep still stops at its rectangle"
        );
    }

    /// The same sentinel sweep must not probe every one of the map's 262,144 cells: Heigan casts a
    /// three-slot Plague Wave every few seconds through the dance, so each wave walked ~786k cell
    /// lookups on the map thread. A sweep that covers more cells than are occupied walks the
    /// occupied ones instead. 20 sentinel sweeps of a near-empty map take microseconds that way and
    /// over a second the cell-by-cell way (~64 ms a sweep in a test build), so the bound below
    /// separates them by orders of magnitude.
    #[test]
    fn a_map_wide_sweep_does_not_probe_every_cell_of_the_map() {
        let mut map = Map::new(533);
        map.add(entity_at(1, 10.0, 10.0));
        map.add(entity_at(2, -2_000.0, 3_000.0));
        let origin = player_at(0, 0.0, 0.0).position;
        let started = std::time::Instant::now();
        let mut found = 0;
        for _ in 0..20 {
            found += map.entities_within(&origin, 50_000.0).len();
        }
        assert_eq!(found, 40);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "20 sentinel sweeps took {:?}",
            started.elapsed()
        );
    }
}
