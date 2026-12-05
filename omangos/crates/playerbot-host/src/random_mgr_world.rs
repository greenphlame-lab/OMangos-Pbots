//! The native [`RandomMgrWorld`] — the host side of the random-bot population
//! manager (Phase G).
//!
//! [`random_mgr::host::install`](playerbot::random_mgr::host::install) is given
//! one of these on the bot-manager thread; the ported population loop
//! ([`random_mgr::update_loop::tick`](playerbot::random_mgr)) drives every world
//! interaction through it. Responsibilities:
//!
//! * **Event KV** — delegated to [`EventStore`] (`ai_playerbot_random_bots`).
//! * **Roster** — the online-bot list and per-bot level, read through the
//!   [`WorldHandle`] / characters DB.
//! * **Per-bot dispatch** — `Randomize`/`Refresh`/`Revive`/`Teleport`/`logout`,
//!   routed to the bot's live map task via [`WorldHandle::dispatch_bot`] /
//!   [`WorldHandle::logout`] (the G2b bridge). The `Randomize` family reproduces
//!   `RandomPlayerbotMgr`'s orchestration (full reroll vs. in-place upgrade).
//! * **Globals** — RNG, an in-process millisecond clock, the configured max
//!   level, and a measured DB round-trip.
//!
//! The optional manager *features* whose data sources are not wired yet (BG-fill,
//! AH mirror, LFG) return empty, leaving those refinements inert — faithful to "no
//! data available", the same way LFG is empty on classic. (Real-player level sync
//! and both the level-bucketed and RPG-hub random teleport caches are wired — see
//! `query_real_player_levels`, `dispatch_random_teleport_for_level`, and
//! `dispatch_random_teleport_for_rpg`.) The core population loop
//! (log bots in, they self-randomise via the in-map factory, re-roll/refresh/
//! log out over time) runs fully without them. Wiring those sources is a G-tail.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use playerbot_world::{
    AhListingRow, AhMirrorRow, AhbotBid, AhbotMail, AhbotPost, BgQueueEntry, BotStatsSnapshotRow,
    EventRow, LfgQueueEntry, NamedLocationRow, RandomMgrWorld, RealPlayerLevel, TeleportRow,
    WorldDiffSample,
};

/// Current unix time in seconds, for AHbot mail/auction timestamps.
fn now_unix() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
use rand::Rng;
use shared::{HighGuid, ObjectGuid};
use sqlx::PgPool;
use world_core::WorldHandle;
use world_core::bot_host::BotDispatchOp;

use crate::event_store::EventStore;

/// How many candidate destinations to draw per random teleport so a few can be
/// skipped for landing in the enemy faction's starting/capital zone before we
/// give up and take whatever the pool offers. upstream draws a single row.
const TELEPORT_DRAW_BATCH: i64 = 16;

/// Radius (yards) around a real human within which a relocation destination is refused — a bot must
/// never blink into a player's view. Mirrors world-core's `HUMAN_RENDER_KEEPOUT` (the ~141yd 3-cell
/// broad-phase create-box diagonal, sized to 175) — the population model's
/// [`playerbot::login::population::HUMAN_RENDER_KEEPOUT`].
const HUMAN_RENDER_KEEPOUT_YDS: f32 = playerbot::login::population::HUMAN_RENDER_KEEPOUT;

/// The server-config slice the manager world needs: the level caps and the random-teleport
/// destination scan parameters. Packed so the constructor stays a handful of arguments.
#[derive(Clone, Debug)]
pub struct ManagerConfig {
    /// Hard level cap (`server.max_player_level`).
    pub max_player_level: u32,
    /// The level a fresh character is created at (`server.start_player_level`); the floor of the
    /// first-reroll level roll and the "no change" early-out. upstream: `CONFIG_UINT32_START_PLAYER_LEVEL`.
    pub start_player_level: u32,
    /// Level at or below which a bot gets a full first reroll (rolls a fresh random level) rather
    /// than an in-place gear upgrade (`AiPlayerbot.RandomBotStartingLevel`). upstream:
    /// `randombotStartingLevel` (default 5).
    pub randombot_starting_level: u32,
    /// Lower bound of the first-reroll level lottery (`AiPlayerbot.RandomBotMinLevel`). upstream:
    /// `randomBotMinLevel`.
    pub random_bot_min_level: u32,
    /// Upper bound of the first-reroll level lottery before the `max_player_level` cap
    /// (`AiPlayerbot.RandomBotMaxLevel`). upstream: `randomBotMaxLevel`.
    pub random_bot_max_level: u32,
    /// Chance (0.0..=1.0) the first-reroll lottery jumps straight to the cap
    /// (`AiPlayerbot.RandomBotMaxLevelChance`). upstream: `randomBotMaxLevelChance`.
    pub random_bot_max_level_chance: f32,
    /// Width of the level window the teleport scan accepts below a bot's level
    /// (`AiPlayerbot.RandomBotTeleLevel`).
    pub tele_level: u32,
    /// Map ids the random teleport cache draws destinations from (`AiPlayerbot.RandomBotMaps`).
    pub tele_maps: Vec<u32>,
}

/// Pure core of [`NativeRandomMgrWorld::roll_first_level`], split out so the lottery is unit-testable
/// without a live world/DB. `urand(min, max)` is an inclusive uniform draw (the manager world passes
/// its real RNG; tests pass a deterministic stub). upstream: `RandomPlayerbotMgr::RandomizeFirst`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the percentage is clamped to 0..=100 before the cast"
)]
fn roll_first_level_with(
    start_player_level: u32,
    random_bot_min_level: u32,
    random_bot_max_level: u32,
    max_player_level: u32,
    max_level_chance: f32,
    mut urand: impl FnMut(u32, u32) -> u32,
) -> Option<u32> {
    let capped_max = random_bot_max_level.min(max_player_level).max(1);
    let floor = start_player_level.max(random_bot_min_level).min(capped_max);
    let mut level = urand(floor, capped_max);
    let max_level_pct = (100.0 * max_level_chance).round().clamp(0.0, 100.0) as u32;
    if level < capped_max && urand(0, 100) < max_level_pct {
        level = capped_max;
    }
    // upstream: `if (level == START_PLAYER_LEVEL) return;` — a roll back onto the creation level
    // leaves the freshly-created bot untouched.
    if level == start_player_level {
        return None;
    }
    Some(level)
}

/// The first level the population model pinned for a never-levelled bot
/// ([`shared::first_build::FIRST_LEVEL_KEY`]), read from the bot's KV rows: `None` when there is
/// none, it is `0`, or its TTL has run out at `now_epoch_s`.
fn pinned_first_level(rows: &[EventRow], now_epoch_s: u32) -> Option<u32> {
    rows.iter()
        .find(|row| row.event == shared::first_build::FIRST_LEVEL_KEY)
        .filter(|row| {
            row.value != 0
                && (row.valid_in == 0
                    || now_epoch_s.saturating_sub(row.last_change_time) <= row.valid_in)
        })
        .map(|row| row.value)
}

/// The level a fresh bot's first randomize builds it at: the level the population model pinned for
/// the place it logged in for (design D21) when there is one, else `RandomizeFirst`'s lottery
/// (`roll`). Either way a level equal to the creation level means "leave it as created" (`None`),
/// upstream's `if (level == START_PLAYER_LEVEL) return;`.
/// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
/// `RandomPlayerbotMgr::RandomizeFirst` (its level, chosen here instead of rolled when pinned).
fn first_randomize_level(
    pinned: Option<u32>,
    start_player_level: u32,
    roll: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    match pinned {
        Some(level) => (level != start_player_level).then_some(level),
        None => roll(),
    }
}

