//! A map's 64×64 grid registry: which grids exist, what lifecycle state each is in, and what keeps
//! one from being unloaded.
//!
//! upstream: classic/src/framework/GameSystem/NGrid.h [`GridInfo`, `NGrid`, `grid_state_t`],
//! classic/src/game/Grids/GridStates.cpp [`InvalidState`, `ActiveState`, `IdleState`,
//! `RemovalState`], classic/src/game/Maps/GridDefines.h [`ComputeGridPair`],
//! classic/src/game/Maps/Map.cpp [`Map::EnsureGridCreated`, `Map::UnloadGrid`,
//! `Map::ActiveObjectsNearGrid`, `Map::GetLoadedGridsCount`]
//!
//! A grid is 533.33 yards on a side — 16×16 of the [`super::CellPair`] cells the visibility index
//! uses — and is the unit at which the reference loads and unloads a map's static spawns. Each grid
//! walks a four-state cycle: it is created `IDLE`, a player entering flips it `ACTIVE`, an `ACTIVE`
//! grid with nothing live in or near it drops back to `IDLE`, `IDLE` schedules `REMOVAL`, and
//! `REMOVAL` unloads once its timer expires and nothing holds an unload lock.
//!
//! This module is the **pure lifecycle state**: the geometry, the timers, the locks and the state
//! machine. Deciding what "load" and "unload" *do* to a map's entities belongs to the map task,
//! which owns them (ADR 0001); [`Grid::update`] hands that decision back to the caller as a
//! [`GridOutcome`] rather than calling into the map, so no shared ownership is needed.

use std::collections::HashMap;
use std::time::Duration;

use super::{
    CELLS_PER_MAP, CellPair, MAX_NUMBER_OF_CELLS, MAX_NUMBER_OF_GRIDS, SIZE_OF_GRID_CELL,
    SIZE_OF_GRIDS,
};

/// upstream: GridDefines.h `CENTER_GRID_ID` (`MAX_NUMBER_OF_GRIDS / 2`).
const CENTER_GRID_ID: f64 = (MAX_NUMBER_OF_GRIDS / 2) as f64;
/// upstream: GridDefines.h `CENTER_GRID_OFFSET` (`SIZE_OF_GRIDS / 2`).
const CENTER_GRID_OFFSET: f64 = SIZE_OF_GRIDS / 2.0;

/// The floor the reference clamps a configured grid expiry to. upstream: GridDefines.h
/// `MIN_GRID_DELAY` (`MINUTE * IN_MILLISECONDS`), applied by `Map::SetTimer`.
pub const MIN_GRID_DELAY: Duration = Duration::from_mins(1);

/// The fraction of the full expiry a freshly activated (or re-activated) grid is given before its
/// activity is re-checked. upstream: the `0.1f` factor `Map::EnsureGridLoadedAtEnter`,
/// `Map::PlayerRelocation` and `ActiveState::Update` pass to `Map::ResetGridExpiry`.
const ACTIVE_EXPIRY_FACTOR: f64 = 0.1;

/// A grid coordinate on a map's 64×64 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GridPair {
    /// Grid index along X (`0..MAX_NUMBER_OF_GRIDS`).
    pub x: u32,
    /// Grid index along Y (`0..MAX_NUMBER_OF_GRIDS`).
    pub y: u32,
}

impl GridPair {
    /// The grid the given cell belongs to.
    ///
    /// upstream: classic/src/game/Grids/Cell.h `Cell::Cell(CellPair const&)` —
    /// `grid_x = p.x_coord / MAX_NUMBER_OF_CELLS`, and `Cell::GridX()`/`GridY()` read it back.
    #[must_use]
    pub fn of_cell(cell: CellPair) -> Self {
        Self {
            x: cell.x / MAX_NUMBER_OF_CELLS,
            y: cell.y / MAX_NUMBER_OF_CELLS,
        }
    }

    /// The cell block this grid covers: the inclusive `[min, max]` corner pair of its
    /// `MAX_NUMBER_OF_CELLS`-square cell range.
    #[must_use]
    pub fn cell_bounds(self) -> (CellPair, CellPair) {
        let min = CellPair {
            x: self.x * MAX_NUMBER_OF_CELLS,
            y: self.y * MAX_NUMBER_OF_CELLS,
        };
        let max = CellPair {
            x: min.x + MAX_NUMBER_OF_CELLS - 1,
            y: min.y + MAX_NUMBER_OF_CELLS - 1,
        };
        (min, max)
    }

