//! The raid **global reset** scheduler — `DungeonResetScheduler`'s global arm.
//!
//! A 5-man dungeon's copy is private and expires on its own clock. A raid map does not work that
//! way: every copy of Molten Core in the world falls at the **same wall-clock instant**, once a
//! week, and that instant is a property of the *map*, not of any copy. This module owns that
//! instant, the countdown the client is shown as it approaches, and the reset itself.
//!
//! # Why this is not [`super::instance::reset_expired_instances`]
//!
//! That function is upstream's `MapPersistentStateManager::_ResetInstance`, whose reset method is
//! `INSTANCE_RESET_RESPAWN_DELAY`: a per-copy sweep that reaps an *empty* expired copy and defers
//! an occupied one. It never evicts anybody and it never sends a packet, and it is right not to.
//! Everything here belongs to the other half — `_ResetOrWarnAll` on `INSTANCE_RESET_GLOBAL` — which
//! did not exist in this port at all, taking two visible behaviours with it: the
//! `SMSG_RAID_INSTANCE_MESSAGE` warning ladder, and the fourth writer of
//! [`entities::Player::instance_valid`] (`m_InstanceValid`), the one that throws raiders out when
//! their raid resets under them.
//!
//! # The shape of one map's week
//!
//! One event is queued per raid map at a time, and each firing schedules its successor:
//!
//! ```text
//!  T-3600s  Inform1      warn: "scheduled to reset in 1 hour"
//!  T-900s   Inform2      warn: "…in 15 minutes"
//!  T-300s   Inform3      warn: "…in 5 minutes, please exit the zone"
//!  T-60s    InformLast   RESET: evict everyone, delete every copy, roll T forward one period
//! ```
//!
//! The reset lands at **T minus one minute**, not at T, and that minute is the point of it: the
//! eviction is a [`super::homebind`] countdown, which upstream arms at exactly 60 000 ms. A raider
//! standing in Molten Core when the last rung fires sees the countdown and is teleported to their
//! home bind precisely at T. Upstream's own comment on the arm says so: *"this is called one minute
//! before the reset time"*.
//!
//! # Reach
//!
//! Eight maps carry `instance_template.reset_delay > 0`, measured against the live content database
//! and named from `Map.dbc`:
//!
//! | map | name | `reset_delay` | `Map.dbc` instance type |
//! |---|---|---|---|
//! | 229 | Blackrock Spire | 3 days | **1 — a party dungeon, not a raid** |
//! | 249 | Onyxia's Lair | 5 days | 2 |
//! | 309 | Zul'Gurub | 3 days | 2 |
//! | 409 | Molten Core | 7 days | 2 |
//! | 469 | Blackwing Lair | 7 days | 2 |
//! | 509 | Ruins of Ahn'Qiraj | 3 days | 2 |
//! | 531 | Ahn'Qiraj Temple | 7 days | 2 |
//! | 533 | Naxxramas | 7 days | 2 |
//!
//! Nothing else in the content database ever enters this module.
//!
//! **Blackrock Spire is the odd one, and it is upstream's oddity rather than this port's.** The
//! ladder's own guard is `MapEntry::IsDungeon()` — instance type 1 *or* 2 — not `IsRaid()`, so map
//! 229 does get a three-day global reset, warnings and eviction included; only the zone-in notice,
//! whose guard genuinely is `IsRaid()`, stays silent there. Both guards are transcribed as upstream
//! wrote them ([`super::instance::map_is_dungeon`] here, `dbc::Dbc::is_raid` for the notice), so
//! Blackrock Spire behaves in this port exactly as it does in the reference.
//!
//! upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `DungeonResetScheduler`
//! (`LoadResetTimes` :362-503, `ScheduleReset` :505, `Update` :537-589) +
//! `MapPersistentStateManager::_ResetOrWarnAll` (:903-955) + classic/src/game/Maps/Map.cpp
//! `DungeonMap::Reset(INSTANCE_RESET_GLOBAL)` (:1933-1968) / `DungeonMap::SendResetWarnings` (:2017)

use std::collections::{BTreeMap, HashMap};

use db::PgPool;
use shared::ObjectGuid;

use super::{MapHandle, OnlinePlayer, send_raw_to};
use crate::entities;

/// Seconds in a day — upstream's `DAY`, the unit every reset-time computation snaps to.
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// How far ahead of a reset upstream refuses to keep a stored time: a stored instant more than a
/// week out is assumed stale (the content's `reset_delay` shrank, or the row was hand-edited) and is
/// recomputed. upstream: `time_t nextWeek = today + (7 * DAY)` in `LoadResetTimes` (:366).
const STALE_RESET_HORIZON: i64 = 7 * SECONDS_PER_DAY;

/// The most events one tick will drain before giving up and warning.
///
/// Upstream's `Update()` is an unbounded `while` over a queue whose every handler pushes the next
/// event strictly later, so it always terminates. So does this — but a corrupt `reset_delay` of a
/// fraction of the tick interval would make "strictly later" arbitrarily small, and a world-registry
/// thread that never returns takes every map with it. Sixty-four is far past the real worst case
/// (eight maps, each catching up a handful of rungs after a long outage).
const MAX_EVENTS_PER_TICK: usize = 64;