/// The native random-bot manager world (see module docs).
pub struct NativeRandomMgrWorld {
    events: EventStore,
    world: WorldHandle,
    pool: PgPool,
    rt: tokio::runtime::Handle,
    /// Process-relative clock start for [`current_ms_time`](RandomMgrWorld::current_ms_time).
    clock: Instant,
    /// Hard level cap (`server.max_player_level`).
    max_player_level: u32,
    /// The level a fresh character is created at; the floor of the first-reroll level roll and the
    /// "no change" early-out (`server.start_player_level`). upstream: `CONFIG_UINT32_START_PLAYER_LEVEL`.
    start_player_level: u32,
    /// Level at or below which a bot gets a full first reroll (rolls a fresh random level) rather
    /// than an in-place gear upgrade. upstream: `randombotStartingLevel` (default 5).
    randombot_starting_level: u32,
    /// Lower bound of the first-reroll level lottery. upstream: `randomBotMinLevel`.
    random_bot_min_level: u32,
    /// Upper bound of the first-reroll lottery before the `max_player_level` cap. upstream:
    /// `randomBotMaxLevel`.
    random_bot_max_level: u32,
    /// Chance (0.0..=1.0) the first-reroll lottery jumps to the cap. upstream: `randomBotMaxLevelChance`.
    random_bot_max_level_chance: f32,
    /// Width of the level window the teleport cache scan accepts below a bot's level
    /// (`AiPlayerbot.RandomBotTeleLevel`). upstream: `randomBotTeleLevel`.
    tele_level: u32,
    /// Map ids the random teleport cache draws destinations from (`AiPlayerbot.RandomBotMaps`).
    tele_maps: Vec<i32>,
    /// Whether the teleport cache build has been attempted this run (so it is built at most once,
    /// lazily, on the first teleport). The table itself persists across restarts.
    tele_cache_built: AtomicBool,
    /// Set by the host on shutdown; brakes the login rush.
    shutdown: Arc<AtomicBool>,
    /// Last measured DB round-trip, in ms (updated by `database_ping`).
    db_delay_ms: AtomicU32,
    /// The AHbot's persistent market memory (history / price / category tables).
    ahbot_store: crate::ahbot_store::NativeAhbotStore,
    /// The last [`owned_bot_guids`](RandomMgrWorld::owned_bot_guids) answer and when it was read.
    /// A manager pass reads the roster once and then asks [`has_player_bot`] for each bot on it;
    /// answering those from this snapshot keeps the pass from re-reading the whole roster (a world
    /// round-trip plus a database query) once per bot.
    owned_snapshot: parking_lot::Mutex<Option<(Instant, HashSet<u32>)>>,
}

/// How long an [`NativeRandomMgrWorld::owned_snapshot`] answers [`RandomMgrWorld::has_player_bot`].
const OWNED_SNAPSHOT_TTL: std::time::Duration = std::time::Duration::from_secs(2);

impl NativeRandomMgrWorld {
    /// Build the manager world over the event store, the world registry handle, the DB pool, a
    /// runtime handle, the server/teleport [`ManagerConfig`], and a shared shutdown flag.
    #[must_use]
    pub fn new(
        pool: PgPool,
        world: WorldHandle,
        rt: tokio::runtime::Handle,
        config: &ManagerConfig,
        shutdown: Arc<AtomicBool>,
    ) -> Self {
        Self {
            events: EventStore::new(pool.clone(), rt.clone()),
            ahbot_store: crate::ahbot_store::NativeAhbotStore::new(pool.clone(), rt.clone()),
            world,
            pool,
            rt,
            clock: Instant::now(),
            max_player_level: config.max_player_level,
            start_player_level: config.start_player_level,
            randombot_starting_level: config.randombot_starting_level,
            random_bot_min_level: config.random_bot_min_level,
            random_bot_max_level: config.random_bot_max_level,
            random_bot_max_level_chance: config.random_bot_max_level_chance,
            tele_level: config.tele_level,
            tele_maps: config
                .tele_maps
                .iter()
                .filter_map(|&m| i32::try_from(m).ok())
                .collect(),
            tele_cache_built: AtomicBool::new(false),
            shutdown,
            db_delay_ms: AtomicU32::new(0),
            owned_snapshot: parking_lot::Mutex::new(None),
        }
    }