    /// The reference's grid id: `x * MAX_NUMBER_OF_GRIDS + y`.
    ///
    /// upstream: the first argument `Map::EnsureGridCreated` passes to `new NGridType(...)`.
    #[must_use]
    pub fn id(self) -> u32 {
        self.x * MAX_NUMBER_OF_GRIDS + self.y
    }
}

/// The grid containing world coordinates `(x, y)`, clamped onto the map.
///
/// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::ComputeGridPair`
///
/// The reference computes this independently of `ComputeCellPair` (it is what `Map::AddToActive`
/// uses on a creature's respawn coordinate), so it is ported independently; the two agree except at
/// coordinates that round across a grid boundary.
#[must_use]
pub fn grid_of(x: f32, y: f32) -> GridPair {
    GridPair {
        x: coord(x),
        y: coord(y),
    }
}

/// The raw (unclamped) grid index for one axis, exactly as the reference's `MaNGOS::Compute`
/// computes it: shift by half a grid, offset to the map centre, truncate toward zero.
fn grid_index(v: f32) -> f64 {
    let offset = (f64::from(v) - CENTER_GRID_OFFSET) / SIZE_OF_GRIDS;
    (offset + CENTER_GRID_ID + 0.5).trunc()
}

/// One axis of [`grid_of`]. Off-map inputs clamp to the border grid, matching how the surrounding
/// code normalises before use (`CoordPair::normalize`).
// The value is clamped to `[0, MAX_NUMBER_OF_GRIDS - 1]` — an integral, non-negative `f64`, and a
// NaN input fails both clamp comparisons and so takes the `min` bound — before the cast, so neither
// truncation nor sign loss can occur here.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn coord(v: f32) -> u32 {
    grid_index(v).clamp(0.0, f64::from(MAX_NUMBER_OF_GRIDS - 1)) as u32
}

/// Where a grid is in its load/unload cycle.
///
/// upstream: classic/src/framework/GameSystem/NGrid.h `grid_state_t`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridState {
    /// Constructed but not yet given a state; ticking it does nothing.
    /// upstream: `GRID_STATE_INVALID` / `InvalidState::Update`.
    #[default]
    Invalid,
    /// A player or active object is in or near the grid, so it stays resident.
    /// upstream: `GRID_STATE_ACTIVE`.
    Active,
    /// Nothing live is in or near the grid; it is one tick from being scheduled for removal.
    /// upstream: `GRID_STATE_IDLE`.
    Idle,
    /// Counting down to unload. upstream: `GRID_STATE_REMOVAL`.
    Removal,
}

/// A grid's expiry countdown and its unload locks.
///
/// upstream: classic/src/framework/GameSystem/NGrid.h `GridInfo`
#[derive(Debug, Clone)]
pub struct GridInfo {
    /// Milliseconds left on the countdown; `<= 0` means expired.
    /// upstream: `GridInfo::i_timer`, a `TimeTracker` whose `i_expiryTime` is a signed count-down.
    timer_ms: i64,
    /// How many active objects spawn in this grid — each one pins it.
    /// upstream: `GridInfo::i_unloadActiveLockCount`.
    unload_active_lock_count: u16,
    /// A manual pin: `Map::ForceLoadGrid`, or the `GridUnload = 0` configuration, which the
    /// reference expresses by constructing every grid already locked.
    /// upstream: `GridInfo::i_unloadExplicitLock`.
    unload_explicit_lock: bool,
}

impl GridInfo {
    /// A fresh countdown of `expiry`. `unload` is the `GridUnload` config value: when it is
    /// `false` the grid starts permanently explicit-locked and can never be unloaded.
    ///
    /// upstream: `GridInfo::GridInfo(time_t expiry, bool unload)` — `i_unloadExplicitLock(!unload)`
    /// — fed by `Map::EnsureGridCreated`'s `sWorld.getConfig(CONFIG_BOOL_GRID_UNLOAD)`.
    #[must_use]
    pub fn new(expiry: Duration, unload: bool) -> Self {
        Self {
            timer_ms: millis(expiry),
            unload_active_lock_count: 0,
            unload_explicit_lock: !unload,
        }
    }

    /// Whether anything currently pins this grid against unloading.
    ///
    /// upstream: `GridInfo::getUnloadLock`
    #[must_use]
    pub fn unload_lock(&self) -> bool {
        self.unload_active_lock_count != 0 || self.unload_explicit_lock
    }