/// One rung of a raid map's reset ladder.
///
/// The `Forced*` half is upstream's `.server resetallraid` ladder — the same four rungs compressed
/// into the last minute. It is modelled here because [`ResetEventType::advance`] and
/// [`ResetEventType::warns`] are transcriptions of upstream's arithmetic over the whole enum, and
/// splitting the enum would make them lies; **no code path in this port reaches the forced rungs**,
/// because `DungeonResetScheduler::ResetAllRaid` has no counterpart here (the GM command that is its
/// only caller is not ported).
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.h:253-264 `ResetEventType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ResetEventType {
    /// One hour out. upstream: `RESET_EVENT_INFORM_1` (1).
    Inform1,
    /// Fifteen minutes out. upstream: `RESET_EVENT_INFORM_2` (2).
    Inform2,
    /// Five minutes out. upstream: `RESET_EVENT_INFORM_3` (3).
    Inform3,
    /// One minute out — **this is the reset**, not a warning. upstream: `RESET_EVENT_INFORM_LAST` (4).
    InformLast,
    /// Forced ladder, one minute out. upstream: `RESET_EVENT_FORCED_INFORM_1` (5).
    ForcedInform1,
    /// Forced ladder, thirty seconds out. upstream: `RESET_EVENT_FORCED_INFORM_2` (6).
    ForcedInform2,
    /// Forced ladder, ten seconds out. upstream: `RESET_EVENT_FORCED_INFORM_3` (7).
    ForcedInform3,
    /// Forced ladder's reset. upstream: `RESET_EVENT_FORCED_INFORM_LAST` (8).
    ForcedInformLast,
}

impl ResetEventType {
    /// How long **before** the reset instant this rung fires, in seconds.
    ///
    /// Read by number from `resetEventTypeDelay[]`, whose index 0 (`RESET_EVENT_NORMAL_DUNGEON`) is
    /// commented "not used" and has no rung here: the per-copy normal-dungeon reset is
    /// [`super::instance::reset_expired_instances`], a DB sweep, not a queue entry.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp:41-44 `resetEventTypeDelay`
    #[must_use]
    pub(crate) const fn delay_secs(self) -> i64 {
        match self {
            Self::Inform1 => 3600,
            Self::Inform2 => 900,
            Self::Inform3 => 300,
            Self::InformLast | Self::ForcedInform1 => 60,
            Self::ForcedInform2 => 30,
            Self::ForcedInform3 => 10,
            Self::ForcedInformLast => 5,
        }
    }

    /// Whether this rung merely *warns*. `false` means it is the reset.
    ///
    /// upstream: `bool warn = event.type != RESET_EVENT_INFORM_LAST && event.type !=
    /// RESET_EVENT_FORCED_INFORM_LAST;` in `DungeonResetScheduler::Update` (:556)
    #[must_use]
    pub(crate) const fn warns(self) -> bool {
        !matches!(self, Self::InformLast | Self::ForcedInformLast)
    }

    /// The next rung down, as upstream's `ResetEventType(type + 1)`.
    ///
    /// Only ever called on a rung that [`warns`](Self::warns), which is why the two crossings this
    /// raw increment implies — `InformLast` into the forced ladder, and `ForcedInformLast` off the
    /// end — are transcribed rather than special-cased: upstream reaches neither, and neither does
    /// this port.
    ///
    /// upstream: `event.type = ResetEventType(event.type + 1);` in `DungeonResetScheduler::Update`
    /// (:561)
    #[must_use]
    pub(crate) const fn advance(self) -> Option<Self> {
        match self {
            Self::Inform1 => Some(Self::Inform2),
            Self::Inform2 => Some(Self::Inform3),
            Self::Inform3 => Some(Self::InformLast),
            Self::InformLast => Some(Self::ForcedInform1),
            Self::ForcedInform1 => Some(Self::ForcedInform2),
            Self::ForcedInform2 => Some(Self::ForcedInform3),
            Self::ForcedInform3 => Some(Self::ForcedInformLast),
            Self::ForcedInformLast => None,
        }
    }
}

/// Which rung a reset at `reset_time` should be armed on, given the clock reads `now`.
///
/// The first rung whose lead time still lies in the future wins; if none does — the reset is already
/// less than a minute away, or has passed — it is [`ResetEventType::InformLast`], the reset itself.
/// The forced rungs are unreachable from here by construction, exactly as upstream's loop bound
/// (`type < RESET_EVENT_INFORM_LAST`) makes them.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `LoadResetTimes` (:496-499) and
/// `Update` (:578-582) — the same three lines, written twice
#[must_use]
pub(crate) fn ladder_rung_for(reset_time: i64, now: i64) -> ResetEventType {
    for rung in [
        ResetEventType::Inform1,
        ResetEventType::Inform2,
        ResetEventType::Inform3,
    ] {
        if reset_time > now + rung.delay_secs() {
            return rung;
        }
    }
    ResetEventType::InformLast
}

/// What startup decides about one raid map's stored global reset instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResetTimePlan {
    /// The instant the map resets at.
    pub(crate) at: i64,
    /// Whether it differs from what the database holds and must be written back.
    pub(crate) persist: bool,
}