    /// A player [`ObjectGuid`] from a manager low guid.
    fn player_guid(guid: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, guid)
    }

    /// Build the `ai_playerbot_tele_cache` table if it is empty, at most once per run. The scan
    /// mirrors `PrepareTeleportCache`: for each level `1..=max`, every normal lootable non-critter
    /// creature spawn on a configured map whose mid-level sits within `tele_level` below that level
    /// becomes a candidate destination. The population model's wild spots read the same table, so
    /// the manager builds it at start-up. upstream: `RandomPlayerbotMgr::PrepareTeleportCache`.
    pub fn ensure_teleport_cache(&self) {
        if self.tele_cache_built.swap(true, Ordering::AcqRel) {
            return;
        }
        let max_level = i32::try_from(self.max_player_level).unwrap_or(60).max(1);
        let tele_level = i64::from(self.tele_level);
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM vanilla.ai_playerbot_tele_cache")
                    .fetch_one(&self.pool)
                    .await?;
            if count > 0 {
                return Ok(());
            }
            // One set-based pass: a creature spawn contributes one row per level whose window it
            // falls in. `(maxlevel + minlevel) / 2` is integer division, matching the C++ `delta`.
            sqlx::query(
                "INSERT INTO vanilla.ai_playerbot_tele_cache (level, map_id, x, y, z) \
                 SELECT lv.level, c.map, c.position_x, c.position_y, c.position_z \
                 FROM vanilla.creature c \
                 JOIN vanilla.creature_template t ON c.id = t.entry \
                 CROSS JOIN generate_series(1, $1) AS lv(level) \
                 WHERE t.creaturetype <> 8 AND t.npcflags = 0 AND t.rank = 0 \
                   AND NOT ((t.extraflags & 1024) <> 0 OR (t.extraflags & 65536) <> 0 \
                            OR (t.extraflags & 64) <> 0 OR (t.unitflags & 256) <> 0 \
                            OR (t.unitflags & 512) <> 0) \
                   AND t.lootid <> 0 \
                   AND c.map = ANY($2) \
                   AND (lv.level - (t.maxlevel + t.minlevel) / 2) >= 0 \
                   AND (lv.level - (t.maxlevel + t.minlevel) / 2) <= $3",
            )
            .bind(max_level)
            .bind(&self.tele_maps)
            .bind(tele_level)
            .execute(&self.pool)
            .await
            .map(|_| ())
        });
        if let Err(err) = result {
            tracing::error!(?err, "building the random teleport cache");
        }
    }

    /// A random level-appropriate teleport destination from the cache as `(map, x, y, z)`, or `None`
    /// if the bucket is empty. upstream: `RandomTeleport(bot, locsPerLevelCache[level])`.
    /// Whether a bot is still at (or below) the starting level. Kept for callers that want the
    /// "fresh bot" notion; relocation no longer refuses outright on it — see the note on
    /// [`Self::dispatch_random_teleport_for_level`].
    ///
    /// Keyed on `randombot_starting_level` (the same threshold `dispatch_randomize` uses to decide a
    /// bot is "fresh"), NOT `start_player_level`, which defaults to 1 and so only ever described
    /// level-1 bots.
    /// upstream: `RandomPlayerbotMgr` only random-teleports bots above `randombotStartingLevel`.
    #[expect(
        dead_code,
        reason = "the 'fresh bot' predicate is kept next to the levelling knobs it belongs with; \
                  relocation now constrains young bots by RACE rather than refusing them outright"
    )]
    fn is_starting_level_bot(&self, guid: u32) -> bool {
        self.bot_level(guid).unwrap_or(0) <= self.randombot_starting_level
    }

    /// Roll a fresh random level for a bot still at/below the starting level, mirroring
    /// `RandomPlayerbotMgr::RandomizeFirst`: a uniform draw in
    /// `[max(start_player_level, random_bot_min_level), capped_max]` with a
    /// `random_bot_max_level_chance` shot at jumping straight to the cap. Returns `None` when the
    /// roll lands back on the creation level (upstream's `if (level == START_PLAYER_LEVEL) return;`
    /// — leave the bot exactly as `character::create` left it). upstream: RandomPlayerbotMgr.cpp:3093.
    fn roll_first_level(&self) -> Option<u32> {
        roll_first_level_with(
            self.start_player_level,
            self.random_bot_min_level,
            self.random_bot_max_level,
            self.max_player_level,
            self.random_bot_max_level_chance,
            |min, max| self.urand_range(min, max),
        )
    }

    /// Persist a bot's level in the event store under the `"level"` key, so `UpdateGearSpells` can
    /// detect a later ding. upstream: `RandomPlayerbotMgr::SetValue(bot, "level", level)`.
    fn record_bot_level(&self, guid: u32, level: u32) {
        self.upsert_event(&EventRow {
            bot: guid,
            event: "level".to_owned(),
            value: level,
            last_change_time: 0,
            valid_in: 0,
            data: String::new(),
        });
    }

    fn random_teleport_dest(&self, guid: u32) -> Option<(u32, f32, f32, f32)> {
        self.ensure_teleport_cache();
        let level = i16::try_from(self.bot_level(guid).unwrap_or(0)).unwrap_or(0);
        // Draw a small randomized batch rather than a single row so we can skip
        // any candidate that lands in the enemy faction's starting/capital zone
        // (a gnome must not wake up in Tirisfal). upstream keeps a single draw;
        // the batch + team filter is the faction-correct-placement addition.
        let rows = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i32, f32, f32, f32)>(
                "SELECT map_id, x, y, z FROM vanilla.ai_playerbot_tele_cache \
                     WHERE level = $1 ORDER BY random() LIMIT $2",
            )
            .bind(level)
            .bind(TELEPORT_DRAW_BATCH)
            .fetch_all(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "drawing a teleport destination");
            Vec::new()
        });
        self.pick_team_appropriate(guid, &rows)
    }

    /// A bot's persisted `(race, level)` in one read — the inputs both placement gates need
    /// (the side of the land is checked against the race's faction, `is_implausible_for_race` takes
    /// both). `None` when the character row is missing.
    fn bot_race_level(&self, guid: u32) -> Option<(u8, u32)> {
        let row: Option<(i16, i16)> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i16, i16)>(
                "SELECT race, level FROM vanilla.character WHERE guid = $1",
            )
            .bind(i32::try_from(guid).unwrap_or(0))
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading bot race/level for placement");
            None
        });
        row.map(|(race, level)| {
            (
                u8::try_from(race).unwrap_or(0),
                u32::try_from(level).unwrap_or(0),
            )
        })
    }

    /// From a randomized candidate batch (`(map, x, y, z)` rows), pick a destination that is BOTH
    /// off every real player's screen AND not on the other side's land for this bot's team — the
    /// `AreaTable` team of the zone the spot is in ([`crate::area_team`]), at every level (upstream
    /// lets a level-21+ bot into the other side's non-capital zones; this port does not, see
    /// `playerbot_world::zone_team`). Both constraints are MANDATORY. `None` when no candidate satisfies them — the
    /// caller then DEFERS the relocation rather than blinking a bot in or dropping it behind enemy
    /// lines.
    ///
    /// The faction constraint used to be merely *preferred*: a fallback arm accepted any off-screen
    /// candidate when the batch held no team-appropriate one, which silently defeated the whole
    /// point of drawing a batch. Deferring is always available and always correct — the bot simply
    /// relocates on a later pass — so there is no reason to relax it.
    ///
    /// The pick among acceptable candidates is RANDOM, not first-match. Taking the first row
    /// collapsed the batch onto one point: the level-banded teleport-cache rows are creature spawn
    /// packs clustered within a few yards, so every bot drawing that batch landed on the same
    /// coordinate — observed live as dozens of bots stacked on identical positions.
    ///
    /// The visibility check reads the process-wide human registry (`human_presence::on_map`), so it
    /// covers a CROSS-continent relocation arriving next to a player on the far map — which the
    /// source-side gate in world-core `dispatch_bot_op` (same-map only) cannot see.
    fn pick_team_appropriate(
        &self,
        guid: u32,
        rows: &[(i32, f32, f32, f32)],
    ) -> Option<(u32, f32, f32, f32)> {
        let keepout_sq = HUMAN_RENDER_KEEPOUT_YDS * HUMAN_RENDER_KEEPOUT_YDS;
        let off_screen = |map_id: i32, x: f32, y: f32| {
            let map = u32::try_from(map_id).unwrap_or(0);
            !playerbot::human_presence::on_map(map)
                .iter()
                .any(|&(hx, hy, _)| (x - hx).powi(2) + (y - hy).powi(2) <= keepout_sq)
        };
        // Race AND level come from one read so the two placement gates below cost a single query:
        // faction (never the enemy's start/capital) and race plausibility (a young bot never lands
        // in another race's starting zone).
        let race_level = self.bot_race_level(guid);
        let team = race_level.map(|(race, _)| u32::from(!character::is_alliance_race(race)));
        let acceptable: Vec<&(i32, f32, f32, f32)> = rows
            .iter()
            .filter(|&&(map_id, x, y, _)| {
                let map = u32::try_from(map_id).unwrap_or(0);
                off_screen(map_id, x, y)
                    && team.is_none_or(|t| !crate::area_team::zone_team_at(map, x, y).forbids(t))
                    && race_level.is_none_or(|(race, level)| {
                        !playerbot_world::zone_team::is_implausible_for_race(race, level, map, x, y)
                    })
            })
            .collect();
        let last = u32::try_from(acceptable.len().checked_sub(1)?).unwrap_or(0);
        let &&(map_id, x, y, z) = acceptable.get(self.urand_range(0, last) as usize)?;
        Some((u32::try_from(map_id).unwrap_or(0), x, y, z))
    }

    /// A random race/level-appropriate RPG-hub destination as `(map, x, y, z)`, or `None` if none
    /// fit. Joins `creature` against `ai_playerbot_rpg_races` for the bot's race (`race = 0` rows
    /// match every race) and the level band — the core of the C++ `rpgLocsCacheLevel[race][level]`
    /// (the GO portal/inn enhancement is not included). upstream: `RandomTeleportForRpg`.
    fn rpg_teleport_dest(&self, guid: u32) -> Option<(u32, f32, f32, f32)> {
        let (race, level): (i16, i16) = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i16, i16)>(
                "SELECT race, level FROM vanilla.character WHERE guid = $1",
            )
            .bind(i32::try_from(guid).unwrap_or(0))
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "reading bot race for RPG teleport");
            None
        })?;
        let rows = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i32, f32, f32, f32)>(
                // `creature.position_*` are `numeric(40,20)`; cast to `real` (float4) so the
                // `f32` row decode succeeds — Postgres won't coerce NUMERIC -> FLOAT4 on decode.
                "SELECT c.map, c.position_x::real, c.position_y::real, c.position_z::real \
                     FROM vanilla.creature c \
                     JOIN vanilla.ai_playerbot_rpg_races r ON c.id = r.entry \
                     WHERE (r.race = $1 OR r.race = 0) AND r.minl <= $2 AND $2 <= r.maxl \
                     ORDER BY random() LIMIT $3",
            )
            .bind(race)
            .bind(level)
            .bind(TELEPORT_DRAW_BATCH)
            .fetch_all(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "drawing an RPG teleport destination");
            Vec::new()
        });
        self.pick_team_appropriate(guid, &rows)
    }
}