    /// Sets (or clears) the manual pin. upstream: `GridInfo::setUnloadExplicitLock`
    pub fn set_unload_explicit_lock(&mut self, on: bool) {
        self.unload_explicit_lock = on;
    }

    /// Whether the manual pin is set. upstream: `Map::GetUnloadLock` reads the same field.
    #[must_use]
    pub fn unload_explicit_lock(&self) -> bool {
        self.unload_explicit_lock
    }

    /// Pins the grid for one more active object spawning in it.
    ///
    /// upstream: `GridInfo::incUnloadActiveLock`, called by `Map::AddToActive`. The reference's
    /// counter is a 16-bit bitfield and wraps; this saturates instead, which can only ever keep a
    /// grid pinned that the reference might have released, never the other way round.
    pub fn inc_unload_active_lock(&mut self) {
        self.unload_active_lock_count = self.unload_active_lock_count.saturating_add(1);
    }

    /// Releases one active-object pin. upstream: `GridInfo::decUnloadActiveLock`
    pub fn dec_unload_active_lock(&mut self) {
        self.unload_active_lock_count = self.unload_active_lock_count.saturating_sub(1);
    }

    /// How many active-object pins are held. upstream: `GridInfo::i_unloadActiveLockCount`
    #[must_use]
    pub fn unload_active_lock_count(&self) -> u16 {
        self.unload_active_lock_count
    }

    /// Restarts the countdown at `interval`. upstream: `GridInfo::ResetTimeTracker`
    pub fn reset_time_tracker(&mut self, interval: Duration) {
        self.timer_ms = millis(interval);
    }

    /// Advances the countdown. upstream: `GridInfo::UpdateTimeTracker` (`TimeTracker::Update`)
    pub fn update_time_tracker(&mut self, diff: Duration) {
        self.timer_ms = self.timer_ms.saturating_sub(millis(diff));
    }

    /// Whether the countdown has run out. upstream: `TimeTracker::Passed` (`i_expiryTime <= 0`)
    #[must_use]
    pub fn passed(&self) -> bool {
        self.timer_ms <= 0
    }
}

/// A `Duration` as whole milliseconds, saturating (the reference stores a `time_t`).
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped into i64 range before the cast"
)]
fn millis(d: Duration) -> i64 {
    d.as_millis().min(i64::MAX as u128) as i64
}

/// What the map must do for a grid after ticking its state machine.
///
/// The reference's `RemovalState::Update` calls `Map::UnloadGrid` directly; the map owns the
/// entities, so here the decision comes back to the caller instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridOutcome {
    /// Nothing to do this tick.
    Nothing,
    /// The grid's expiry ran out while unlocked: unload it now.
    ///
    /// upstream: `RemovalState::Update`'s `m.UnloadGrid(x, y, false)`. If the map refuses (active
    /// objects are still near), the caller restarts the countdown with
    /// [`Grid::reset_expiry`] at factor `1.0`, as the reference's `m.ResetGridExpiry(grid)` does.
    Unload,
}

/// One grid of a map: its lifecycle state, its expiry countdown and whether its static spawns have
/// been instantiated.
///
/// upstream: classic/src/framework/GameSystem/NGrid.h `NGrid` (the cell array itself lives in
/// [`super::Map`]'s cell index, which is shared by every grid on the map)
#[derive(Debug, Clone)]
pub struct Grid {
    pair: GridPair,
    state: GridState,
    info: GridInfo,
    object_data_loaded: bool,
}

impl Grid {
    /// A newly created grid: countdown at `expiry`, explicit-locked when `unload` is `false`.
    ///
    /// The reference constructs it `GRID_STATE_INVALID` and `Map::EnsureGridCreated` immediately
    /// sets `GRID_STATE_IDLE`; both statements are inseparable, so this starts `Idle`.
    ///
    /// upstream: `NGrid::NGrid` + the `SetGridState(GRID_STATE_IDLE)` in `Map::EnsureGridCreated`
    #[must_use]
    pub fn new(pair: GridPair, expiry: Duration, unload: bool) -> Self {
        Self {
            pair,
            state: GridState::Idle,
            info: GridInfo::new(expiry, unload),
            object_data_loaded: false,
        }
    }

    /// This grid's coordinate.
    #[must_use]
    pub fn pair(&self) -> GridPair {
        self.pair
    }