/// Decides a raid map's global reset instant at startup, from whatever the database holds.
///
/// Three of upstream's arms, in upstream's order, over one map:
///
/// 1. **Re-hour.** A stored instant is first snapped back onto the configured reset hour
///    (`(old / DAY) * DAY + diff`), so moving `Instance.ResetTimeHour` moves every lockout. Note
///    this keeps the *day* and replaces the *time of day* — it does not add a period.
/// 2. **Initialize.** A map with no row at all takes `today + period + diff`: the first reset is one
///    whole period from the start of today.
/// 3. **Roll forward.** An instant that has already passed, or that sits more than a week out (a
///    `reset_delay` that shrank under it, or a hand-edited row), is recomputed onto the next
///    period boundary at or after today: `t = (t / DAY) * DAY; t += ((today - t) / period + 1) *
///    period + diff`. The integer division truncates toward zero in both languages, so a `t` in the
///    future rolls *backwards* toward today exactly as it does upstream.
///
/// `period_days` of zero cannot reach here — the caller only offers raid templates — but is answered
/// with the untouched stored value rather than a division by zero.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `DungeonResetScheduler::LoadResetTimes`
/// (:446-491)
#[must_use]
pub(crate) fn plan_reset_time(
    stored: Option<i64>,
    now: i64,
    period_days: u64,
    reset_hour: u32,
) -> ResetTimePlan {
    let diff = i64::from(reset_hour) * 60 * 60;
    let today = (now / SECONDS_PER_DAY) * SECONDS_PER_DAY;
    let period = i64::try_from(period_days).unwrap_or(0) * SECONDS_PER_DAY;
    if period <= 0 {
        return ResetTimePlan {
            at: stored.unwrap_or(now),
            persist: false,
        };
    }

    // (1) the config hour moved under a stored row; (2) no row yet.
    let (mut at, mut persist) = match stored {
        Some(stored) => {
            let rehoured = (stored / SECONDS_PER_DAY) * SECONDS_PER_DAY + diff;
            (rehoured, rehoured != stored)
        }
        None => (today + period + diff, true),
    };

    // (3) expired, or implausibly far out.
    if at < now || at > today + STALE_RESET_HORIZON {
        let day_start = (at / SECONDS_PER_DAY) * SECONDS_PER_DAY;
        at = day_start + ((today - day_start) / period + 1) * period + diff;
        persist = true;
    }
    ResetTimePlan { at, persist }
}

/// One queued rung: when it fires, and which rung it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScheduledReset {
    due: i64,
    rung: ResetEventType,
}

/// The live raid global-reset state: every raid map's reset instant, and the one rung each has
/// pending.
///
/// Upstream's queue is a `multimap<time_t, DungeonResetEvent>` shared with the normal-dungeon
/// events, and its `ScheduleReset(false, …)` cancellation exists solely to pull a normal dungeon's
/// entry back out when players re-enter it. Neither applies here: this port sweeps normal dungeons
/// from the database instead of queueing them, and a global rung is never cancelled — it always
/// fires and always schedules its successor. So the queue is keyed by **map**, which makes
/// upstream's actual invariant ("one pending global event per map") structural rather than
/// incidental, and makes a duplicate entry unrepresentable.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.h:284-315 `DungeonResetScheduler`
#[derive(Debug, Default)]
pub(crate) struct RaidResetScheduler {
    /// upstream: `m_resetTimeByMapId`.
    reset_time_by_map: BTreeMap<u32, i64>,
    /// upstream: `m_resetTimeQueue`, restricted to the global events.
    queue: BTreeMap<u32, ScheduledReset>,
}

impl RaidResetScheduler {
    /// A raid map's global reset instant, or `None` for a map with no global reset (every
    /// non-raid map, and a raid map whose template vanished). upstream: `GetResetTimeFor`, whose
    /// vector answers `0` for the same cases.
    #[must_use]
    pub(crate) fn reset_time_for(&self, map: u32) -> Option<i64> {
        self.reset_time_by_map.get(&map).copied()
    }

    /// upstream: `SetResetTimeFor`.
    pub(crate) fn set_reset_time_for(&mut self, map: u32, at: i64) {
        self.reset_time_by_map.insert(map, at);
    }

    /// Arms `map`'s next rung. upstream: `ScheduleReset(true, time, event)`.
    pub(crate) fn schedule(&mut self, map: u32, due: i64, rung: ResetEventType) {
        self.queue.insert(map, ScheduledReset { due, rung });
    }

    /// Takes the earliest rung that has come due, or `None`.
    ///
    /// The comparison is upstream's strict `<`, not `<=`: a rung scheduled for exactly the current
    /// second waits for the next tick. Ties between maps break on the map id, which upstream leaves
    /// to `multimap` insertion order — the two orders differ, and cannot be observed differently,
    /// because the rungs of two maps touch disjoint players, copies and rows.
    ///
    /// upstream: `while (!m_resetTimeQueue.empty() && m_resetTimeQueue.begin()->first < now)` in
    /// `DungeonResetScheduler::Update` (:539)
    fn pop_due(&mut self, now: i64) -> Option<(u32, ResetEventType)> {
        let (&map, entry) = self
            .queue
            .iter()
            .filter(|(_, entry)| entry.due < now)
            .min_by_key(|&(&map, entry)| (entry.due, map))?;
        let rung = entry.rung;
        self.queue.remove(&map);
        Some((map, rung))
    }

    /// Every map with a pending rung, and when it fires — for the `.instance stats`-style readouts
    /// and the tests. Ordered by map id.
    #[cfg(test)]
    fn pending(&self) -> Vec<(u32, i64, ResetEventType)> {
        self.queue
            .iter()
            .map(|(&map, entry)| (map, entry.due, entry.rung))
            .collect()
    }
}