impl RandomMgrWorld for NativeRandomMgrWorld {
    fn urand_range(&self, min: u32, max: u32) -> u32 {
        if max <= min {
            return min;
        }
        rand::rng().random_range(min..=max)
    }

    fn current_ms_time(&self) -> u32 {
        u32::try_from(self.clock.elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    fn world_max_level(&self) -> u32 {
        self.max_player_level
    }

    fn world_diff_sample(&self) -> WorldDiffSample {
        // The process-wide world-tick latency meter, fed by every map task's hot loop — the faithful
        // analog of `sWorld.GetAverageDiff()`/`GetMaxDiff()`. The activity PID consumes the smoothed
        // average to throttle the bot population under load. upstream: `ScaleBotActivity`.
        let diff = self.world.tick_diff_sample();
        WorldDiffSample {
            current_diff_ms: diff.current_ms,
            average_diff_ms: diff.average_ms,
            max_diff_ms: diff.max_ms,
        }
    }

    fn database_ping(&self) {
        let started = Instant::now();
        let ok = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("SELECT 1").execute(&self.pool).await
        })
        .is_ok();
        if ok {
            let ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            self.db_delay_ms.store(ms, Ordering::Relaxed);
        }
    }

    fn database_delay_ms(&self, _db: &str) -> u32 {
        self.db_delay_ms.load(Ordering::Relaxed)
    }

    fn query_all_events(&self) -> Vec<EventRow> {
        self.events.query_all_events()
    }

    fn query_events_for_bot(&self, bot: u32) -> Vec<EventRow> {
        self.events.query_events_for_bot(bot)
    }

    fn upsert_event(&self, row: &EventRow) {
        self.events.upsert_event(row);
    }

    fn delete_event(&self, bot: u32, event: &str) {
        self.events.delete_event(bot, event);
    }

    fn delete_all_events_for_bot(&self, bot: u32) {
        self.events.delete_all_events_for_bot(bot);
    }

    fn delete_all_events(&self) {
        self.events.delete_all_events();
    }

    fn bump_event_times(&self, delta_seconds: u32) {
        self.events.bump_event_times(delta_seconds);
    }

