//! Per-map game-event state, extracted from [`MapState`](super::MapState).
//!
//! The world game-event system's per-map fields — the shared schedule store, this map's event-gated
//! spawn links, the set of events currently applied, and the GM force-start/stop overrides — grouped
//! into one owned sub-struct. Pure data grouping; the event tick and `.event` handlers stay on
//! `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use db::PgPool;
use rand::Rng;
use shared::ObjectGuid;

use super::MapState;
use super::{
    AHN_QIRAJ_PERSIST_KEY, EMERALD_DRAGONS_PERSIST_KEY, MapHandle, OnlinePlayer, Outgoing,
    SCOURGE_PERSIST_KEY, SI_EVENT_50_INVASIONS, SI_EVENT_100_INVASIONS, SI_EVENT_150_INVASIONS,
    SI_EVENT_INVASIONS_DONE, SI_EVENT_MAIN, SI_MOUTH_OF_KELTHUZAD, SI_PALLID_HORROR,
    SI_PATCHWORK_TERROR, SI_RETRY_MS, SI_ZONE_ATTACK_MAX_MS, SI_ZONE_ATTACK_MIN_MS,
    WORLD_STATE_TICK, WorldHandle,
};
use crate::game_events::{EventSpawns, GameEventStore};
use crate::world_state;

/// The persist key for the Love is in the Air counters row, serializing its upserts on one shard
/// like the other singleton world-event rows.
const LOVE_IS_IN_THE_AIR_PERSIST_KEY: u64 = 0xE0E0_0004;

/// A map's game-event state: the shared schedule plus this map's live event application.
pub(crate) struct GameEventState {
    /// Game-event schedules, shared read-only across maps.
    pub(crate) store: Arc<GameEventStore>,
    /// This map's event-gated spawn links.
    pub(crate) spawns: EventSpawns,
    /// Events whose spawn changes are currently applied to this map.
    pub(crate) applied: HashSet<u16>,
    /// Events a GM has force-started (`true`) or force-stopped (`false`) via `.event start/stop`,
    /// overriding the wall-clock schedule until toggled again. upstream: the operator-started
    /// events an admin interface manages.
    pub(crate) forced: HashMap<u16, bool>,
}