/// Loads every raid map's global reset instant and arms its next rung — `LoadResetTimes`' raid arm.
///
/// Two passes, as upstream has them:
///
/// * stored rows for a map that is no longer a dungeon, or that has lost its `instance_template`
///   row, are **deleted** — upstream logs the same case as an error and deletes it;
/// * every template with `reset_delay > 0` on a dungeon map is planned by [`plan_reset_time`],
///   written back when it moved, and armed on the rung [`ladder_rung_for`] picks.
///
/// A map whose reset instant cannot be persisted is still scheduled in memory: losing the write
/// costs the lockout its stability across the next restart, which is strictly better than a raid map
/// with no reset at all.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `DungeonResetScheduler::LoadResetTimes` (:428-502)
pub(crate) async fn load_raid_reset_schedule(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    templates: &HashMap<u32, entities::InstanceTemplate>,
    now: i64,
    reset_hour: u32,
) -> RaidResetScheduler {
    let mut scheduler = RaidResetScheduler::default();
    let stored = entities::load_raid_reset_times(pool)
        .await
        .unwrap_or_else(|err| {
            tracing::error!(
                ?err,
                "could not load the raid global reset times; recomputing them"
            );
            HashMap::new()
        });

    // Upstream's validation pass over the stored rows.
    for &map in stored.keys() {
        let raid_template = templates.get(&map).is_some_and(|t| t.reset_delay > 0);
        if super::instance::map_is_dungeon(dbc, map) && raid_template {
            continue;
        }
        tracing::error!(
            map,
            "instance_reset holds a map that is not a resettable raid; dropping it"
        );
        if let Err(err) = entities::forget_raid_reset_time(pool, map).await {
            tracing::error!(?err, map, "could not drop the stale global reset row");
        }
    }

    for (&map, template) in templates {
        // "only raid maps have a global reset time" — and only on a map the client knows as a
        // dungeon. upstream: the `!temp->reset_delay` / `!mapEntry->IsDungeon()` continues (:468-473).
        if template.reset_delay == 0 || !super::instance::map_is_dungeon(dbc, map) {
            continue;
        }
        let plan = plan_reset_time(
            stored.get(&map).copied(),
            now,
            template.reset_delay,
            reset_hour,
        );
        if plan.persist
            && let Err(err) = entities::save_raid_reset_time(pool, map, plan.at).await
        {
            tracing::error!(
                ?err,
                map,
                at = plan.at,
                "could not persist a raid global reset time"
            );
        }
        scheduler.set_reset_time_for(map, plan.at);
        let rung = ladder_rung_for(plan.at, now);
        scheduler.schedule(map, plan.at - rung.delay_secs(), rung);
        tracing::info!(
            map,
            reset_unix = plan.at,
            ?rung,
            "armed a raid map's global reset"
        );
    }
    scheduler
}

/// Drives every rung that has come due — `DungeonResetScheduler::Update`, global arm only.
///
/// Each firing either warns (and arms the next rung against the *same* reset instant) or resets (and
/// rolls the instant forward one period, re-arming from the top of the ladder). Both are upstream's,
/// in upstream's order.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `DungeonResetScheduler::Update`
/// (:537-589)
pub(crate) async fn tick_raid_resets(
    pool: &PgPool,
    scheduler: &mut RaidResetScheduler,
    maps: &HashMap<(u32, u32), MapHandle>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    templates: &HashMap<u32, entities::InstanceTemplate>,
    now: i64,
    reset_hour: u32,
) {
    // Bounded rather than `while let`: every handler below schedules its successor strictly later,
    // so this always drains — but "strictly later" is only as large as the content's `reset_delay`,
    // and a world-registry task that never returns takes every map down with it.
    for _ in 0..MAX_EVENTS_PER_TICK {
        let Some((map, rung)) = scheduler.pop_due(now) else {
            return;
        };
        // Upstream reads the vector unconditionally; a map queued without a reset instant is a
        // contradiction this port drops rather than resetting against a zero.
        let Some(reset_time) = scheduler.reset_time_for(map) else {
            tracing::error!(
                map,
                ?rung,
                "a raid reset rung fired for a map with no reset time"
            );
            continue;
        };
        // `uint32 timeLeft = uint32(std::max(int32(resetTime - now), 0));`
        let time_left = u32::try_from((reset_time - now).max(0)).unwrap_or(u32::MAX);

        if rung.warns() {
            send_reset_warnings(online, map, time_left);
            if let Some(next) = rung.advance() {
                scheduler.schedule(map, reset_time - next.delay_secs(), next);
            }
            continue;
        }

        // `_ResetOrWarnAll(mapid, warn = false, timeLeft)`: the reset. Upstream refuses it outright
        // when the template is gone, and then `Update` hits `MANGOS_ASSERT(instanceTemplate)` on the
        // very next line — an abort. Here the map simply leaves the ladder: its copies keep their
        // binds, which is recoverable, where taking the world registry down is not.
        let Some(period_days) = templates
            .get(&map)
            .map(|template| template.reset_delay)
            .filter(|&delay| delay != 0)
        else {
            tracing::error!(
                map,
                "no instance template or reset delay for a raid map whose global reset came due"
            );
            continue;
        };

        global_reset_map(pool, maps, online, map).await;

        // Upstream computes this twice with the same inputs — once in `_ResetOrWarnAll` from
        // `now + timeLeft`, once in `Update` from `resetTime` — and `now + timeLeft` IS `resetTime`
        // whenever the reset has not already passed, which the ladder guarantees. Once here.
        let next_reset = entities::next_raid_reset(reset_time, period_days, reset_hour);
        scheduler.set_reset_time_for(map, next_reset);
        if let Err(err) = entities::save_raid_reset_time(pool, map, next_reset).await {
            tracing::error!(
                ?err,
                map,
                next_reset,
                "could not persist the next raid global reset"
            );
        }
        let next_rung = ladder_rung_for(next_reset, now);
        scheduler.schedule(map, next_reset - next_rung.delay_secs(), next_rung);
        tracing::info!(map, next_reset, ?next_rung, "raid map globally reset");
    }
    tracing::warn!(
        now,
        cap = MAX_EVENTS_PER_TICK,
        "raid reset ladder did not settle within one tick's event cap; deferring the rest"
    );
}