    fn owned_bot_guids(&self) -> Vec<u32> {
        // Only the random-bot pool: characters on `bot`-kind accounts. A player's always-online
        // character plays as a bot too, but it is theirs — the first-randomize pass would re-roll
        // its level and gear. upstream: `RandomPlayerbotMgr::IsRandomBot` (the random-account test).
        let online = crate::rt_bridge::block_anywhere(&self.rt, self.world.online_bot_guids());
        if online.is_empty() {
            *self.owned_snapshot.lock() = Some((Instant::now(), HashSet::new()));
            return online;
        }
        let ids: Vec<i32> = online
            .iter()
            .filter_map(|&guid| i32::try_from(guid).ok())
            .collect();
        let pooled: Result<Vec<i32>, sqlx::Error> =
            crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_scalar::<_, i32>(
                    "SELECT c.guid FROM vanilla.character c \
                     JOIN realm.account a ON a.id = c.account_id \
                     WHERE c.guid = ANY($1) AND a.kind = 'bot'",
                )
                .bind(&ids)
                .fetch_all(&self.pool)
                .await
            });
        let owned: Vec<u32> = match pooled {
            Ok(rows) => rows
                .into_iter()
                .filter_map(|guid| u32::try_from(guid).ok())
                .collect(),
            Err(err) => {
                // Process nobody this tick rather than risk re-rolling a player's character.
                tracing::error!(?err, "reading which online bots are random bots");
                Vec::new()
            }
        };
        *self.owned_snapshot.lock() = Some((Instant::now(), owned.iter().copied().collect()));
        owned
    }

    fn bot_level(&self, guid: u32) -> Option<u32> {
        // The persisted character level (close enough for the manager's level/population scaling;
        // a freshly-dinged bot saves on level-up). upstream: `Player::GetLevel`.
        let level: Option<i16> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i16>("SELECT level FROM vanilla.character WHERE guid = $1")
                .bind(i32::try_from(guid).unwrap_or(0))
                .fetch_optional(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading bot level");
            None
        });
        level.map(|lvl| u32::try_from(lvl).unwrap_or(0))
    }

    fn bot_team(&self, guid: u32) -> Option<u32> {
        // The persisted race → faction. upstream: `Player::GetTeam` (a race-table lookup).
        let race: Option<i16> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i16>("SELECT race FROM vanilla.character WHERE guid = $1")
                .bind(i32::try_from(guid).unwrap_or(0))
                .fetch_optional(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading bot team");
            None
        });
        race.map(|race| {
            let race = u8::try_from(race).unwrap_or(0);
            u32::from(!character::is_alliance_race(race))
        })
    }

    fn bot_is_gatherer(&self, guid: u32) -> bool {
        // A gathering profession at a real (non-zero) skill value. `character_skill` carries value=0
        // noise rows, so the `value > 0` floor is required. Skills: herbalism 182, mining 186,
        // skinning 393. upstream: the gathering-skill disposition gate (`has_gathering_skill`).
        let found: Option<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>(
                "SELECT 1 FROM vanilla.character_skill \
                 WHERE character_guid = $1 AND skill IN (182, 186, 393) AND value > 0 LIMIT 1",
            )
            .bind(i32::try_from(guid).unwrap_or(0))
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "checking bot gathering skill");
            None
        });
        found.is_some()
    }

    fn bot_in_battleground(&self, guid: u32) -> bool {
        // The running-battleground set is owned by the world-registry loop (cross-map), like the
        // BG queue next door; ask it. Consulted only on the logout gate, on the randomize /
        // relocate gate's already-due arms, and on an operator's `.rndbot` relocation — so this is
        // one registry round trip per bot the manager is actually about to act on, not one per bot
        // per tick.
        // upstream: `Player::InBattleGround`.
        crate::rt_bridge::block_anywhere(
            &self.rt,
            self.world.bot_in_battleground(Self::player_guid(guid)),
        )
    }

    fn bot_in_battleground_queue(&self, guid: u32) -> bool {
        // The cross-map battleground queue is registry-owned too, and already answers this exact
        // question for the bot brain's leave-world check; reuse that seam.
        // upstream: `Player::InBattleGroundQueue`.
        crate::rt_bridge::block_anywhere(
            &self.rt,
            self.world.bot_in_bg_queue(Self::player_guid(guid)),
        )
    }

    fn has_player_bot(&self, guid: u32) -> bool {
        if let Some((at, owned)) = self.owned_snapshot.lock().as_ref()
            && at.elapsed() <= OWNED_SNAPSHOT_TTL
        {
            return owned.contains(&guid);
        }
        self.owned_bot_guids().contains(&guid)
    }

    fn dispatch_randomize(&self, guid: u32) {
        // Adapted from `RandomPlayerbotMgr::Randomize`. A bot still at (or below) the starting level
        // gets a full first reroll that ROLLS A FRESH RANDOM LEVEL (`RandomizeFirst`) — this is
        // what spreads the population across the level range instead of leaving every fresh bot at
        // level 1, and re-gears it at that new level (it has no player gifts yet — gifts only reach
        // bots already out in the world). A bot that has out-levelled the start is NOT re-geared here:
        // the event-driven brain now owns its gear (loot → `ItemReceived`) and spells/talents (ding →
        // `LeveledUp`), so this pass only refreshes its trainable spell kit (see the `else` branch —
        // a deliberate divergence from PlayerBots' `UpdateGearSpells`, per event-brain law §7.4).
        // The manager runs this once per bot, its first randomize (`step_first_randomize`); there is
        // no periodic re-run (D25 §4). upstream:
        // RandomPlayerbotMgr.cpp:3031 (Randomize) / :3093 (RandomizeFirst).
        let bot_level = self.bot_level(guid).unwrap_or(0);
        if bot_level <= self.randombot_starting_level {
            // A bot the population model logged in for a place gets that place's level (design
            // D21); the pin is read straight from the database (the login manager wrote it on its
            // own thread, after this manager's event cache was loaded) and spent here.
            let now_epoch_s = u32::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            )
            .unwrap_or(u32::MAX);
            let pinned = pinned_first_level(&self.events.query_events_for_bot(guid), now_epoch_s);
            if pinned.is_some() {
                self.events
                    .delete_event(guid, shared::first_build::FIRST_LEVEL_KEY);
            }
            let target_level =
                first_randomize_level(pinned, self.start_player_level, || self.roll_first_level());
            tracing::info!(
                target: "playerbot::random_mgr",
                guid,
                ?pinned,
                ?target_level,
                "first randomize"
            );
            self.world.dispatch_bot(
                guid,
                BotDispatchOp::RunFactory {
                    incremental: false,
                    target_level,
                },
            );
            // Record the new level so `UpdateGearSpells` can detect a later ding. `None` means the
            // roll landed back on the creation level (upstream's early `return`) — leave it be.
            if let Some(level) = target_level {
                self.record_bot_level(guid, level);
            }
        } else {
            // Established bots: the event-driven brain (Rounds 1-2) now handles their gear
            // (ItemReceived → auto-equip) and spells/talents (LeveledUp → train + advance the fixed
            // build), so the periodic factory pass must NOT re-roll their gear or talents — that churn
            // (a fresh spec + factory greens dropped over player gifts every cycle) is exactly what
            // law §7.4 forbids. Refresh only the trainable spell kit (idempotent, non-destructive),
            // matching the max-level path above; gear/spec change only via events or an explicit
            // `.bot init` (`dispatch_randomize_first`). upstream divergence: PlayerBots' `UpdateGearSpells`
            // re-gears here (`factory.Randomize(incremental=true)`); we deliberately do not.
            self.world.dispatch_bot(
                guid,
                BotDispatchOp::Factory(world_core::bot_host::FactoryOp::Train),
            );
        }
    }

    fn dispatch_insta_randomize(&self, guid: u32) {
        // upstream: InstaRandomize = Randomize + a level teleport.
        self.dispatch_randomize(guid);
        self.dispatch_random_teleport_for_level(guid, false);
    }

    fn dispatch_randomize_first(&self, guid: u32) {
        // upstream: RandomizeFirst — a full reroll at a freshly-rolled random level. Drives both the
        // first-time level assignment and the explicit `.bot init` operator override. Record the
        // bot's level so UpdateGearSpells can detect a later ding.
        let target_level = self.roll_first_level();
        self.world.dispatch_bot(
            guid,
            BotDispatchOp::RunFactory {
                incremental: false,
                target_level,
            },
        );
        let level =
            target_level.unwrap_or_else(|| self.bot_level(guid).unwrap_or(self.start_player_level));
        self.record_bot_level(guid, level);
    }

    fn dispatch_update_gear_spells(&self, guid: u32) {
        // upstream: UpdateGearSpells = factory.Randomize(incremental=true).
        self.world.dispatch_bot(
            guid,
            BotDispatchOp::RunFactory {
                incremental: true,
                target_level: None,
            },
        );
    }

    fn dispatch_learn_spells(&self, guid: u32) {
        // Spells/skills only, no gear — the `Train` factory op runs `learn_class_spells` (the full
        // trainable kit). Used for max-level bots whose gear-touching `Randomize` is skipped, so they
        // still learn their abilities.
        self.world.dispatch_bot(
            guid,
            BotDispatchOp::Factory(world_core::bot_host::FactoryOp::Train),
        );
    }

    fn dispatch_refresh(&self, guid: u32) {
        self.world.dispatch_bot(guid, BotDispatchOp::Refresh);
    }

    fn dispatch_random_teleport_for_level(&self, guid: u32, _active_only: bool) -> bool {
        // Draw a level-appropriate destination from the teleport cache and send the bot there. The
        // `active_only` (grid-loaded) restriction has no equivalent here — any cached spawn is a
        // valid target. Returns false when the level bucket is empty. upstream: `RandomTeleport`.
        //
        // A young bot is NOT refused here any more. Refusing outright kept every never-relocated bot
        // sitting on the exact `playercreateinfo` coordinate it was created at, so a whole race's
        // cohort stood in one pile — observed live as six bots sharing one Dun Morogh coordinate.
        // What the refusal was really protecting against (a fresh bot flung into lethal, racially
        // absurd territory) is now handled precisely instead of bluntly: the destination is drawn
        // from the bot's own LEVEL bucket, and `pick_team_appropriate` refuses any point in another
        // race's starting zone for a bot this young. So a young bot relocates only to
        // level-appropriate ground it could plausibly be on — which also spreads the pile.
        let Some((map_id, x, y, z)) = self.random_teleport_dest(guid) else {
            return false;
        };
        self.world.dispatch_bot(
            guid,
            BotDispatchOp::Teleport {
                map_id,
                x,
                y,
                z,
                orientation: 0.0,
            },
        );
        true
    }

    fn dispatch_random_teleport_for_rpg(&self, guid: u32, _active_only: bool) -> bool {
        // Send the bot to a race/level-appropriate RPG hub. Returns false when none fit. upstream:
        // `RandomTeleportForRpg`.
        //
        // Young bots are welcome here: this draw is already joined against `ai_playerbot_rpg_races`
        // on the bot's own race and level band, so the hubs it can reach are its own race's — the
        // most plausible place for a new character to be, and a natural way to spread a starting
        // cohort that would otherwise share one spawn coordinate.
        let Some((map_id, x, y, z)) = self.rpg_teleport_dest(guid) else {
            return false;
        };
        self.world.dispatch_bot(
            guid,
            BotDispatchOp::Teleport {
                map_id,
                x,
                y,
                z,
                orientation: 0.0,
            },
        );
        true
    }

    fn dispatch_random_teleport(&self, guid: u32) {
        // The unconditional variant: same level-appropriate pick, ignoring the active-only filter.
        let _ = self.dispatch_random_teleport_for_level(guid, false);
    }

    fn dispatch_revive(&self, guid: u32) {
        self.world.dispatch_bot(guid, BotDispatchOp::Revive);
    }

    fn dispatch_bg_join(&self, guid: u32, bg_type: u32) {
        self.world
            .dispatch_bot(guid, BotDispatchOp::QueueBattleground { bg_type });
    }

    fn dispatch_remove(&self, guid: u32) {
        // Take the bot out of the world (its events are pruned by the loop via
        // delete_all_events_for_bot). upstream: Remove(bot).
        self.world.logout(Self::player_guid(guid));
    }

    fn dispatch_logout(&self, guid: u32) {
        self.world.logout(Self::player_guid(guid));
    }

    fn query_teleport_cache(&self) -> Vec<TeleportRow> {
        let rows: Vec<(i16, i32, f32, f32, f32)> =
            crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_as::<_, (i16, i32, f32, f32, f32)>(
                    "SELECT level, map_id, x, y, z FROM vanilla.ai_playerbot_tele_cache",
                )
                .fetch_all(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading the teleport cache");
                Vec::new()
            });
        rows.into_iter()
            .map(|(level, map_id, x, y, z)| TeleportRow {
                level: u32::try_from(level).unwrap_or(0),
                map_id: u32::try_from(map_id).unwrap_or(0),
                x,
                y,
                z,
            })
            .collect()
    }

    fn rebuild_teleport_cache(&self) {
        // Force a rebuild: clear the cache, reset the once-guard, and re-run the scan. (The live
        // teleport path builds lazily via `ensure_teleport_cache`; this is the explicit
        // rebuild the cache-loader calls when it finds the table empty.) upstream:
        // `PrepareTeleportCache`'s build branch.
        let cleared = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("DELETE FROM vanilla.ai_playerbot_tele_cache")
                .execute(&self.pool)
                .await
        });
        if let Err(err) = cleared {
            tracing::error!(?err, "clearing the teleport cache for rebuild");
            return;
        }
        self.tele_cache_built.store(false, Ordering::Release);
        self.ensure_teleport_cache();
    }

    fn query_named_locations(&self) -> Vec<NamedLocationRow> {
        // The non-fishing named locations (the FISH_LOCATION_* rows feed the fishing strategy
        // separately, via `World::nearest_fishing_spot`). upstream: `LoadNamedLocations`'s
        // `name NOT LIKE 'FISH_LOCATION%'`.
        let rows: Vec<(String, i32, f32, f32, f32, f32)> =
            crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_as::<_, (String, i32, f32, f32, f32, f32)>(
                    "SELECT name, map_id, position_x, position_y, position_z, orientation \
                     FROM vanilla.ai_playerbot_named_location WHERE name NOT LIKE 'FISH_LOCATION%'",
                )
                .fetch_all(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading named locations");
                Vec::new()
            });
        rows.into_iter()
            .map(|(name, map_id, x, y, z, orientation)| NamedLocationRow {
                name,
                map_id: u32::try_from(map_id).unwrap_or(0),
                x,
                y,
                z,
                orientation,
            })
            .collect()
    }

    fn query_bg_queue(&self) -> Vec<BgQueueEntry> {
        // A real player waiting in a bracket flips it to "needs bots" (both teams); bot rows are just
        // counted as filler. upstream: RandomPlayerbotMgr::CheckBgQueue.
        crate::rt_bridge::block_anywhere(&self.rt, self.world.bg_queue_snapshot())
            .into_iter()
            .map(|row| BgQueueEntry {
                queue_type: row.bg_type,
                bracket_id: u32::from(row.bracket_id),
                team_id: u32::from(!row.alliance),
                is_bot: row.is_bot,
                level: u32::from(row.level),
                map_id: row.map_id,
                arena_rating: 0,
                arena_type: 0,
            })
            .collect()
    }

    fn query_lfg_queue(&self) -> Vec<LfgQueueEntry> {
        // Everyone waiting at a meeting stone, from the registry's live queue: the humans' waits
        // become the dungeons the bots queue for, and every row marks its player as queued.
        // upstream: RandomPlayerbotMgr::CheckLfgQueue (`MANGOSBOT_ZERO`).
        crate::rt_bridge::block_anywhere(&self.rt, self.world.lfg_queue_snapshot())
            .into_iter()
            .map(|row| LfgQueueEntry {
                guid: shared::ObjectGuid::from_raw(row.guid).counter(),
                team_id: u8::from(!row.alliance),
                area_id: row.area_id,
                is_bot: row.is_bot,
                grouped: row.grouped,
                roles: row.roles,
                time_in_lfg_ms: row.time_in_lfg_ms,
                grave_map_id: row.grave_map_id,
            })
            .collect()
    }

    fn query_ah_rows(&self) -> Vec<AhMirrorRow> {
        // Scrape every live buyout auction so the manager's price mirror reflects the market. The
        // `mirror_ah` builder drops rows with no buyout/count, but filtering here keeps the scan
        // tight. upstream: RandomPlayerbotMgr::RefreshAh (walks every AuctionHouseObject's map).
        let rows: Vec<(i32, i32, i32, i32, i64, i16)> =
            crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_as::<_, (i32, i32, i32, i32, i64, i16)>(
                    "SELECT id, item_entry, buyout, item_count, owner_guid, house \
                     FROM vanilla.auction WHERE buyout > 0",
                )
                .fetch_all(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "scraping the auction house for the price mirror");
                Vec::new()
            });
        rows.into_iter()
            .map(
                |(auction_id, item_entry, buyout, count, owner, house)| AhMirrorRow {
                    auction_id: u32::try_from(auction_id).unwrap_or(0),
                    item_id: u32::try_from(item_entry).unwrap_or(0),
                    buyout: u32::try_from(buyout).unwrap_or(0),
                    count: u32::try_from(count).unwrap_or(0),
                    owner: u32::try_from(owner).unwrap_or(0),
                    house: u8::try_from(house).unwrap_or(0),
                },
            )
            .collect()
    }

    fn ahbot_store(&self) -> Option<&dyn playerbot_world::AhbotStore> {
        Some(&self.ahbot_store)
    }

    fn ahbot_owner_guids(&self) -> Vec<u32> {
        // v1 attributes every AHbot auction/bid to the one dedicated system character seeded by
        // migration 0069. Only ever consulted when the AHbot is enabled (the tick early-returns
        // otherwise). upstream: `AhBot::LoadRandomBots` (here a single configured guid). A future
        // step could draw from the random-bot account pool for per-faction owners.
        vec![playerbot::random_mgr::ahbot::SYSTEM_CHARACTER_GUID]
    }

    fn query_auction_listings(&self) -> Vec<AhListingRow> {
        // Every live auction across all three houses, read from the authoritative in-memory auction
        // house (ADR 0012) rather than the DB. upstream: the `AuctionHouseObject` walk.
        let Some(ah) = world_core::auction_house::handle() else {
            return Vec::new();
        };
        let rows = crate::rt_bridge::block_anywhere(&self.rt, async { ah.scrape().await });
        rows.into_iter()
            .map(|r| AhListingRow {
                id: r.id,
                house: r.house,
                item_entry: r.item_entry,
                item_count: r.item_count,
                owner: r.owner,
                start_bid: r.start_bid,
                current_bid: r.current_bid,
                buyout: r.buyout,
                bidder: r.bidder,
            })
            .collect()
    }

    fn query_unlimited_vendor_items(&self) -> std::collections::HashSet<u32> {
        // Items a vendor stocks with unlimited supply — the AHbot won't post these. upstream:
        // `SELECT item FROM npc_vendor WHERE maxcount = 0`.
        let rows: Vec<(i32,)> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i32,)>(
                "SELECT DISTINCT item FROM vanilla.npc_vendor WHERE maxcount = 0 AND item <> 0",
            )
            .fetch_all(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading unlimited-stock vendor items for the AHbot");
            Vec::new()
        });
        rows.into_iter()
            .filter_map(|(item,)| u32::try_from(item).ok())
            .collect()
    }

    fn ahbot_quest_item_level(&self, item: u32) -> u32 {
        // The highest level among quests that require this item, for the quest-item price fallback.
        // upstream: `GetDefaultBuyPrice`'s `max(QuestLevel, MinLevel)` over `quest_template.ReqItemId*`.
        let item_i = i32::try_from(item).unwrap_or(0);
        let level: Option<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, Option<i32>>(
                "SELECT GREATEST(MAX(questlevel), MAX(minlevel))::int4 FROM vanilla.quest_template \
                 WHERE reqitemid1 = $1 OR reqitemid2 = $1 OR reqitemid3 = $1 OR reqitemid4 = $1",
            )
            .bind(item_i)
            .fetch_one(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, item, "AHbot quest item level");
            None
        });
        u32::try_from(level.unwrap_or(0)).unwrap_or(0)
    }

    fn dispatch_ahbot_post(&self, post: &AhbotPost) {
        // Conjure the stock item, then list it on the authoritative auction house (which persists the
        // row write-behind). upstream: `AhBot::AddAuction`.
        let Some(ah) = world_core::auction_house::handle() else {
            tracing::error!("auction house not started; dropping AHbot post");
            return;
        };
        let system_post = world_core::auction::SystemPost {
            house: world_core::auction::HouseType::from_code(post.house),
            item_entry: post.item_entry,
            item_count: post.item_count,
            owner: post.owner,
            start_bid: post.start_bid,
            buyout: post.buyout,
            expire_time: post.expire_time,
        };
        let row = match crate::rt_bridge::block_anywhere(&self.rt, async {
            world_core::auction::mint_system_item(&self.pool, &system_post).await
        }) {
            Ok(row) => row,
            Err(err) => {
                tracing::error!(?err, item = post.item_entry, "minting an AHbot item");
                return;
            }
        };
        ah.post(row);
    }

    fn dispatch_ahbot_bid(&self, bid: &AhbotBid) {
        // Apply the bid on the authoritative auction house (it persists the bid/buyout write-behind
        // and removes a bought listing); on a buyout, settle the sale by mail here (proceeds to the
        // seller, item to the AHbot). A plain bid is escrowed and settles at expiry. upstream: the
        // `UPDATE auction` / `AuctionBidWinning` split in `AhBot::Answer`.
        let Some(ah) = world_core::auction_house::handle() else {
            return;
        };
        // The listing's item and house, for the displaced bidder's refund letter. They never change
        // while the listing stands; the bid state is read off the actor's answer, not this copy.
        let listing =
            crate::rt_bridge::block_anywhere(&self.rt, async { ah.get(bid.auction_id).await });
        let outcome = crate::rt_bridge::block_anywhere(&self.rt, async {
            // The AHbot validates nothing against a snapshot, so it bids on whatever stands.
            ah.bid(bid.auction_id, bid.bidder, bid.bid, None).await
        });
        // A player whose escrowed bid the AHbot displaced gets it back by mail, and the "you were
        // outbid" popup if online — the AHbot's bid runs through `UpdateBid` like anyone's. Upstream
        // `AhBot::Answer` overwrites `entry->bidder`/`entry->bid` directly and destroys the gold:
        // UPSTREAM_BUGS.md (the AHbot outbid never refunds the displaced bidder).
        if let (Some(listing), Some((prev_bidder, prev_bid))) =
            (listing.as_ref(), outcome.displaced(bid.bidder))
        {
            let refunded = crate::rt_bridge::block_anywhere(&self.rt, async {
                world_core::auction::refund_outbid_mail(
                    &self.pool,
                    listing,
                    prev_bidder,
                    prev_bid,
                    now_unix(),
                    ah.two_side(),
                )
                .await
            });
            match refunded {
                Ok(()) => {
                    let target = shared::ObjectGuid::from_high_counter(
                        shared::HighGuid::Player,
                        prev_bidder,
                    );
                    let (opcode, body) = world_core::auction::bidder_notification(
                        listing,
                        prev_bidder,
                        prev_bid,
                        false,
                        ah.two_side(),
                    );
                    self.world.route_to_player_raw(target, opcode, body);
                    self.world.mail_delivered(target);
                }
                Err(err) => tracing::error!(
                    ?err,
                    auction = bid.auction_id,
                    prev_bidder,
                    "refunding a bidder the AHbot outbid"
                ),
            }
        }
        if let world_core::auction_house::BidOutcome::Bought { house, paid, .. } = outcome {
            // The letters quote the listing (its item, random property, buyout and deposit); a
            // buyout the actor accepted was read just before it.
            let Some(listing) = listing.as_ref() else {
                return tracing::error!(
                    auction = bid.auction_id,
                    "an AHbot buyout of a listing it could not read; the sale is not mailed"
                );
            };
            // The house's own `AuctionHouse.dbc` cut, scaled by `Rate.Auction.Cut`.
            // upstream: `AuctionEntry::GetAuctionCut`.
            let cut = ah.cut(house, paid);
            let result = crate::rt_bridge::block_anywhere(&self.rt, async {
                world_core::auction::settle_sale_mail(
                    &self.pool,
                    listing,
                    paid,
                    cut,
                    bid.bidder,
                    now_unix(),
                    ah.two_side(),
                )
                .await
            });
            if let Err(err) = result {
                tracing::error!(?err, auction = bid.auction_id, "settling an AHbot buyout");
            }
        }
    }

    fn dispatch_ahbot_mail(&self, mail: &AhbotMail) {
        // A price-negotiation mail from the AHbot character to the overpriced seller. upstream:
        // `AhBot::CheckSendMail`.
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            world_core::auction::send_negotiation_mail(
                &self.pool,
                playerbot::random_mgr::ahbot::SYSTEM_CHARACTER_GUID,
                mail.receiver,
                mail.item_entry,
                mail.item_count,
                mail.proposed_price,
                now_unix(),
            )
            .await
        });
        if let Err(err) = result {
            tracing::error!(
                ?err,
                receiver = mail.receiver,
                "sending an AHbot proposition"
            );
        }
    }

    fn expire_ahbot_auctions(&self, now: i64) -> u32 {
        // Mark every system-owned auction expired so the ordinary auction sweep resolves it on its
        // next pass. The SQL lives here (not in world-core's `auction` module) so it stays a focused
        // AHbot-owned bulk update. upstream: `AhBot::Expire`.
        let owners: Vec<i64> = self
            .ahbot_owner_guids()
            .into_iter()
            .map(i64::from)
            .collect();
        let affected = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("UPDATE vanilla.auction SET expire_time = $1 WHERE owner_guid = ANY($2)")
                .bind(now)
                .bind(&owners)
                .execute(&self.pool)
                .await
        })
        .map_or_else(
            |err| {
                tracing::error!(?err, "expiring AHbot auctions");
                0
            },
            |done| done.rows_affected(),
        );
        u32::try_from(affected).unwrap_or(u32::MAX)
    }

    fn query_real_player_levels(&self) -> Vec<RealPlayerLevel> {
        // The online directory's real (non-bot) players. `total_time` is not tracked in the roster,
        // so it is left 0 — only the per-bot test fixtures read it; the live loop (CheckPlayers
        // max-level + the activity-PID "anyone online" gate) uses just the level.
        crate::rt_bridge::block_anywhere(&self.rt, self.world.real_player_levels())
            .into_iter()
            .map(|level| RealPlayerLevel {
                level: u32::from(level),
                total_time: 0,
            })
            .collect()
    }

    fn query_bot_stats(&self) -> Vec<BotStatsSnapshotRow> {
        // The `/bot stats` console snapshot: the live online-bot roster joined to each bot's
        // persistent race/class/level. The guid set is live (`WorldHandle::online_bot_guids`);
        // race/class/level come from the characters DB — the same source the login manager reads
        // (see the module roster note). `team` is derived from the race table.
        //
        // The per-bot *runtime* flags (active/dead/combat/taxi/moving/mounted/afk) are map-task
        // state with no read seam on the manager's `WorldHandle`, so `flags` is left empty: the
        // faction/level/role histograms render fully, only the activity counters read zero. Wiring
        // them needs a live per-bot snapshot command on the world loop. upstream:
        // `RandomPlayerbotMgr::PrintStats` iterating the live `players` map.
        let guids: Vec<i32> =
            crate::rt_bridge::block_anywhere(&self.rt, self.world.online_bot_guids())
                .into_iter()
                .filter_map(|guid| i32::try_from(guid).ok())
                .collect();
        if guids.is_empty() {
            return Vec::new();
        }

        // Runtime query (not the `query!` macro) so the crate builds without a live DB to regenerate
        // the offline `.sqlx` cache; the `/bot stats` console path is cold. Mirrors `login.rs`.
        let sql = "SELECT guid, race, class, level \
                   FROM vanilla.character WHERE guid = ANY($1)";
        let rows = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i32, i16, i16, i16)>(sql)
                .bind(&guids)
                .fetch_all(&self.pool)
                .await
        });
        match rows {
            Ok(rows) => rows
                .into_iter()
                .map(|(guid, race, class, level)| {
                    let race = u8::try_from(race).unwrap_or(0);
                    BotStatsSnapshotRow {
                        guid: u32::try_from(guid).unwrap_or(0),
                        race,
                        class_id: u8::try_from(class).unwrap_or(0),
                        // `0 = Alliance, 1 = Horde`, mirroring `stats::row`.
                        team: u8::from(!playerbot::random_mgr::is_alliance_race(race)),
                        level: u32::try_from(level).unwrap_or(0),
                        flags: playerbot_world::BotStatsFlags::empty(),
                    }
                })
                .collect(),
            Err(err) => {
                tracing::error!(?err, "querying the /bot stats snapshot");
                Vec::new()
            }
        }
    }

    fn log_info(&self, msg: &str) {
        tracing::info!(target: "playerbot::random_mgr", message = %msg);
    }

    fn log_error(&self, msg: &str) {
        tracing::error!(target: "playerbot::random_mgr", message = %msg);
    }
}