impl GameEventState {
    /// Builds the game-event state around the shared schedule store; the live application starts empty.
    pub(crate) fn new(store: Arc<GameEventStore>) -> Self {
        Self {
            store,
            spawns: EventSpawns::default(),
            applied: HashSet::new(),
            forced: HashMap::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// World-state / game-event orchestration free functions relocated verbatim from
// `super` (world.rs).
// ---------------------------------------------------------------------------

/// A persistable snapshot of the Ahn'Qiraj War Effort (the `i32`/`i64` shapes the DB row takes).
pub(crate) struct AqSnapshot {
    phase: i32,
    timer_ms: i64,
    killed_bosses: i32,
    counters: Vec<i32>,
    /// The Phase-2 caravan tier (the visible supply shrinks one tier per remaining day).
    /// upstream: `m_phase2Tier`.
    phase2_tier: i32,
}

/// A persistable snapshot of the Scourge Invasion's long-term progress. We store whether the event
/// runs, how many zones have been defended (which drives the milestone tiers), the last zone
/// attacked (so the rotation doesn't immediately repeat), and the per-zone necropolis counts so an
/// in-progress invasion resumes where it left off across a restart. The `scourge_invasion` row
/// reuses the generic `world_event_state` columns: `phase` ← state, `killed_bosses` ← battles won,
/// `timer_ms` ← last attack zone, `counters` ← the six `m_remaining` necropolis counts.
#[derive(Clone)]
pub(crate) struct SiSnapshot {
    state: i32,
    battles_won: i32,
    last_attack_zone: i64,
    /// The six per-zone necropolis counts (`m_remaining`), so a mid-invasion restart resumes.
    /// upstream: `m_remaining[]`.
    remaining: Vec<i32>,
}

/// A persistable snapshot of the Emerald Dream dragon rotation, reusing the generic
/// `world_event_state` columns the way the Scourge Invasion does: `phase` ← the dead mask,
/// `timer_ms` ← the respawn countdown, `counters` ← the four chosen-position entries.
pub(crate) struct EmeraldSnapshot {
    state: i32,
    timer_ms: i64,
    chosen_positions: Vec<i32>,
}

/// Snapshots the live emerald-dragon rotation for persistence (taken under the lock, saved after).
pub(crate) fn emerald_snapshot(ed: &world_state::EmeraldDragons) -> EmeraldSnapshot {
    EmeraldSnapshot {
        state: i32::from(ed.state()),
        timer_ms: i64::try_from(ed.timer_ms()).unwrap_or(i64::MAX),
        chosen_positions: ed
            .chosen_positions()
            .iter()
            .map(|&c| i32::try_from(c).unwrap_or(0))
            .collect(),
    }
}

/// Snapshots the live War Effort for persistence (taken under the lock, saved after release).
pub(crate) fn aq_snapshot(aq: &world_state::AhnQiraj) -> AqSnapshot {
    AqSnapshot {
        phase: i32::try_from(aq.phase().ordinal()).unwrap_or(0),
        timer_ms: i64::try_from(aq.timer_ms()).unwrap_or(i64::MAX),
        killed_bosses: i32::try_from(aq.killed_bosses()).unwrap_or(0),
        phase2_tier: i32::try_from(aq.phase2_tier()).unwrap_or(0),
        counters: aq
            .counters()
            .iter()
            .map(|&c| i32::try_from(c).unwrap_or(i32::MAX))
            .collect(),
    }
}

/// Loads the persisted server-wide event state, falling back to the default when nothing is
/// stored. upstream: the `WorldState::Load` `SAVE_ID_AHN_QIRAJ` arm.
pub(crate) async fn load_world_state(pool: &PgPool) -> world_state::WorldState {
    let mut state = world_state::WorldState::default();
    match sqlx::query!(
        "SELECT phase, timer_ms, killed_bosses, counters, phase2_tier \
         FROM vanilla.world_event_state WHERE event_key = 'ahn_qiraj'"
    )
    .fetch_optional(pool)
    .await
    {
        Ok(Some(row)) => {
            let counters: Vec<u32> = row
                .counters
                .iter()
                .map(|&c| u32::try_from(c).unwrap_or(0))
                .collect();
            state.ahn_qiraj = world_state::AhnQiraj::restore(
                world_state::AqPhase::from_ordinal(u32::try_from(row.phase).unwrap_or(0)),
                u64::try_from(row.timer_ms).unwrap_or(0),
                u32::try_from(row.killed_bosses).unwrap_or(0),
                &counters,
                u32::try_from(row.phase2_tier).unwrap_or(0),
            );
            // Re-derive the caravan spawn set for the current phase so a later tier shrink only
            // despawns the delta. upstream: `WorldState::Load` calls `SpawnWarEffortGos()`.
            let _caravan = state.ahn_qiraj.spawn_war_effort_gos();
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load world event state"),
    }
    match sqlx::query!(
        "SELECT phase, timer_ms, killed_bosses, counters \
         FROM vanilla.world_event_state WHERE event_key = 'scourge_invasion'"
    )
    .fetch_optional(pool)
    .await
    {
        Ok(Some(row)) => {
            // The per-zone necropolis counts (`m_remaining`) are restored so an enabled invasion
            // resumes its standing attacks rather than starting the rotation over. upstream:
            // `WorldState::Load` restores `m_remaining[]`; `OnEnable` resumes any zone with
            // remaining > 0.
            let remaining: Vec<u32> = row
                .counters
                .iter()
                .map(|&c| u32::try_from(c).unwrap_or(0))
                .collect();
            state.scourge_invasion = world_state::ScourgeInvasion::restore(
                world_state::SiState::from_ordinal(u32::try_from(row.phase).unwrap_or(0)),
                u32::try_from(row.killed_bosses).unwrap_or(0),
                u32::try_from(row.timer_ms).unwrap_or(0),
                &remaining,
            );
            if state.scourge_invasion.state() == world_state::SiState::Enabled {
                state.scourge_invasion.enable();
            }
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load Scourge Invasion state"),
    }
    // The emerald-dragon rotation reuses the generic columns: phase ← dead mask, timer_ms ←
    // respawn countdown, counters ← the four chosen-position entries. A pristine server has no row,
    // leaving the default "all dead" state so the first orchestration tick rolls a fresh rotation.
    // upstream: the `SAVE_ID_EMERALD_DRAGONS` load arm.
    match sqlx::query!(
        "SELECT phase, timer_ms, counters \
         FROM vanilla.world_event_state WHERE event_key = 'emerald_dragons'"
    )
    .fetch_optional(pool)
    .await
    {
        Ok(Some(row)) => {
            let chosen: Vec<u32> = row
                .counters
                .iter()
                .map(|&c| u32::try_from(c).unwrap_or(0))
                .collect();
            state.emerald_dragons = world_state::EmeraldDragons::restore(
                u8::try_from(row.phase).unwrap_or(0),
                u64::try_from(row.timer_ms).unwrap_or(0),
                &chosen,
            );
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load Emerald Dragon state"),
    }
    // The Love is in the Air leader counters ride the generic `counters` column (the other columns
    // are unused). No row — a pristine server — leaves every counter at 0, as upstream's
    // constructor does. Only this row restores them: upstream's War Effort arm zeroes them when its
    // own blob fails to parse, UPSTREAM_BUGS.md (A malformed Ahn'Qiraj save wipes the Love is in
    // the Air counters). upstream: the `SAVE_ID_LOVE_IS_IN_THE_AIR` load arm (:169-185).
    match sqlx::query!(
        "SELECT counters FROM vanilla.world_event_state WHERE event_key = 'love_is_in_the_air'"
    )
    .fetch_optional(pool)
    .await
    {
        Ok(Some(row)) => {
            let counters: Vec<u32> = row
                .counters
                .iter()
                .map(|&c| u32::try_from(c).unwrap_or(0))
                .collect();
            state.love_is_in_the_air = world_state::LoveIsInTheAir::restore(&counters);
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load Love is in the Air counters"),
    }
    state
}

/// Persists the Love is in the Air leader counters (an upsert after every counted gift), reusing
/// the generic `world_event_state` columns: `counters` ← the eight counter slots, the rest 0. Each
/// counter is the `uint32` upstream keeps, stored bit-for-bit in the `integer` column.
/// upstream: `WorldState::Save(SAVE_ID_LOVE_IS_IN_THE_AIR)` (:252-262)
pub(crate) fn spawn_love_is_in_the_air_save(pool: PgPool, love: &world_state::LoveIsInTheAir) {
    let counters: Vec<i32> = love.counters().iter().map(|&c| c.cast_signed()).collect();
    crate::persist::submit(LOVE_IS_IN_THE_AIR_PERSIST_KEY, async move {
        if let Err(err) = sqlx::query!(
            "INSERT INTO vanilla.world_event_state \
                 (event_key, phase, timer_ms, killed_bosses, counters, phase2_tier) \
             VALUES ('love_is_in_the_air', 0, 0, 0, $1, 0) \
             ON CONFLICT (event_key) DO UPDATE SET counters = $1",
            &counters,
        )
        .execute(&pool)
        .await
        {
            tracing::error!(?err, "could not save Love is in the Air counters");
        }
    });
}

impl MapState {
    /// `GameObject::Use`'s world-state step, run by every route into a use: a Love is in the Air
    /// leader trap counts one more gift for its leader — server-wide, saved at once — and every
    /// player in a capital city is sent that leader's count and their faction's total, through
    /// the world task (the counters' audience spans every map). Any other object does nothing.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1495,
    /// `sWorldState.HandleGameObjectUse(this, user)`) → classic/src/game/World/WorldState.cpp
    /// `WorldState::HandleGameObjectUse` (:280-333), `HandleExternalEvent` (:480-485),
    /// `SendWorldstateUpdate` to `m_loveIsInTheAirCapitalsPlayers` (:540-546)
    pub(super) fn world_state_gameobject_use(&mut self, entry: u32) {
        let counted = {
            let mut state = self.sim.script_services.world_state.lock();
            state
                .handle_gameobject_use(entry)
                .map(|updates| (updates, state.love_is_in_the_air.clone()))
        };
        let Some((updates, love)) = counted else {
            return;
        };
        spawn_love_is_in_the_air_save(self.sim.pool.clone(), &love);
        self.sim
            .script_services
            .world
            .update_world_states_in_capitals(updates.to_vec());
    }
}

/// Persists the Ahn'Qiraj War Effort (an upsert run after every mutation). upstream:
/// `WorldState::Save(SAVE_ID_AHN_QIRAJ)`.
pub(crate) fn spawn_ahn_qiraj_save(pool: PgPool, snapshot: AqSnapshot) {
    crate::persist::submit(AHN_QIRAJ_PERSIST_KEY, async move {
        if let Err(err) = sqlx::query!(
            "INSERT INTO vanilla.world_event_state \
                 (event_key, phase, timer_ms, killed_bosses, counters, phase2_tier) \
             VALUES ('ahn_qiraj', $1, $2, $3, $4, $5) \
             ON CONFLICT (event_key) DO UPDATE \
                 SET phase = $1, timer_ms = $2, killed_bosses = $3, counters = $4, \
                     phase2_tier = $5",
            snapshot.phase,
            snapshot.timer_ms,
            snapshot.killed_bosses,
            &snapshot.counters,
            snapshot.phase2_tier,
        )
        .execute(&pool)
        .await
        {
            tracing::error!(?err, "could not save Ahn'Qiraj war effort");
        }
    });
}

/// Persists the emerald-dragon rotation (an upsert run after every death and respawn roll),
/// reusing the generic `world_event_state` columns (`killed_bosses`/`phase2_tier` unused → 0).
/// upstream: `WorldState::Save(SAVE_ID_EMERALD_DRAGONS)`.
pub(crate) fn spawn_emerald_dragons_save(pool: PgPool, snapshot: EmeraldSnapshot) {
    crate::persist::submit(EMERALD_DRAGONS_PERSIST_KEY, async move {
        if let Err(err) = sqlx::query!(
            "INSERT INTO vanilla.world_event_state \
                 (event_key, phase, timer_ms, killed_bosses, counters, phase2_tier) \
             VALUES ('emerald_dragons', $1, $2, 0, $3, 0) \
             ON CONFLICT (event_key) DO UPDATE \
                 SET phase = $1, timer_ms = $2, counters = $3",
            snapshot.state,
            snapshot.timer_ms,
            &snapshot.chosen_positions,
        )
        .execute(&pool)
        .await
        {
            tracing::error!(?err, "could not save Emerald Dragon rotation");
        }
    });
}

/// Snapshots the Scourge Invasion's persistable progress (taken under the lock, saved after).
pub(crate) fn si_snapshot(si: &world_state::ScourgeInvasion) -> SiSnapshot {
    SiSnapshot {
        state: i32::try_from(si.state().ordinal()).unwrap_or(0),
        battles_won: i32::try_from(si.battles_won()).unwrap_or(i32::MAX),
        last_attack_zone: i64::from(si.last_attack_zone()),
        remaining: si
            .remaining_counts()
            .iter()
            .map(|&n| i32::try_from(n).unwrap_or(0))
            .collect(),
    }
}

/// Persists the Scourge Invasion progress (an upsert after a state change or a defended zone).
/// upstream: `WorldState::Save(SAVE_ID_SCOURGE_INVASION)`.
pub(crate) fn spawn_scourge_invasion_save(pool: PgPool, snapshot: SiSnapshot) {
    crate::persist::submit(SCOURGE_PERSIST_KEY, async move {
        // `counters` carries the six per-zone necropolis counts so an in-progress invasion resumes.
        if let Err(err) = sqlx::query!(
            "INSERT INTO vanilla.world_event_state \
                 (event_key, phase, timer_ms, killed_bosses, counters) \
             VALUES ('scourge_invasion', $1, $2, $3, $4) \
             ON CONFLICT (event_key) DO UPDATE \
                 SET phase = $1, timer_ms = $2, killed_bosses = $3, counters = $4",
            snapshot.state,
            snapshot.last_attack_zone,
            snapshot.battles_won,
            &snapshot.remaining,
        )
        .execute(&pool)
        .await
        {
            tracing::error!(?err, "could not save Scourge Invasion progress");
        }
    });
}

/// Spawns the single owner of the server-wide event timers: one detached, server-lifetime task
/// that advances the world state on a coarse beat (so the five-day transport and ten-hour war
/// countdowns roll over to their next phase). Detached because it lives exactly as long as the
/// process. upstream: the `m_aqData.m_timer` arm of `WorldState::Update`.
pub(crate) fn spawn_world_state_ticker(
    world_state: Arc<parking_lot::Mutex<world_state::WorldState>>,
    pool: PgPool,
    world: WorldHandle,
) {
    let tick_ms = u64::try_from(WORLD_STATE_TICK.as_millis()).unwrap_or(60_000);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(WORLD_STATE_TICK);
        interval.tick().await; // the first tick fires immediately; skip it
        loop {
            interval.tick().await;
            // The guard is dropped before the next await; nothing is held across it.
            let (transition, despawn, killed_bosses, snapshot) = {
                let mut state = world_state.lock();
                let transition = state.ahn_qiraj.tick(tick_ms);
                // Phase-2 caravan shrink: despawn props above the new day-tier. upstream: the
                // Phase-2 arm of `WorldState::Update` → `ChangeWarEffortPhase2Tier`.
                let despawn = state.ahn_qiraj.tick_phase2_caravan();
                (
                    transition,
                    despawn,
                    state.ahn_qiraj.killed_bosses(),
                    aq_snapshot(&state.ahn_qiraj),
                )
            };
            let caravan_changed = !despawn.is_empty();
            for (db_guid, team) in despawn {
                world.despawn_war_effort_go(db_guid, team.map());
            }
            if let Some(phase) = transition {
                tracing::info!(?phase, "Ahn'Qiraj War Effort advanced to a new phase");
                toggle_aq_phase_events(&world, phase, killed_bosses);
                // A transition to the transport phase opens the days-left readout for capitals.
                if phase == world_state::AqPhase::TransportingResources {
                    let days = world_state.lock().ahn_qiraj.days_remaining();
                    world.update_world_states_in_capitals(vec![(
                        world_state::WORLD_STATE_AQ_DAYS_LEFT,
                        days,
                    )]);
                }
                spawn_ahn_qiraj_save(pool.clone(), snapshot);
            } else if caravan_changed {
                // Persist the phase2-tier change even without a phase roll.
                spawn_ahn_qiraj_save(pool.clone(), snapshot);
            }
        }
    });
}

/// A random re-attack delay in the `[45, 60]`-minute window — a cleared zone's and a city's alike.
/// upstream: `urand(ZONE_ATTACK_TIMER_MIN, ZONE_ATTACK_TIMER_MAX)` /
/// `urand(CITY_ATTACK_TIMER_MIN, CITY_ATTACK_TIMER_MAX)` (both 45..60 min).
pub(crate) fn si_next_attack_ms() -> u64 {
    rand::rng().random_range(SI_ZONE_ATTACK_MIN_MS..=SI_ZONE_ATTACK_MAX_MS)
}

/// Drives the Scourge Invasion from the world registry (which holds the live map handles):
/// advances the per-zone attack timers and, for each that fires on a loaded continent, opens an
/// invasion — its DB spawns appear (the zone game event) and the Mouth of Kel'Thuzad is summoned
/// at the zone gate. The decision is made under the lock; the spawns happen after releasing it.
/// upstream: the SI arm of `WorldState::Update` + `StartNewInvasion`.
pub(crate) fn orchestrate_scourge_invasion(
    world_state: &Arc<parking_lot::Mutex<world_state::WorldState>>,
    maps: &HashMap<(u32, u32), MapHandle>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    resumed_zones: &mut HashSet<u32>,
    tick_ms: u64,
) {
    let mut rng = rand::rng();
    // The 10-second-equivalent broadcast tick: push the SI world-state readouts to every player
    // in world while the invasion runs. upstream: `BroadcastSIWorldstates` in `WorldState::Update`.
    let (si_states, resume): (
        Vec<world_state::WorldStateEntry>,
        Vec<world_state::InvasionZone>,
    ) = {
        let state = world_state.lock();
        let si = &state.scourge_invasion;
        if si.state() == world_state::SiState::Disabled {
            (Vec::new(), Vec::new())
        } else {
            // Resume any persisted-but-not-yet-resumed zone whose continent is now live.
            let resume: Vec<world_state::InvasionZone> = si
                .zones_to_resume()
                .into_iter()
                .filter(|z| !resumed_zones.contains(&z.zone_id) && maps.contains_key(&(z.map, 0)))
                .collect();
            (si.world_state_entries(), resume)
        }
    };
    if !si_states.is_empty() {
        broadcast_world_states(online, &si_states);
    }
    for zone in resume {
        if let Some(handle) = maps.get(&(zone.map, 0)) {
            let (x, y, z, o) = zone.mouth;
            handle.summon_creature(SI_MOUTH_OF_KELTHUZAD, x, y, z, o, 0);
            resumed_zones.insert(zone.zone_id);
            tracing::info!(
                zone = zone.zone_id,
                "Scourge Invasion resumed after restart"
            );
        }
    }

    let (invasions, raids): (Vec<world_state::InvasionZone>, Vec<world_state::CityAttack>) = {
        let mut state = world_state.lock();
        let si = &mut state.scourge_invasion;
        if si.state() == world_state::SiState::Disabled {
            return;
        }
        let mut started = Vec::new();
        let mut raids = Vec::new();
        for timer in si.tick_timers(tick_ms) {
            if let Some(meta) = world_state::INVASION_ZONES.get(timer) {
                if maps.contains_key(&(meta.map, 0)) {
                    if let Some(opened) = si.start_invasion(timer) {
                        started.push(opened);
                        // The timer stays disarmed while the zone is active; it re-arms only once
                        // players clear the last necropolis (see `si_necropolis_destroyed`).
                        // upstream: `HandleActiveZone` sets `next_attack` on clear, not at spawn.
                    }
                } else {
                    si.set_timer(timer, SI_RETRY_MS); // no live task — retry soon
                }
            } else if let Some(city) = world_state::CITY_ATTACKS
                .iter()
                .find(|c| c.timer_index == timer)
            {
                // A city raid: re-arm for the next attack right away, `urand(45, 60)` minutes out;
                // the Pallid's death re-arms it again from the moment it falls
                // (`ScriptCtx::si_city_attack_defeated`). upstream: `StartNewCityAttackIfTime`'s
                // re-schedule (`urand(CITY_ATTACK_TIMER_MIN, CITY_ATTACK_TIMER_MAX)`).
                if maps.contains_key(&(city.map, 0)) {
                    raids.push(*city);
                    si.set_timer(timer, si_next_attack_ms());
                } else {
                    si.set_timer(timer, SI_RETRY_MS);
                }
            }
        }
        (started, raids)
    };
    for zone in invasions {
        for handle in maps.values() {
            handle.set_event_active(zone.event, true);
        }
        if let Some(handle) = maps.get(&(zone.map, 0)) {
            let (x, y, z, o) = zone.mouth;
            handle.summon_creature(SI_MOUTH_OF_KELTHUZAD, x, y, z, o, 0);
        }
        tracing::info!(zone = zone.zone_id, "Scourge Invasion launched in a zone");
    }
    for city in raids {
        let Some(handle) = maps.get(&(city.map, 0)) else {
            continue;
        };
        let point = city
            .pallid_points
            .get(rng.random_range(0..city.pallid_points.len()))
            .copied()
            .unwrap_or_default();
        let pallid = if rng.random_bool(0.5) {
            SI_PALLID_HORROR
        } else {
            SI_PATCHWORK_TERROR
        };
        let (x, y, z, o) = point;
        handle.summon_creature(pallid, x, y, z, o, 0);
        tracing::info!(zone = city.zone_id, "Scourge Invasion raids a capital city");
    }
}

/// Drives the Emerald Dream dragon rotation from the world registry (which holds the live map
/// handles): on the first tick once both continents are loaded it spawns whichever dragons should
/// stand (rolling a fresh rotation on a pristine server), and thereafter advances the shared
/// 30-hour respawn countdown, rolling a new rotation and re-summoning all four when it elapses.
/// Like the Scourge Invasion this lives here, not in the detached world-state ticker, because the
/// dragons summon on specific live continents. The decision is made under the lock; the summons
/// happen after releasing it. upstream: `WorldState::RespawnEmeraldDragons` (called from `OnEnable`
/// and the `m_emeraldDragonsTimer` arm of `WorldState::Update`).
pub(crate) fn orchestrate_emerald_dragons(
    world_state: &Arc<parking_lot::Mutex<world_state::WorldState>>,
    maps: &HashMap<(u32, u32), MapHandle>,
    pool: &PgPool,
    booted: &mut bool,
    tick_ms: u64,
) {
    // The dragons roam the two open continents; defer the initial spawn until both are live (the
    // continents are usually up immediately, but a cold start may not have placed them yet).
    let continents_live = maps.contains_key(&(0, 0)) && maps.contains_key(&(1, 0));
    let (orders, snapshot) = {
        let mut state = world_state.lock();
        let ed = &mut state.emerald_dragons;
        let respawn = if *booted {
            // The 30-hour respawn timer: when it elapses, roll a fresh rotation for all four.
            ed.tick(tick_ms)
        } else if continents_live {
            *booted = true;
            true // first spawn: place whoever should stand (a pristine server rolls a rotation)
        } else {
            return;
        };
        if !respawn {
            return;
        }
        // Rolls only when all four are dead (a pristine server or an elapsed respawn); a partially
        // cleared rotation keeps its assignment and just re-places the survivors.
        ed.roll_rotation_if_all_dead(|upper| rand::rng().random_range(0..=upper));
        let orders = ed.spawn_orders();
        if orders.is_empty() {
            return;
        }
        (orders, emerald_snapshot(ed))
    };
    spawn_emerald_dragons_save(pool.clone(), snapshot);
    for order in orders {
        if let Some(handle) = maps.get(&(order.spawn.map, 0)) {
            handle.summon_creature(
                order.entry,
                order.spawn.x,
                order.spawn.y,
                order.spawn.z,
                order.spawn.o,
                order.spawn.path_id,
            );
            tracing::info!(entry = order.entry, "Emerald Dream dragon spawned");
        }
    }
}

/// One `SMSG_UPDATE_WORLD_STATE` carrying a `(state id, value)` pair. upstream:
/// `Player::SendUpdateWorldState`.
pub(crate) fn world_state_message(
    entry: world_state::WorldStateEntry,
) -> (wire::ServerOpcode, Vec<u8>) {
    let (state, value) = entry;
    wire::server::world_events::update_world_state(state, value)
}

/// Pushes a set of world-state UI updates to every player in world — the Scourge Invasion
/// broadcast tick. upstream: the `BroadcastSIWorldstates` loop over `GetPlayers()`.
pub(crate) fn broadcast_world_states(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    states: &[world_state::WorldStateEntry],
) {
    for player in online.values() {
        for &entry in states {
            let _ = player.session.send({
                let (opcode, body) = world_state_message(entry);
                Outgoing::Packet { opcode, body }
            });
        }
    }
}

/// Pushes a set of world-state UI updates to players currently in a capital city — the AQ War
/// Effort resource bars / days-left counter. upstream: the `m_warEffortWorldstatesPlayers` fan-out
/// of `AddWarEffortProgress` / the Phase-2 transition.
pub(crate) fn send_world_states_to_capitals(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    states: &[world_state::WorldStateEntry],
) {
    for player in online.values() {
        if !world_state::AQ_CAPITAL_ZONES.contains(&u32::from(player.party_stats.zone)) {
            continue;
        }
        for &entry in states {
            let _ = player.session.send({
                let (opcode, body) = world_state_message(entry);
                Outgoing::Packet { opcode, body }
            });
        }
    }
}

/// Reconciles the defended-zone milestone game events to the server-wide victory tally: as
/// `battles_won` climbs past 50 / 100 / 150 the Argent Dawn reinforcement waves escalate, and at
/// 150 the invasion itself ends. upstream: `WorldState::HandleDefendedZones` (mirrored branch for
/// branch — the counter is monotonic so each clear walks exactly one transition).
pub(crate) fn apply_scourge_defended_zones(world: &WorldHandle, battles_won: u32) {
    if battles_won < 50 {
        world.set_event_active(SI_EVENT_50_INVASIONS, false);
        world.set_event_active(SI_EVENT_100_INVASIONS, false);
        world.set_event_active(SI_EVENT_150_INVASIONS, false);
    } else if battles_won < 100 {
        world.set_event_active(SI_EVENT_50_INVASIONS, true);
    } else if battles_won < 150 {
        world.set_event_active(SI_EVENT_50_INVASIONS, false);
        world.set_event_active(SI_EVENT_100_INVASIONS, true);
    } else {
        world.set_event_active(SI_EVENT_MAIN, false);
        world.set_event_active(SI_EVENT_50_INVASIONS, false);
        world.set_event_active(SI_EVENT_100_INVASIONS, false);
        world.set_event_active(SI_EVENT_INVASIONS_DONE, true);
        world.set_event_active(SI_EVENT_150_INVASIONS, true);
    }
}

/// Swaps the War Effort phase game events on a transition: the prior phase's DB spawns stop and
/// the new phase's start. Entering Phase 4 (the ten-hour war) also re-asserts the "boss dead"
/// events for each already-killed colossus so it stays down when the war's DB spawns load; leaving
/// Phase 4 stops all three. `killed_bosses` is the current Silithus boss-kill bitmask. upstream:
/// `HandleWarEffortPhaseTransition`'s `Stop`/`StartWarEffortEvent` (incl. the `m_killedBosses` arm).
pub(crate) fn toggle_aq_phase_events(
    world: &WorldHandle,
    new_phase: world_state::AqPhase,
    killed_bosses: u32,
) {
    let prior = world_state::AqPhase::from_ordinal(new_phase.ordinal().saturating_sub(1));
    if let Some(event) = prior.game_event() {
        world.set_event_active(event, false);
    }
    // Leaving the ten-hour war stops every boss-dead event. upstream: `StopWarEffortEvent`'s
    // Phase-4 arm.
    if prior == world_state::AqPhase::TenHourWar {
        for boss in world_state::SilithusBoss::all() {
            world.set_event_active(boss.dead_event(), false);
        }
    }
    if let Some(event) = new_phase.game_event() {
        world.set_event_active(event, true);
    }
    // Entering the war re-asserts the dead set for already-fallen colossi. upstream:
    // `StartWarEffortEvent`'s Phase-4 `m_killedBosses` checks.
    if new_phase == world_state::AqPhase::TenHourWar {
        for boss in world_state::SilithusBoss::all() {
            if boss.killed_in(killed_bosses) {
                world.set_event_active(boss.dead_event(), true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;
    use tokio::time::Instant;

    use super::super::WorldCommand;
    use super::super::harness::TestMap;
    use crate::entities::go_type;
    use crate::world_state::LoveLeader;

    /// Thrall's Love is in the Air event trap (`gameobject_template` 181088): type 6 TRAP, every
    /// data field 0.
    const EVENT_TRAP_THRALL: u32 = 181_088;

    /// Thrall's event trap at the origin, with a level-60 player beside it.
    fn thralls_trap() -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = TestMap::new();
        let trap = fixture.spawn_gameobject(|object| {
            object.entry = EVENT_TRAP_THRALL;
            object.go_type = go_type::TRAP;
        });
        let player = fixture.spawn_player(|player| {
            player.level = 60;
            player.position.x = 2.0;
        });
        (fixture, trap, player)
    }

    /// Thrall's count and the capital-city world-state pushes the map sent the world task.
    fn counted(fixture: &mut TestMap) -> (u32, Vec<Vec<(u32, u32)>>) {
        let count = fixture
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .love_is_in_the_air
            .counter(LoveLeader::Thrall);
        let pushes = fixture
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorldCommand::UpdateWorldStates {
                    states,
                    capitals_only: true,
                } => Some(states),
                _ => None,
            })
            .collect();
        (count, pushes)
    }

    /// Every route into `GameObject::Use` ends its head with `sWorldState.HandleGameObjectUse`:
    /// using Thrall's event trap — sprung through the trap route (a spell's `ACTIVATE_OBJECT`, a
    /// unit stepping in, a script's activate), used by a player, used by itself on a unit, or
    /// activated by a unit — counts exactly one gift for Thrall each time and sends every capital
    /// player his count (2200) and the Horde total (2207).
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1495) →
    /// classic/src/game/World/WorldState.cpp `WorldState::HandleGameObjectUse`
    /// (`OBJECT_EVENT_TRAP_THRALL`, :284-290)
    #[tokio::test]
    async fn every_use_route_counts_a_love_is_in_the_air_leader_gift() {
        // Arrange
        let (mut fixture, trap, player) = thralls_trap();

        // Act + Assert — the trap route.
        fixture.map().use_trap_object(trap, player, Instant::now());
        assert_eq!(
            counted(&mut fixture),
            (1, vec![vec![(2200, 1), (2207, 1)]]),
            "a trap use counts once"
        );

        // Act + Assert — a player's use.
        fixture.map().gameobject_use_unchecked(player, trap);
        assert_eq!(
            counted(&mut fixture),
            (2, vec![vec![(2200, 2), (2207, 2)]]),
            "a player's use counts once"
        );

        // Act + Assert — the object using itself on a unit.
        fixture.map().gameobject_self_use(trap, player);
        assert_eq!(
            counted(&mut fixture),
            (3, vec![vec![(2200, 3), (2207, 3)]]),
            "a self-use counts once"
        );

        // Act + Assert — a unit's `ACTIVATE_OBJECT` on it.
        fixture
            .map()
            .use_gameobject_as(player, trap, Instant::now());
        assert_eq!(
            counted(&mut fixture),
            (4, vec![vec![(2200, 4), (2207, 4)]]),
            "an activation counts once"
        );
    }
}