/// Tells everyone standing in any copy of `map` how long its global reset has left.
///
/// The audience is players *inside* the map, not players bound to it: upstream walks each loaded
/// copy's player list, and the occupancy directory is this port's version of exactly that list.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `MapPersistantStateWarnWorker` →
/// classic/src/game/Maps/Map.cpp `DungeonMap::SendResetWarnings` (:2017) →
/// classic/src/game/Entities/Player.cpp `Player::SendInstanceResetWarning` (:18215)
fn send_reset_warnings(online: &HashMap<ObjectGuid, OnlinePlayer>, map: u32, time_left_secs: u32) {
    let kind = wire::raid_reset::raid_instance_message_type(time_left_secs);
    let occupants: Vec<ObjectGuid> = online
        .iter()
        .filter(|(_, entry)| entry.map_id == map)
        .map(|(&guid, _)| guid)
        .collect();
    if occupants.is_empty() {
        return;
    }
    tracing::info!(
        map,
        time_left_secs,
        warned = occupants.len(),
        "warning raiders of a global reset"
    );
    for guid in occupants {
        let (opcode, body) =
            wire::server::instance::raid_instance_message(kind, map, time_left_secs);
        send_raw_to(online, guid, opcode, body);
    }
}

/// Globally resets every copy of one raid map: throws its occupants out, then deletes every copy and
/// every bind to them.
///
/// The two halves are upstream's `MapPersistantStateResetWorker` and the `DELETE`s that follow it,
/// and the order matters — the eviction is dispatched to the live map tasks *before* the rows go, so
/// a player mid-teleport is never looking at a copy whose row has already vanished.
///
/// The map handles are deliberately **not** dropped here. Upstream sets `m_unloadWhenEmpty` and lets
/// the copy unload once its last player has gone; dropping a handle while players are still inside
/// would take the map task down with the eviction teleports still queued on its own channel. The
/// existing empty-copy unload path retires them a moment later, which is the same event.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::_ResetOrWarnAll` (:918-948), the `warn == false` arm
async fn global_reset_map(
    pool: &PgPool,
    maps: &HashMap<(u32, u32), MapHandle>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    map: u32,
) {
    let occupied = online.values().filter(|entry| entry.map_id == map).count();
    for handle in maps
        .iter()
        .filter(|((live_map, _), _)| *live_map == map)
        .map(|(_, handle)| handle)
    {
        handle.global_instance_reset();
    }
    match entities::delete_instances_for_map(pool, map).await {
        Ok(copies) => tracing::info!(
            map,
            copies,
            occupied,
            "global raid reset: evicted the occupants and destroyed every saved copy"
        ),
        Err(err) => tracing::error!(?err, map, "could not destroy a raid map's saved copies"),
    }
}

#[cfg(test)]
mod tests {
    /// The shipped `Instance.ResetTimeHour`, so these tests read as they did before it became
    /// configurable.
    const RESET_HOUR_CONFIG: u32 = 4;

    use super::*;

    use crate::world::Outgoing;

    /// Molten Core: a seven-day lockout, the longest in 1.12 content.
    const MOLTEN_CORE: u32 = 409;
    /// Zul'Gurub: a three-day lockout, so the two periods can be told apart.
    const ZUL_GURUB: u32 = 309;
    /// A Thursday 00:00:00 UTC, so `today` is exact and the arithmetic is readable.
    const THURSDAY_MIDNIGHT: i64 = 1_752_192_000;
    /// The configured reset hour, in seconds — `Instance.ResetTimeHour` (4) as an offset.
    const RESET_HOUR: i64 = 4 * 60 * 60;

    /// A map with no stored row starts one whole period from the *start of today*, snapped to the
    /// reset hour — not one period from `now`. A raid reset is a wall-clock appointment, and the
    /// hour the server happened to boot must not leak into it.
    ///
    /// The subject is **Zul'Gurub's three days, not Molten Core's seven, and that is load-bearing**.
    /// `today + 7 days + 4h` lands past the one-week staleness horizon that the roll-forward arm
    /// tests against, so for a seven-day map the initialization is immediately re-normalized onto the
    /// period grid — which lands on the same instant, and would therefore *mask* an initialization
    /// computed from `now` instead of from `today`. A shorter period skips the roll entirely, so the
    /// initialized value is the answer and the two differ. (Upstream shows the same convergence as an
    /// `INSERT` immediately followed by an `UPDATE` writing the identical value.)
    #[test]
    fn a_map_with_no_stored_reset_starts_one_period_from_today() {
        // Arrange: booted at 10:37 on the Thursday.
        let now = THURSDAY_MIDNIGHT + 10 * 3600 + 37 * 60;

        // Act: a three-day map, whose first reset is inside the staleness horizon.
        let plan = plan_reset_time(None, now, 3, RESET_HOUR_CONFIG);

        // Assert: Sunday 04:00 — three whole days from the start of TODAY, with the 10:37 boot time
        // discarded — and it must be written down.
        assert_eq!(
            plan,
            ResetTimePlan {
                at: THURSDAY_MIDNIGHT + 3 * SECONDS_PER_DAY + RESET_HOUR,
                persist: true,
            }
        );

        // Assert: a seven-day map converges on the grid point either way, which is why it cannot
        // stand in for the case above.
        assert_eq!(
            plan_reset_time(None, now, 7, RESET_HOUR_CONFIG),
            ResetTimePlan {
                at: THURSDAY_MIDNIGHT + 7 * SECONDS_PER_DAY + RESET_HOUR,
                persist: true,
            }
        );
    }