    /// The lifecycle state. upstream: `NGrid::GetGridState`
    #[must_use]
    pub fn state(&self) -> GridState {
        self.state
    }

    /// Forces the lifecycle state. upstream: `NGrid::SetGridState`
    pub fn set_state(&mut self, state: GridState) {
        self.state = state;
    }

    /// Whether the grid's static spawns have been instantiated.
    /// upstream: `NGrid::isGridObjectDataLoaded` / `Map::isGridObjectDataLoaded`
    #[must_use]
    pub fn object_data_loaded(&self) -> bool {
        self.object_data_loaded
    }

    /// Records that the grid's static spawns have (or have not) been instantiated.
    ///
    /// The reference sets this *before* running the loader, so an object that spawns another
    /// object while loading cannot re-enter the load and duplicate the grid.
    ///
    /// upstream: `NGrid::setGridObjectDataLoaded` / `Map::setGridObjectDataLoaded`
    pub fn set_object_data_loaded(&mut self, loaded: bool) {
        self.object_data_loaded = loaded;
    }

    /// The countdown and locks. upstream: `NGrid::getGridInfoRef`
    #[must_use]
    pub fn info(&self) -> &GridInfo {
        &self.info
    }

    /// The countdown and locks, mutably.
    pub fn info_mut(&mut self) -> &mut GridInfo {
        &mut self.info
    }

    /// Restarts the expiry countdown at `expiry * factor`.
    ///
    /// upstream: classic/src/game/Maps/Map.h `Map::ResetGridExpiry`
    pub fn reset_expiry(&mut self, expiry: Duration, factor: f64) {
        self.info.reset_time_tracker(expiry.mul_f64(factor));
    }

    /// Marks the grid live and gives it a short countdown before its activity is re-checked.
    ///
    /// upstream: the `ResetGridExpiry(grid, 0.1f); grid->SetGridState(GRID_STATE_ACTIVE);` pair in
    /// `Map::EnsureGridLoadedAtEnter` and `Map::PlayerRelocation`
    pub fn activate(&mut self, expiry: Duration) {
        self.reset_expiry(expiry, ACTIVE_EXPIRY_FACTOR);
        self.state = GridState::Active;
    }

    /// Advances this grid's state machine by `diff`.
    ///
    /// `has_activity` answers "is there anything live in or near this grid?" — the reference's
    /// `grid.ActiveObjectsInGrid() != 0 || m.ActiveObjectsNearGrid(x, y)`. It is only consulted in
    /// the `Active` state and only once the countdown has run out, which is exactly the reference's
    /// "only check grid activity every (`grid_expiry`/10) ms" comment; passing it as a closure keeps
    /// that saving.
    ///
    /// upstream: classic/src/game/Grids/GridStates.cpp `InvalidState::Update`, `ActiveState::Update`,
    /// `IdleState::Update`, `RemovalState::Update` (dispatched by `MapManager::UpdateGridState`)
    pub fn update(
        &mut self,
        diff: Duration,
        expiry: Duration,
        has_activity: impl FnOnce() -> bool,
    ) -> GridOutcome {
        match self.state {
            // upstream: InvalidState::Update — an empty body.
            GridState::Invalid => GridOutcome::Nothing,
            GridState::Active => {
                self.info.update_time_tracker(diff);
                if self.info.passed() {
                    if has_activity() {
                        self.reset_expiry(expiry, ACTIVE_EXPIRY_FACTOR);
                    } else {
                        self.state = GridState::Idle;
                    }
                }
                GridOutcome::Nothing
            }
            GridState::Idle => {
                // upstream: IdleState::Update. Its DEBUG_LOG says "moved to IDLE state", but the
                // state it moves the grid to is REMOVAL; the log text is the reference's, the
                // transition below is what it actually does.
                self.reset_expiry(expiry, 1.0);
                self.state = GridState::Removal;
                GridOutcome::Nothing
            }
            GridState::Removal => {
                if self.info.unload_lock() {
                    return GridOutcome::Nothing;
                }
                self.info.update_time_tracker(diff);
                if self.info.passed() {
                    GridOutcome::Unload
                } else {
                    GridOutcome::Nothing
                }
            }
        }
    }
}