#[cfg(test)]
mod tests {
    use super::{first_randomize_level, pinned_first_level, roll_first_level_with};
    use playerbot_world::EventRow;

    fn pin(value: u32, last_change_time: u32, valid_in: u32) -> EventRow {
        EventRow {
            bot: 7,
            event: shared::first_build::FIRST_LEVEL_KEY.to_owned(),
            value,
            last_change_time,
            valid_in,
            data: String::new(),
        }
    }

    /// A bot the population model logged in for a level-20 place is built at level 20, not at
    /// whatever the lottery would roll (design D21).
    #[test]
    fn a_pinned_first_level_is_built_instead_of_the_roll() {
        let rows = vec![pin(20, 1_000, 900)];
        let pinned = pinned_first_level(&rows, 1_100);
        assert_eq!(pinned, Some(20));
        assert_eq!(first_randomize_level(pinned, 1, || Some(47)), Some(20));
    }

    /// No pin, or a pin whose TTL ran out, leaves the first randomize to `RandomizeFirst`'s lottery.
    #[test]
    fn without_a_live_pin_the_first_level_is_rolled() {
        assert_eq!(pinned_first_level(&[], 1_100), None);
        assert_eq!(
            pinned_first_level(&[pin(20, 1_000, 900)], 2_000),
            None,
            "expired"
        );
        assert_eq!(first_randomize_level(None, 1, || Some(47)), Some(47));
    }