    /// A stored instant that is still ahead and on the configured hour is left exactly alone — and,
    /// crucially, is NOT rewritten. This is the every-restart case: a lockout survives a restart
    /// unchanged, which is the entire reason the row is persisted.
    #[test]
    fn a_live_stored_reset_survives_a_restart_untouched() {
        // Arrange: three days into a seven-day Molten Core lockout.
        let stored = THURSDAY_MIDNIGHT + 7 * SECONDS_PER_DAY + RESET_HOUR;
        let now = THURSDAY_MIDNIGHT + 3 * SECONDS_PER_DAY + 9 * 3600;

        // Act.
        let plan = plan_reset_time(Some(stored), now, 7, RESET_HOUR_CONFIG);

        // Assert.
        assert_eq!(
            plan,
            ResetTimePlan {
                at: stored,
                persist: false
            }
        );
    }

    /// Moving `Instance.ResetTimeHour` moves an existing lockout to the new hour of the SAME day —
    /// it does not push it out a period. The stored row is rewritten so the move sticks.
    #[test]
    fn a_stored_reset_snaps_onto_the_configured_hour() {
        // Arrange: a row written when the reset hour was 23:00, a week out.
        let day = THURSDAY_MIDNIGHT + 5 * SECONDS_PER_DAY;
        let stored = day + 23 * 3600;
        let now = THURSDAY_MIDNIGHT + 3600;

        // Act.
        let plan = plan_reset_time(Some(stored), now, 7, RESET_HOUR_CONFIG);

        // Assert: same day, 04:00, and persisted.
        assert_eq!(
            plan,
            ResetTimePlan {
                at: day + RESET_HOUR,
                persist: true
            }
        );
    }

    /// A lockout the server slept through rolls forward onto the next period boundary at or after
    /// today — not to "now plus a period", which would let a long outage silently re-phase every
    /// raid on the realm.
    #[test]
    fn an_expired_reset_rolls_forward_onto_the_period_grid() {
        // Arrange: a reset that was due last Thursday; the server has been down eleven days, so
        // "now" is the Monday after.
        let stored = THURSDAY_MIDNIGHT + RESET_HOUR;
        let now = THURSDAY_MIDNIGHT + 11 * SECONDS_PER_DAY + 6 * 3600;

        // Act: a three-day period, so the grid is Thursday, Sunday, Wednesday, Saturday…
        let plan = plan_reset_time(Some(stored), now, 3, RESET_HOUR_CONFIG);

        // Assert: the first grid point strictly past the start of today (day 11) is day 12.
        assert_eq!(
            plan,
            ResetTimePlan {
                at: THURSDAY_MIDNIGHT + 12 * SECONDS_PER_DAY + RESET_HOUR,
                persist: true,
            }
        );
    }

    /// A row from the future — a `reset_delay` that shrank under it, or a hand-edited value — is
    /// pulled *back* onto the grid rather than honoured. The truncating division is what makes the
    /// backwards case work, and it is why this is transcribed rather than rewritten as a `while`.
    #[test]
    fn a_reset_further_out_than_a_week_is_pulled_back() {
        // Arrange: a row pointing a month out.
        let stored = THURSDAY_MIDNIGHT + 30 * SECONDS_PER_DAY + RESET_HOUR;
        let now = THURSDAY_MIDNIGHT + 3600;

        // Act.
        let plan = plan_reset_time(Some(stored), now, 7, RESET_HOUR_CONFIG);

        // Assert: the truncating division steps day 30 back by three whole periods, to day 9.
        // (`(0 - 30) / 7` truncates toward zero to -4, so the step is `(-4 + 1) * 7 = -21` days.)
        // Upstream makes exactly one pass, so the answer is allowed to remain beyond the one-week
        // horizon that triggered it; a rounder number here would be this port inventing a loop.
        assert_eq!(
            plan,
            ResetTimePlan {
                at: THURSDAY_MIDNIGHT + 9 * SECONDS_PER_DAY + RESET_HOUR,
                persist: true,
            }
        );
        assert!(plan.at > now, "the rolled reset must still be ahead of now");
    }

    /// The ladder's four rungs, each picked at the moment upstream picks it. These are the numbers
    /// the client's countdown is built from.
    #[test]
    fn the_ladder_rung_follows_the_time_remaining() {
        // Arrange.
        let reset = THURSDAY_MIDNIGHT + RESET_HOUR;

        // Act / Assert: more than an hour out arms the one-hour warning…
        assert_eq!(
            ladder_rung_for(reset, reset - 7200),
            ResetEventType::Inform1
        );
        // …exactly an hour out has already passed it (the test is a strict `>`)…
        assert_eq!(
            ladder_rung_for(reset, reset - 3600),
            ResetEventType::Inform2
        );
        assert_eq!(
            ladder_rung_for(reset, reset - 1800),
            ResetEventType::Inform2
        );
        assert_eq!(ladder_rung_for(reset, reset - 900), ResetEventType::Inform3);
        assert_eq!(ladder_rung_for(reset, reset - 400), ResetEventType::Inform3);
        // …and inside five minutes there is nothing left but the reset itself.
        assert_eq!(
            ladder_rung_for(reset, reset - 300),
            ResetEventType::InformLast
        );
        assert_eq!(ladder_rung_for(reset, reset), ResetEventType::InformLast);
    }