/// The grids a map has created, keyed by coordinate.
///
/// upstream: classic/src/game/Maps/Map.h `Map::i_grids` (a 64×64 array of `NGridType*`) together
/// with the `GridRefManager<NGridType>` linkage `Map::Update` and `Map::UnloadAll` iterate. A map
/// touches a small fraction of its 4096 grids, so this stores only the created ones; iteration is
/// ordered by coordinate so a tick is reproducible.
#[derive(Debug, Clone)]
pub struct GridRegistry {
    grids: HashMap<GridPair, Grid>,
    expiry: Duration,
    unload_enabled: bool,
}

impl GridRegistry {
    /// A registry whose grids expire after `grid_clean_up_delay` (floored at [`MIN_GRID_DELAY`])
    /// and, when `grid_unload` is `false`, are created permanently pinned.
    ///
    /// upstream: `MapManager::i_gridCleanUpDelay` (`GridCleanUpDelay`) reaching `Map::i_gridExpiry`
    /// via `Map::SetTimer`'s `t < MIN_GRID_DELAY ? MIN_GRID_DELAY : t` clamp, and
    /// `CONFIG_BOOL_GRID_UNLOAD` (`GridUnload`) reaching `Map::EnsureGridCreated`.
    #[must_use]
    pub fn new(grid_clean_up_delay: Duration, grid_unload: bool) -> Self {
        Self {
            grids: HashMap::new(),
            expiry: grid_clean_up_delay.max(MIN_GRID_DELAY),
            unload_enabled: grid_unload,
        }
    }

    /// The full expiry a grid's countdown is reset to. upstream: `Map::GetGridExpiry`
    #[must_use]
    pub fn expiry(&self) -> Duration {
        self.expiry
    }

    /// Whether unloading is enabled at all (`GridUnload`).
    #[must_use]
    pub fn unload_enabled(&self) -> bool {
        self.unload_enabled
    }

    /// Creates the grid at `pair` if it does not exist yet, returning `true` if it created one.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::EnsureGridCreated` (minus the terrain load,
    /// which this port keeps in the terrain layer)
    pub fn ensure_created(&mut self, pair: GridPair) -> bool {
        if self.grids.contains_key(&pair) {
            return false;
        }
        self.grids
            .insert(pair, Grid::new(pair, self.expiry, self.unload_enabled));
        true
    }

    /// The grid at `pair`, if created. upstream: `Map::getNGrid`
    #[must_use]
    pub fn get(&self, pair: GridPair) -> Option<&Grid> {
        self.grids.get(&pair)
    }

    /// The grid at `pair`, mutably.
    pub fn get_mut(&mut self, pair: GridPair) -> Option<&mut Grid> {
        self.grids.get_mut(&pair)
    }

    /// Whether the grid at `pair` exists and has instantiated its static spawns.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::IsLoaded` —
    /// `getNGrid(...) && isGridObjectDataLoaded(...)`
    #[must_use]
    pub fn is_loaded(&self, pair: GridPair) -> bool {
        self.grids.get(&pair).is_some_and(Grid::object_data_loaded)
    }

    /// Whether the grid at `pair` is missing or already scheduled for removal — the reference's
    /// test for "this grid is not somewhere an object should be put".
    ///
    /// upstream: classic/src/game/Maps/Map.h `Map::IsRemovalGrid`
    #[must_use]
    pub fn is_removal_grid(&self, pair: GridPair) -> bool {
        self.grids
            .get(&pair)
            .is_none_or(|grid| grid.state() == GridState::Removal)
    }

    /// Drops the grid at `pair` from the registry, returning it. The caller has already taken the
    /// grid's entities off the map.
    ///
    /// upstream: the `delete getNGrid(x, y); setNGrid(nullptr, x, y);` pair at the end of
    /// `Map::UnloadGrid`
    pub fn remove(&mut self, pair: GridPair) -> Option<Grid> {
        self.grids.remove(&pair)
    }

    /// How many created grids are in the `Active` state.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetLoadedGridsCount` (which, despite its name,
    /// counts `GRID_STATE_ACTIVE` grids rather than object-data-loaded ones)
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.grids
            .values()
            .filter(|grid| grid.state() == GridState::Active)
            .count()
    }

    /// How many grids exist.
    #[must_use]
    pub fn len(&self) -> usize {
        self.grids.len()
    }

    /// Whether no grid has been created yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grids.is_empty()
    }

    /// Every created grid's coordinate, in a stable order — the list to walk when ticking the state
    /// machine or unloading the whole map, taken up front so the walk can mutate the registry.
    ///
    /// upstream: the `GridRefManager<NGridType>` iteration in `Map::Update` and `Map::UnloadAll`,
    /// both of which likewise step the iterator before the update can delete the grid.
    #[must_use]
    pub fn pairs(&self) -> Vec<GridPair> {
        let mut pairs: Vec<GridPair> = self.grids.keys().copied().collect();
        pairs.sort_unstable();
        pairs
    }
}

