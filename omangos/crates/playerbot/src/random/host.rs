//! Process-wide handle to the random-bot factory's `RandomFactoryWorld` and its
//! runtime tracking state.
//!
//! The host installs a native `RandomFactoryWorld` impl via [`install`] at
//! startup; the factory orchestration entry points ([`create_bots`],
//! [`create_guilds`], [`create_arena_teams`]) and the gate accessors
//! ([`random_bot_guilds`], [`random_bot_guilds_count`],
//! [`should_create_arena_teams`]) read it. State is a single
//! `OnceLock<Mutex<Option<_>>>` — `None` until [`install`], `Some` until
//! [`shutdown`].

use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use playerbot_world::RandomFactoryWorld;

use crate::random::factory::{
    FactoryState, create_random_arena_teams, create_random_bots, create_random_guilds,
};

struct RandomFactoryHostState {
    /// The installed `RandomFactoryWorld` impl. `Arc` so an orchestration call
    /// can clone out a handle and run without holding the outer lock.
    world: Arc<dyn RandomFactoryWorld>,
    /// Runtime tracking state — account / guild / arena-team ids plus the two
    /// "already ran the delete pass" latches.
    state: FactoryState,
}

fn state() -> &'static Mutex<Option<RandomFactoryHostState>> {
    static STATE: OnceLock<Mutex<Option<RandomFactoryHostState>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

// ── Lifecycle ─────────────────────────────────────────────────────────────

/// Install the native random-factory world. A second call replaces the
/// previous state.
pub fn install(world: Arc<dyn RandomFactoryWorld>) {
    *state().lock() = Some(RandomFactoryHostState {
        world,
        state: FactoryState::new(),
    });
}

/// Drop the cached state. Safe to call more than once.
pub fn shutdown() {
    drop(state().lock().take());
}

// ── Orchestration entry points ────────────────────────────────────────────

/// Port of `RandomPlayerbotFactory::CreateRandomBots()`. No-op before
/// [`install`].
pub fn create_bots() {
    let Some((world, mut factory_state)) = take_world_and_state() else {
        return;
    };
    let cfg = crate::config::get();
    create_random_bots(&cfg, world.as_ref(), &mut factory_state);
    put_back_state(factory_state);
}

/// Port of `RandomPlayerbotFactory::CreateRandomGuilds()`. No-op before
/// [`install`].
pub fn create_guilds() {
    let Some((world, mut factory_state)) = take_world_and_state() else {
        return;
    };
    let cfg = crate::config::get();
    create_random_guilds(&cfg, world.as_ref(), &mut factory_state);
    put_back_state(factory_state);
}

/// Port of `RandomPlayerbotFactory::CreateRandomArenaTeams()` (TBC/WotLK; an
/// empty stub on Classic). No-op before [`install`].
pub fn create_arena_teams() {
    let Some((world, mut factory_state)) = take_world_and_state() else {
        return;
    };
    let cfg = crate::config::get();
    create_random_arena_teams(&cfg, world.as_ref(), &mut factory_state);
    put_back_state(factory_state);
}

// ── Gate helpers (consumed by `factory`) ───────────────────────────────────

/// PlayerBots `PlayerbotFactory::InitArenaTeam` gate — true iff `bot_account_id` is a
/// tracked random-bot account and the arena-team count is below `target`.
#[cfg(any(feature = "tbc", feature = "wotlk"))]
pub(crate) fn should_create_arena_teams(bot_account_id: u32, target: u32) -> bool {
    let guard = state().lock();
    let Some(st) = guard.as_ref() else {
        return false;
    };
    st.state.random_bot_accounts.contains(&bot_account_id)
        && (st.state.random_bot_arena_teams.len() as u32) < target
}

/// `PlayerBots` `PlayerbotFactory::InitGuild` gate — current count of tracked random-bot
/// guild ids. 0 before [`install`].
pub(crate) fn random_bot_guilds_count() -> u32 {
    let guard = state().lock();
    guard.as_ref().map_or(0, |st| {
        u32::try_from(st.state.random_bot_guilds.len()).unwrap_or(u32::MAX)
    })
}

/// Snapshot the tracked random-bot guild ids for `factory::guild::init_guild`.
pub(crate) fn random_bot_guilds() -> Vec<u32> {
    let guard = state().lock();
    guard
        .as_ref()
        .map_or_else(Vec::new, |st| st.state.random_bot_guilds.clone())
}

// ── Internal helpers ──────────────────────────────────────────────────────

/// Clone the world handle and move the runtime state out, leaving a default so
/// concurrent accessors never observe stale data.
fn take_world_and_state() -> Option<(Arc<dyn RandomFactoryWorld>, FactoryState)> {
    let mut guard = state().lock();
    let st = guard.as_mut()?;
    Some((Arc::clone(&st.world), std::mem::take(&mut st.state)))
}

/// Commit a mutated `FactoryState` back. Silently discards it if the module was
/// shut down in between (must not panic).
fn put_back_state(factory_state: FactoryState) {
    let mut guard = state().lock();
    if let Some(st) = guard.as_mut() {
        st.state = factory_state;
    }
}