    /// The rung table and the two predicates over it. `InformLast` is the reset, not a warning —
    /// mixing that up would either silence the last minute or reset a raid an hour early.
    #[test]
    fn only_the_last_rung_of_each_ladder_resets() {
        // Arrange / Act / Assert: the delays, read off `resetEventTypeDelay`.
        assert_eq!(ResetEventType::Inform1.delay_secs(), 3600);
        assert_eq!(ResetEventType::Inform2.delay_secs(), 900);
        assert_eq!(ResetEventType::Inform3.delay_secs(), 300);
        assert_eq!(ResetEventType::InformLast.delay_secs(), 60);
        assert_eq!(ResetEventType::ForcedInform1.delay_secs(), 60);
        assert_eq!(ResetEventType::ForcedInform2.delay_secs(), 30);
        assert_eq!(ResetEventType::ForcedInform3.delay_secs(), 10);
        assert_eq!(ResetEventType::ForcedInformLast.delay_secs(), 5);

        // The two that reset, and only those two.
        for rung in [
            ResetEventType::Inform1,
            ResetEventType::Inform2,
            ResetEventType::Inform3,
            ResetEventType::ForcedInform1,
            ResetEventType::ForcedInform2,
            ResetEventType::ForcedInform3,
        ] {
            assert!(rung.warns(), "{rung:?} must only warn");
        }
        assert!(!ResetEventType::InformLast.warns());
        assert!(!ResetEventType::ForcedInformLast.warns());

        // The successor chain.
        assert_eq!(
            ResetEventType::Inform1.advance(),
            Some(ResetEventType::Inform2)
        );
        assert_eq!(
            ResetEventType::Inform3.advance(),
            Some(ResetEventType::InformLast)
        );
        assert_eq!(ResetEventType::ForcedInformLast.advance(), None);
    }

    /// One map's whole week, driven rung by rung through the queue: four firings, the last of which
    /// is the reset, and then the ladder re-arms against the next week's instant.
    ///
    /// This is the shape the packet ladder and the eviction both hang off, so it is pinned as a
    /// sequence rather than as four independent facts.
    #[test]
    fn a_raid_map_walks_its_ladder_and_re_arms_for_the_next_period() {
        // Arrange: Molten Core resetting next Thursday 04:00, armed a day ahead.
        let reset = THURSDAY_MIDNIGHT + 7 * SECONDS_PER_DAY + RESET_HOUR;
        let mut scheduler = RaidResetScheduler::default();
        scheduler.set_reset_time_for(MOLTEN_CORE, reset);
        let first = ladder_rung_for(reset, reset - SECONDS_PER_DAY);
        scheduler.schedule(MOLTEN_CORE, reset - first.delay_secs(), first);

        // Assert: a day out, the pending rung is the one-hour warning, due at T-3600.
        assert_eq!(
            scheduler.pending(),
            vec![(MOLTEN_CORE, reset - 3600, ResetEventType::Inform1)]
        );
        // Nothing is due yet, and "exactly due" is still not due.
        assert_eq!(scheduler.pop_due(reset - 3600), None);

        // Act / Assert: walk the three warnings, each arming the next against the SAME instant.
        for (rung, next_delay) in [
            (ResetEventType::Inform1, 900),
            (ResetEventType::Inform2, 300),
            (ResetEventType::Inform3, 60),
        ] {
            let now = reset - rung.delay_secs() + 1;
            assert_eq!(scheduler.pop_due(now), Some((MOLTEN_CORE, rung)));
            assert!(rung.warns(), "{rung:?} must not reset the map");
            let next = rung.advance().expect("a warning rung has a successor");
            scheduler.schedule(MOLTEN_CORE, reset - next.delay_secs(), next);
            assert_eq!(
                scheduler.pending(),
                vec![(MOLTEN_CORE, reset - next_delay, next)]
            );
        }

        // Act: the last rung, one minute out — this one resets.
        let now = reset - 59;
        assert_eq!(
            scheduler.pop_due(now),
            Some((MOLTEN_CORE, ResetEventType::InformLast))
        );
        assert!(!ResetEventType::InformLast.warns());

        // Act: roll forward exactly as `tick_raid_resets` does.
        let next_reset = entities::next_raid_reset(reset, 7, RESET_HOUR_CONFIG);
        scheduler.set_reset_time_for(MOLTEN_CORE, next_reset);
        let rung = ladder_rung_for(next_reset, now);
        scheduler.schedule(MOLTEN_CORE, next_reset - rung.delay_secs(), rung);

        // Assert: exactly one period later, back at the top of the ladder.
        assert_eq!(next_reset, reset + 7 * SECONDS_PER_DAY);
        assert_eq!(
            scheduler.pending(),
            vec![(MOLTEN_CORE, next_reset - 3600, ResetEventType::Inform1)]
        );
    }

    /// Two maps hold two independent ladders, and the earliest due rung comes out first. A shared
    /// queue that let one map's reset consume another's rung would reset the wrong raid.
    #[test]
    fn each_map_holds_its_own_rung() {
        // Arrange: Zul'Gurub due in five minutes, Molten Core due in an hour.
        let mut scheduler = RaidResetScheduler::default();
        let now = THURSDAY_MIDNIGHT;
        scheduler.schedule(MOLTEN_CORE, now + 3600, ResetEventType::Inform1);
        scheduler.schedule(ZUL_GURUB, now + 300, ResetEventType::Inform3);

        // Act / Assert: neither is due yet.
        assert_eq!(scheduler.pop_due(now), None);
        // Zul'Gurub comes due first and comes out alone.
        assert_eq!(
            scheduler.pop_due(now + 301),
            Some((ZUL_GURUB, ResetEventType::Inform3))
        );
        assert_eq!(
            scheduler.pending(),
            vec![(MOLTEN_CORE, now + 3600, ResetEventType::Inform1)]
        );
        // And re-scheduling the same map replaces its rung rather than adding a second.
        scheduler.schedule(MOLTEN_CORE, now + 60, ResetEventType::InformLast);
        assert_eq!(
            scheduler.pending(),
            vec![(MOLTEN_CORE, now + 60, ResetEventType::InformLast)]
        );
    }