/// Whether any of `positions` lies in, or within visibility of, the grid at `pair` — the test that
/// refuses to unload a grid a player could still see into.
///
/// `positions` is the reference's `m_mapRefManager` (every player on the map) followed by
/// `m_activeNonPlayers`; the caller chains them. `visibility_distance` is the map's
/// `GetVisibilityDistance()` in yards.
///
/// upstream: classic/src/game/Maps/Map.cpp `Map::ActiveObjectsNearGrid`
#[must_use]
pub fn active_objects_near_grid(
    pair: GridPair,
    visibility_distance: f32,
    positions: impl IntoIterator<Item = (f32, f32)>,
) -> bool {
    // The reference builds the box from the grid's cell block, then grows it by the number of cells
    // the map's visibility distance spans, so only cells nobody can see into are unloaded.
    //
    // Its `cell_max` is `cell_min + MAX_NUMBER_OF_CELLS`, one cell past the grid's last cell
    // (`cell_bounds().1` here), and the comparisons below are inclusive — so the box reaches one
    // cell further than the grid on the high side. That is the reference's arithmetic verbatim; it
    // only ever keeps a grid loaded longer, never less.
    let (min, _) = pair.cell_bounds();
    let range = cell_range(visibility_distance);
    let low_x = min.x.saturating_sub(range);
    let low_y = min.y.saturating_sub(range);
    let high_x = (min.x + MAX_NUMBER_OF_CELLS)
        .saturating_add(range)
        .min(CELLS_PER_MAP - 1);
    let high_y = (min.y + MAX_NUMBER_OF_CELLS)
        .saturating_add(range)
        .min(CELLS_PER_MAP - 1);

    positions.into_iter().any(|(x, y)| {
        let cell = super::cell_of(x, y);
        low_x <= cell.x && cell.x <= high_x && low_y <= cell.y && cell.y <= high_y
    })
}