    /// A pin on the creation level leaves the bot as created, like a roll that lands there.
    #[test]
    fn a_pin_on_the_creation_level_leaves_the_bot_as_created() {
        assert_eq!(first_randomize_level(Some(1), 1, || Some(47)), None);
    }

    /// A roll above the starting level is applied verbatim and stays within `[floor, capped_max]`.
    #[test]
    fn rolls_within_band_and_applies() {
        // urand always returns its min; max-level chance 0 so the second draw never promotes.
        let level = roll_first_level_with(1, 1, 255, 60, 0.0, |min, _max| min);
        // floor = max(start=1, min=1).min(cap=60) = 1; first draw returns floor = 1 == start → None.
        assert_eq!(level, None);
        // With a min_level above start, the floor lifts off the creation level.
        let level = roll_first_level_with(1, 10, 255, 60, 0.0, |min, _max| min);
        assert_eq!(level, Some(10));
    }

    /// `random_bot_max_level` is capped to `max_player_level`.
    #[test]
    fn caps_max_to_world_max() {
        // urand returns max → first draw yields capped_max = min(255, 60) = 60.
        let level = roll_first_level_with(1, 1, 255, 60, 0.0, |_min, max| max);
        assert_eq!(level, Some(60));
    }

    /// The max-level chance promotes the roll straight to the cap.
    #[test]
    fn max_level_chance_promotes_to_cap() {
        // First draw returns floor (well below cap); the chance gate (urand(0,100)=0 < 100) promotes.
        let mut calls = 0u32;
        let level = roll_first_level_with(1, 5, 60, 60, 1.0, |min, _max| {
            calls += 1;
            // First call is the level draw (return floor=5); second is the 0..100 chance roll (0).
            if calls == 1 { min } else { 0 }
        });
        assert_eq!(level, Some(60));
    }

    /// A roll landing exactly on the creation level returns `None` (leave the bot as created).
    #[test]
    fn no_change_when_roll_equals_start_level() {
        let level = roll_first_level_with(1, 1, 60, 60, 0.0, |_min, _max| 1);
        assert_eq!(level, None);
    }
}