    /// An occupancy-directory entry that is nothing but a session and a location — everything the
    /// warning audience is decided on, and nothing else.
    fn occupant(
        session: crate::session_channel::SessionSender,
        map_id: u32,
        instance_id: u32,
    ) -> OnlinePlayer {
        OnlinePlayer {
            name: "Raider".to_owned(),
            alliance: true,
            session,
            away: None,
            gm_level: 0,
            gm_mode: false,
            taxi_cheat: false,
            gm_invisible: false,
            unkillable: false,
            auction_access_mode: 0,
            recall_point: None,
            gm_chat: false,
            accept_whispers: true,
            accept_tickets: false,
            whisper_restriction: false,
            party_stats: crate::groups::PartyStats::default(),
            race: 1,
            class: 1,
            lfg_talent_tab: 0,
            account_id: 1,
            friends: Vec::new(),
            ignores: Vec::new(),
            map_id,
            instance_id,
            is_bot: false,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        }
    }

    /// PIN: the reset warning goes to the people **standing in the map**, on the wire, and to nobody
    /// else — not to a raider who is bound to Molten Core but shopping in Ironforge, and not to
    /// someone in a different raid entirely.
    ///
    /// Every copy of the map is one audience: two parties in two separate instances of Molten Core
    /// share one reset, so they share one warning. That is the difference between a *global* reset
    /// and the per-copy sweep, expressed as who gets the packet.
    #[test]
    fn the_reset_warning_reaches_every_copy_of_the_map_and_nothing_else() {
        // Arrange: two raiders in two different copies of Molten Core, one in Zul'Gurub, and one
        // standing on a continent.
        let (in_copy_tx, mut in_copy_rx) = crate::session_channel::session_channel(0, "client");
        let (other_copy_tx, mut other_copy_rx) =
            crate::session_channel::session_channel(1, "client");
        let (other_raid_tx, mut other_raid_rx) =
            crate::session_channel::session_channel(2, "client");
        let (outside_tx, mut outside_rx) = crate::session_channel::session_channel(3, "client");
        let guid = |counter| ObjectGuid::from_high_counter(shared::HighGuid::Player, counter);
        let online: HashMap<ObjectGuid, OnlinePlayer> = HashMap::from([
            (guid(1), occupant(in_copy_tx, MOLTEN_CORE, 7)),
            (guid(2), occupant(other_copy_tx, MOLTEN_CORE, 9)),
            (guid(3), occupant(other_raid_tx, ZUL_GURUB, 11)),
            (guid(4), occupant(outside_tx, 0, 0)),
        ]);

        // Act: the fifteen-minute rung fires for Molten Core.
        send_reset_warnings(&online, MOLTEN_CORE, 900);

        // Assert: both Molten Core copies got the same frame — `WARNING_MIN`, map 409, 900 seconds.
        let expected = vec![
            0x02, 0, 0, 0, // RAID_INSTANCE_WARNING_MIN
            0x99, 0x01, 0, 0, // map 409
            0x84, 0x03, 0, 0, // 900 seconds
        ];
        for received in [&mut in_copy_rx, &mut other_copy_rx] {
            match received.try_recv() {
                Ok(Outgoing::Packet { opcode, body }) => {
                    assert_eq!(opcode, wire::opcodes::SMSG_RAID_INSTANCE_MESSAGE);
                    assert_eq!(body, expected);
                }
                other => panic!("an occupant of the resetting map must be warned, got {other:?}"),
            }
        }

        // Assert: and nobody else heard a thing.
        assert!(
            other_raid_rx.try_recv().is_err(),
            "a raider in a DIFFERENT raid must not be warned about this one"
        );
        assert!(
            outside_rx.try_recv().is_err(),
            "a player outside the map must not be warned, however they are bound"
        );
    }

    /// The rung the client is shown follows the seconds left, so the four rungs of one map's ladder
    /// produce four different sentences. Driven through the real sender rather than through the wire
    /// helper, because picking the type at the wrong layer is exactly the mistake this catches.
    #[test]
    fn each_rung_of_the_ladder_sends_its_own_notice_type() {
        // Arrange.
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let mut seen = Vec::new();

        // Act: the four lead times the ladder actually fires on, each a second past its rung.
        for time_left in [3599_u32, 899, 299, 59] {
            let (tx, mut rx) = crate::session_channel::session_channel(0, "client");
            let online = HashMap::from([(guid, occupant(tx, MOLTEN_CORE, 7))]);
            send_reset_warnings(&online, MOLTEN_CORE, time_left);
            match rx.try_recv() {
                Ok(Outgoing::Packet { body, .. }) => seen.push(body.first().copied().unwrap_or(0)),
                other => panic!("expected a notice, got {other:?}"),
            }
        }

        // Assert: hours, minutes, minutes-soon, minutes-soon — never the welcome, which the ladder
        // cannot reach because its first rung already fires under the hour.
        assert_eq!(seen, vec![1, 2, 3, 3]);
        assert!(
            !seen.contains(&4),
            "RAID_INSTANCE_WELCOME belongs to the zone-in notice, not to the ladder"
        );
    }

    /// A rung that fires over an empty map sends nothing at all — no packet, and no audience walk.
    #[test]
    fn a_warning_over_an_empty_map_sends_nothing() {
        // Arrange: one player, standing somewhere else entirely.
        let (tx, mut rx) = crate::session_channel::session_channel(0, "client");
        let online = HashMap::from([(
            ObjectGuid::from_high_counter(shared::HighGuid::Player, 1),
            occupant(tx, ZUL_GURUB, 3),
        )]);

        // Act.
        send_reset_warnings(&online, MOLTEN_CORE, 300);

        // Assert.
        assert!(rx.try_recv().is_err());
    }
}