/// How many cells the visibility distance spans, plus one.
///
/// upstream: `(int)ceilf(viewDist / SIZE_OF_GRID_CELL) + 1` in `Map::ActiveObjectsNearGrid`
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small non-negative cell count; a non-finite or negative distance clamps to 0 first"
)]
fn cell_range(visibility_distance: f32) -> u32 {
    let cells = (f64::from(visibility_distance.max(0.0)) / SIZE_OF_GRID_CELL).ceil();
    cells.clamp(0.0, f64::from(CELLS_PER_MAP)) as u32 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPIRY: Duration = Duration::from_mins(5);

    fn registry() -> GridRegistry {
        GridRegistry::new(EXPIRY, true)
    }

    #[test]
    fn the_map_centre_is_the_centre_grid() {
        // upstream: ComputeGridPair(0, 0) == (CENTER_GRID_ID, CENTER_GRID_ID).
        assert_eq!(grid_of(0.0, 0.0), GridPair { x: 32, y: 32 });
    }

    #[test]
    fn a_grid_spans_one_adt_tile() {
        // The half-grid offset puts the centre grid's span at `[0, SIZE_OF_GRIDS)`, so `0` and one
        // yard short of a full grid width share a grid and one yard past it does not.
        assert_eq!(grid_of(0.0, 0.0).x, 32);
        assert_eq!(grid_of(533.0, 0.0).x, 32);
        assert_eq!(grid_of(534.0, 0.0).x, 33);
        assert_eq!(grid_of(-1.0, 0.0).x, 31);
        // Stepping a whole grid width from anywhere moves exactly one grid.
        let here = grid_of(300.0, 300.0);
        let over = grid_of(300.0 + 533.333_3, 300.0);
        assert_eq!(over.x, here.x + 1);
        assert_eq!(over.y, here.y);
    }

    #[test]
    fn off_map_coordinates_clamp_to_the_border_grid() {
        assert_eq!(grid_of(1.0e9, -1.0e9), GridPair { x: 63, y: 0 });
        assert_eq!(grid_of(f32::NAN, f32::NAN), GridPair { x: 0, y: 0 });
    }

    #[test]
    fn the_cell_grid_and_the_coordinate_grid_agree() {
        // `ComputeGridPair` and `Cell(ComputeCellPair(..)).GridX()` are independent computations in
        // the reference; they must land on the same grid for the same point.
        for step in 0..64_i16 {
            let v = -12000.0 + f32::from(step) * 380.0;
            let by_coord = grid_of(v, v);
            let by_cell = GridPair::of_cell(super::super::cell_of(v, v));
            assert_eq!(by_coord, by_cell, "coordinate {v} disagrees");
        }
    }

    #[test]
    fn a_grids_cell_block_is_sixteen_cells_square() {
        let (min, max) = GridPair { x: 32, y: 32 }.cell_bounds();
        assert_eq!(min, CellPair { x: 512, y: 512 });
        assert_eq!(max, CellPair { x: 527, y: 527 });
        // Every cell in the block maps back to the grid.
        for x in min.x..=max.x {
            assert_eq!(
                GridPair::of_cell(CellPair { x, y: min.y }),
                GridPair { x: 32, y: 32 }
            );
        }
    }

    #[test]
    fn a_created_grid_starts_idle_and_unloaded() {
        let mut grids = registry();
        let pair = GridPair { x: 32, y: 32 };
        assert!(grids.ensure_created(pair), "the first call creates it");
        assert!(!grids.ensure_created(pair), "the second is a no-op");

        let grid = grids.get(pair).expect("created");
        assert_eq!(grid.state(), GridState::Idle);
        assert!(!grid.object_data_loaded());
        assert!(!grid.info().unload_lock());
        assert!(!grids.is_loaded(pair));
    }

    #[test]
    fn a_grid_walks_idle_to_removal_to_unload() {
        let mut grids = registry();
        let pair = GridPair { x: 10, y: 20 };
        grids.ensure_created(pair);
        let expiry = grids.expiry();
        let grid = grids.get_mut(pair).expect("created");

        // Idle schedules removal on the very next tick, whatever the diff.
        assert_eq!(
            grid.update(Duration::from_millis(1), expiry, || false),
            GridOutcome::Nothing
        );
        assert_eq!(grid.state(), GridState::Removal);

        // Removal counts down the full expiry before it asks to unload.
        assert_eq!(
            grid.update(expiry / 2, expiry, || false),
            GridOutcome::Nothing
        );
        assert_eq!(
            grid.update(expiry / 2, expiry, || false),
            GridOutcome::Unload
        );
    }

    #[test]
    fn an_active_grid_stays_active_while_something_is_near() {
        let mut grids = registry();
        let pair = GridPair { x: 1, y: 1 };
        grids.ensure_created(pair);
        let expiry = grids.expiry();
        let grid = grids.get_mut(pair).expect("created");
        grid.activate(expiry);
        assert_eq!(grid.state(), GridState::Active);

        // Activity is not even sampled until the (short) active countdown runs out.
        let mut sampled = false;
        grid.update(Duration::from_millis(1), expiry, || {
            sampled = true;
            true
        });
        assert!(!sampled, "activity is only checked when the timer passes");
        assert_eq!(grid.state(), GridState::Active);

        // Once it does, a live neighbourhood renews the countdown instead of idling the grid.
        grid.update(expiry, expiry, || true);
        assert_eq!(grid.state(), GridState::Active);

        // An empty neighbourhood drops it to Idle, which is the head of the unload cycle.
        grid.update(expiry, expiry, || false);
        assert_eq!(grid.state(), GridState::Idle);
    }

    #[test]
    fn grid_unload_disabled_pins_every_grid_forever() {
        // upstream: GridInfo(expiry, unload) sets i_unloadExplicitLock(!unload), so `GridUnload = 0`
        // makes every grid permanently locked and RemovalState::Update never unloads it.
        let mut grids = GridRegistry::new(EXPIRY, false);
        let pair = GridPair { x: 5, y: 5 };
        grids.ensure_created(pair);
        let expiry = grids.expiry();
        let grid = grids.get_mut(pair).expect("created");
        assert!(grid.info().unload_lock());

        grid.update(Duration::from_millis(1), expiry, || false);
        assert_eq!(grid.state(), GridState::Removal);
        for _ in 0..10 {
            assert_eq!(
                grid.update(expiry, expiry, || false),
                GridOutcome::Nothing,
                "a locked grid never asks to unload"
            );
        }
    }

    #[test]
    fn a_forced_active_spawn_keeps_its_grid_loaded() {
        // upstream: Map::ForceLoadGrid sets the explicit lock (ObjectMgr::LoadActiveEntities calls
        // it for every `*_EXTRA_FLAG_ACTIVE` spawn), and Map::AddToActive raises the active-object
        // lock on the spawn grid. Either one alone must hold the grid.
        let mut grids = registry();
        let expiry = grids.expiry();

        let forced = GridPair { x: 2, y: 3 };
        grids.ensure_created(forced);
        let grid = grids.get_mut(forced).expect("created");
        grid.set_object_data_loaded(true);
        grid.info_mut().set_unload_explicit_lock(true);
        grid.update(Duration::from_millis(1), expiry, || false);
        assert_eq!(
            grid.update(expiry, expiry, || false),
            GridOutcome::Nothing,
            "an explicitly locked grid is never unloaded"
        );

        let spawned = GridPair { x: 4, y: 5 };
        grids.ensure_created(spawned);
        let grid = grids.get_mut(spawned).expect("created");
        grid.info_mut().inc_unload_active_lock();
        grid.update(Duration::from_millis(1), expiry, || false);
        assert_eq!(grid.update(expiry, expiry, || false), GridOutcome::Nothing);

        // Releasing the last active object releases the grid.
        grid.info_mut().dec_unload_active_lock();
        assert!(!grid.info().unload_lock());
        assert_eq!(grid.update(expiry, expiry, || false), GridOutcome::Unload);
    }

    #[test]
    fn active_locks_nest() {
        let mut info = GridInfo::new(EXPIRY, true);
        info.inc_unload_active_lock();
        info.inc_unload_active_lock();
        info.dec_unload_active_lock();
        assert!(info.unload_lock(), "one active object still holds it");
        info.dec_unload_active_lock();
        assert!(!info.unload_lock());
        // Under-flow is harmless: the reference guards its decrement the same way.
        info.dec_unload_active_lock();
        assert_eq!(info.unload_active_lock_count(), 0);
    }

    #[test]
    fn a_removed_grid_leaves_the_registry() {
        let mut grids = registry();
        let pair = GridPair { x: 7, y: 7 };
        grids.ensure_created(pair);
        assert!(!grids.is_removal_grid(pair));
        assert_eq!(grids.len(), 1);
        assert!(grids.remove(pair).is_some());
        assert!(grids.is_empty());
        assert!(
            grids.is_removal_grid(pair),
            "a grid that does not exist counts as a removal grid"
        );
    }

    #[test]
    fn only_active_grids_are_counted_as_loaded() {
        let mut grids = registry();
        let expiry = grids.expiry();
        for x in 0..3 {
            let pair = GridPair { x, y: 0 };
            grids.ensure_created(pair);
        }
        assert_eq!(grids.active_count(), 0);
        grids
            .get_mut(GridPair { x: 1, y: 0 })
            .expect("created")
            .activate(expiry);
        assert_eq!(grids.active_count(), 1);
        assert_eq!(grids.pairs().len(), 3);
    }

    #[test]
    fn a_player_inside_the_grid_blocks_its_unload() {
        let pair = GridPair { x: 32, y: 32 };
        // The centre grid covers `[0, SIZE_OF_GRIDS)` on both axes.
        assert!(active_objects_near_grid(pair, 100.0, [(0.0, 0.0)]));
        assert!(active_objects_near_grid(pair, 100.0, [(500.0, 500.0)]));
        assert!(!active_objects_near_grid(
            pair,
            100.0,
            [] as [(f32, f32); 0]
        ));
    }

    #[test]
    fn a_player_within_visibility_of_the_grid_blocks_its_unload() {
        let pair = GridPair { x: 32, y: 32 };
        // Just outside the grid, but well inside a 300-yard visibility distance of its edge.
        let outside = (700.0_f32, 100.0_f32);
        assert_eq!(
            grid_of(outside.0, outside.1).x,
            33,
            "the point is one grid over"
        );
        assert!(active_objects_near_grid(pair, 300.0, [outside]));
        // A tiny visibility distance no longer reaches it.
        assert!(!active_objects_near_grid(pair, 1.0, [outside]));
    }

    #[test]
    fn a_distant_player_does_not_block_an_unload() {
        let pair = GridPair { x: 32, y: 32 };
        assert!(!active_objects_near_grid(
            pair,
            100.0,
            [(10_000.0, 10_000.0)]
        ));
    }
}
