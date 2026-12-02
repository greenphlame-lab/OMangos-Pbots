//! Native [`LoginWorld`] implementation — the host side of the ported `PlayerBots`
//! `PlayerBotLoginMgr` (`crates/playerbot/src/login`).
//!
//! The manager worker drives this seam: it scans bot characters
//! ([`query_candidates`](LoginWorld::query_candidates)), kicks off an async
//! character pre-load ([`send_holder`](LoginWorld::send_holder)) and polls
//! [`holder_state`](LoginWorld::holder_state) until the row is loaded, then
//! dispatches the actual login ([`perform_login`](LoginWorld::perform_login)).
//!
//! A server-side bot has no client socket, so logging it in mints a **sink
//! session**: a fresh `(SessionSender, receiver)` pair is handed to
//! [`WorldHandle::login`], and a small task drains and drops everything the
//! world sends to it. Despawn ([`perform_logout`](LoginWorld::perform_logout))
//! logs the bot out and stops its sink.
//!
//! ## Threading
//!
//! `LoginWorld::perform_login` is sync (`-> bool`) but [`WorldHandle::login`]
//! is async, so this bridges with [`Handle::block_on`]. That is only sound off
//! a Tokio worker thread, so the manager that calls `perform_login` **must run
//! on its own dedicated thread** (see `docs/porting/PLAYERBOTS-phase-b.md`),
//! holding a [`Handle`] cloned from the server runtime. The async character
//! pre-load in `send_holder` runs as an ordinary spawned task on that runtime.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use playerbot_world::{BotCandidateInfo, HolderState, LoginSpot, LoginWorld, TownAnchor, WildSpot};
use rand::Rng;
use shared::ObjectGuid;
use sqlx::PgPool;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use world_core::bot_host::BotDispatchOp;
use world_core::config::ServerConfig;
use world_core::{Outgoing, Player, WorldHandle};

/// The `ai_playerbot_random_bots` event the familiar-faces memory is kept under: one row per
/// `(owner = human, bot)`, `value` = how many times the bot was placed around that human.
const AFFINITY_EVENT: &str = "affinity";

/// How many familiar faces are read back for one human.
const AFFINITY_LIMIT: i64 = 64;

/// Put a character that is about to log in at `spot`: a continent position, so any instance /
/// transport / elevator it logged out on is dropped, and the zone is re-derived from the terrain
/// when it enters the map. This is how a population bot logs in AT its spot instead of appearing
/// where it last stood and then teleporting (design D22).
fn place_for_login(player: &mut Player, spot: LoginSpot) {
    revive_for_login(player);
    player.position = world_core::entities::Position {
        map: spot.map_id,
        zone: 0,
        x: spot.x,
        y: spot.y,
        z: spot.z,
        orientation: spot.orientation,
    };
    player.instance_id = None;
    player.aboard = None;
    player.elevator = None;
}

/// Bring a bot that logged out dead back to life for a login at a fresh spot: a corpse left in an
/// old instance, or a ghost far from its body, makes no sense where it is placed now — and a dead
/// bot logged in to answer a group's need would join it dead (live R13: the tank stood as a ghost
/// while the run waited). Full health and mana (energy too, rage none), the ghost flag off, and the
/// body disowned; the caller drops the persisted corpse row ([`Player::corpse`] is what a map
/// rebuilds a corpse from). Returns whether the bot was dead.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
/// `RandomPlayerbotMgr::Refresh` (`if (sServerFacade.UnitIsDead(bot)) { bot->ResurrectPlayer(1.0f);
/// bot->SpawnCorpseBones(); ... }`)
fn revive_for_login(player: &mut Player) -> bool {
    let Some(alive) = revived(Vitals {
        health: player.health,
        max_health: player.max_health,
        power: player.power,
        max_power: player.max_power,
        flags: player.player_flags,
        class: player.class,
    }) else {
        return false;
    };
    player.health = alive.health;
    player.power = alive.power;
    player.player_flags = alive.flags;
    player.corpse = None;
    true
}

/// The part of a character [`revived`] reads and writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Vitals {
    health: u32,
    max_health: u32,
    power: u32,
    max_power: u32,
    flags: u32,
    class: u8,
}

/// `vitals` brought back by `ResurrectPlayer(1.0f)`, or `None` for a living character.
fn revived(vitals: Vitals) -> Option<Vitals> {
    use world_core::entities::{PLAYER_FLAGS_GHOST, PowerKind, power_kind};
    if vitals.health != 0 && vitals.flags & PLAYER_FLAGS_GHOST == 0 {
        return None;
    }
    Some(Vitals {
        health: vitals.max_health.max(1),
        power: match power_kind(vitals.class) {
            PowerKind::Rage => 0,
            PowerKind::Mana | PowerKind::Energy => vitals.max_power,
        },
        flags: vitals.flags & !PLAYER_FLAGS_GHOST,
        ..vitals
    })
}

/// Whether a logging-in bot's group is one nobody but random bots is in: `members` holds, for each
/// member of the bot's group(s) (the bot included), whether its account is a random-bot account. An
/// ungrouped bot (no rows) has nothing to leave. upstream:
/// classic/src/modules/PlayerBots/playerbot/PlayerbotMgr.cpp `PlayerbotHolder::OnBotLogin`
/// (`groupValid`: a member outside `IsInRandomAccountList` keeps the group)
fn group_left_behind(members: &[bool]) -> bool {
    !members.is_empty() && members.iter().all(|&random| random)
}

/// Current unix time in seconds, for the random-bot KV's change-time / TTL bookkeeping.
fn unix_now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

/// A logged-in bot's live handles, kept so it can be cleanly despawned.
struct LiveBot {
    /// The bot's object guid, passed to [`WorldHandle::logout`].
    guid: ObjectGuid,
    /// The sink task draining the bot's outbound packet channel.
    sink: JoinHandle<()>,
    /// Which login this entry is, so a sink ending one login never drops a later login's entry.
    id: u64,
}

/// Why [`HostLoginWorld::take_ready_holder`] could not hand over a pre-loaded character.
///
/// Split because the two cases have unrelated causes and unrelated fixes: `Absent` with a zero wait
/// is the login manager queueing a login for a bot it never sent a holder for, while `TimedOut` is
/// a database slow enough to blow a ten-second ceiling. One message covering both could name
/// neither.
enum HolderMiss {
    /// No slot existed. `waited_ms` is how long the poll had already spent — zero means the slot was
    /// missing from the very first look, which rules out "the load finished and something raced us".
    Absent { waited_ms: u32 },
    /// The slot stayed `Loading` past the ceiling; the stale slot has been dropped.
    TimedOut { waited_ms: u32 },
}

/// The async character pre-load slot for one guid.
enum HolderSlot {
    /// A `send_holder` load is in flight (`PlayerBots` `HolderState::Sent`).
    Loading,
    /// The character row finished loading and is awaiting `perform_login`
    /// (`PlayerBots` `HolderState::Received`).
    Ready(Box<Player>),
}

/// Shared state behind an `Arc` so spawned pre-load/sink tasks can hold their
/// own clone without borrowing the trait object.
struct Inner {
    world: WorldHandle,
    pool: PgPool,
    config: Arc<ServerConfig>,
    rt: Handle,
    /// guid → live bot handles (logged-in bots).
    live: Mutex<HashMap<u32, LiveBot>>,
    /// guid → pre-load slot (`send_holder`/`holder_state`/`clear_holder`).
    holders: Mutex<HashMap<u32, HolderSlot>>,
    /// The next [`LiveBot::id`].
    next_live_id: AtomicU64,
}

/// Native [`LoginWorld`] driving real bot logins through [`WorldHandle`].
///
/// Construct with [`HostLoginWorld::new`] on the bot-manager thread (see the
/// module docs for the threading contract), then hand `&self` to the ported
/// login manager worker.
#[derive(Clone)]
pub struct HostLoginWorld {
    inner: Arc<Inner>,
}

impl HostLoginWorld {
    /// Build a host bound to `world`, the character database `pool`, and the
    /// server `config` (for the rest-rate inputs to character loading). `rt`
    /// is a handle to the server runtime, used to drive the async login from
    /// the sync seam and to spawn the pre-load and sink tasks.
    #[must_use]
    pub fn new(world: WorldHandle, pool: PgPool, config: Arc<ServerConfig>, rt: Handle) -> Self {
        Self {
            inner: Arc::new(Inner {
                world,
                pool,
                config,
                rt,
                live: Mutex::new(HashMap::new()),
                holders: Mutex::new(HashMap::new()),
                next_live_id: AtomicU64::new(0),
            }),
        }
    }

    /// Wait for the async character holder for `guid` to finish loading, then take it. Returns `None`
    /// if no holder was ever sent (or it was cleared) or the load did not finish within the budget.
    ///
    /// Polls rather than holding the lock across the wait; the load task publishes `Ready` into the
    /// same map. Only ever called on the dedicated manager thread, where the blocking sleep is sound.
    fn take_ready_holder(&self, guid: u32) -> Result<Box<Player>, HolderMiss> {
        const POLL: std::time::Duration = std::time::Duration::from_millis(50);
        const MAX_WAITS: u32 = 200; // ~10s ceiling for a slow character load

        for waited in 0..MAX_WAITS {
            {
                let mut holders = self.inner.holders.lock();
                match holders.get(&guid) {
                    // Ready — remove and hand it to the caller.
                    Some(HolderSlot::Ready(_)) => {
                        return match holders.remove(&guid) {
                            Some(HolderSlot::Ready(player)) => Ok(player),
                            _ => Err(HolderMiss::Absent { waited_ms: 0 }),
                        };
                    }
                    // Still loading — release the lock and poll again (do NOT remove the slot, or the
                    // load task discards its result when it finds the slot gone).
                    Some(HolderSlot::Loading) => {}
                    // No slot at all. Either `send_holder` was never called for this guid, or the
                    // load task removed it after a failure (it logs its own warn/error when it
                    // does). Distinguished from a timeout because the two have completely different
                    // causes and the old message could name neither.
                    None => {
                        return Err(HolderMiss::Absent {
                            waited_ms: u32::from(u16::try_from(waited).unwrap_or(u16::MAX)) * 50,
                        });
                    }
                }
            }
            std::thread::sleep(POLL);
        }
        // Timed out — drop the stale slot so a later attempt can re-send.
        self.inner.holders.lock().remove(&guid);
        Err(HolderMiss::TimedOut {
            waited_ms: MAX_WAITS * 50,
        })
    }

    /// A random bot that logs in to a group nobody but random bots is in — the human it was grouped
    /// with left, or the realm emptied and every member was logged out with the group still standing —
    /// leaves it. Kept, such a group held the bot for good: it followed its offline leader ("Following
    /// Ugickonk (not on this map)") and, grouped, never queued at a meeting stone or answered an LFG
    /// call (the live meeting-stone-fill run: four of the five level-fitting Westfall bots sat in two
    /// stale queue groups, and the queue never filled). A group with a human in it — online or not —
    /// is kept: a human's party is never left behind its back.
    /// upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotMgr.cpp
    /// `PlayerbotHolder::OnBotLogin` (the `groupValid` scan, then `HandleGroupDisbandOpcode`
    /// with `PARTY_OP_LEAVE`)
    fn leave_group_left_behind(&self, guid: u32, player: ObjectGuid) {
        // Every member of every group the bot is in, and whether its account is a random-bot one
        // (`IsInRandomAccountList`).
        let sql = "SELECT m.player_guid, \
                          COALESCE(a.kind = 'bot' AND lower(a.username) LIKE lower($2) || '%', false) \
                   FROM vanilla.player_group_member m \
                   LEFT JOIN vanilla.character c ON c.guid = m.player_guid \
                   LEFT JOIN realm.account a ON a.id = c.account_id \
                   WHERE m.group_id IN \
                       (SELECT group_id FROM vanilla.player_group_member WHERE player_guid = $1)";
        let prefix = playerbot::config::get().random_bot_account_prefix.clone();
        let inner = &self.inner;
        let rows = inner.rt.block_on(async {
            // `player_group_member.player_guid` is a `bigint`.
            sqlx::query_as::<_, (i64, bool)>(sql)
                .bind(i64::from(guid))
                .bind(prefix)
                .fetch_all(&inner.pool)
                .await
        });
        match rows {
            Ok(rows) => {
                let random: Vec<bool> = rows.into_iter().map(|(_, random)| random).collect();
                if group_left_behind(&random) {
                    tracing::info!(guid, "bot left a group with no human in it at login");
                    inner
                        .world
                        .group(player, world_core::world::GroupRequest::Leave);
                }
            }
            Err(err) => tracing::error!(?err, guid, "reading the bot's group at login"),
        }
    }
}

impl LoginWorld for HostLoginWorld {
    fn query_candidates(&self, account_prefix: &str) -> Vec<BotCandidateInfo> {
        // Runtime query (not the `query!` macro) so the crate builds without a
        // live database to regenerate the offline `.sqlx` cache; the bot
        // population path is cold, so the small loss of compile-time checking
        // is acceptable here.
        // `guild_id` / `group_id` are LEFT-joined (0 when the bot is in neither): the `guild` and
        // `group` login criteria compare a candidate's affiliation against the online players', so
        // leaving them hardcoded at 0 made every bot look like it shared a guildless player's
        // (absent) guild and admitted the whole pool at once.
        // `priority` is Silvermoon's priority list (owner-0 `priority` rows): read once with the
        // pool, so a list change takes effect on the next world start.
        let sql = "SELECT c.account_id, c.guid, c.race, c.class, c.level, \
                          c.map, c.position_x, c.position_y, c.position_z, c.orientation, \
                          COALESCE(gm.guild_id, 0), COALESCE(pgm.group_id, 0), \
                          EXISTS (SELECT 1 FROM vanilla.ai_playerbot_random_bots r \
                                  WHERE r.owner = 0 AND r.bot = c.guid \
                                    AND r.event = 'priority' AND r.value <> 0) \
                   FROM vanilla.character c \
                   JOIN realm.account a ON a.id = c.account_id \
                   LEFT JOIN vanilla.guild_member gm ON gm.player_guid = c.guid \
                   LEFT JOIN vanilla.player_group_member pgm ON pgm.player_guid = c.guid \
                   WHERE a.kind = 'bot' AND lower(a.username) LIKE lower($1) || '%'";
        let inner = &self.inner;
        let rows = inner.rt.block_on(async {
            sqlx::query_as::<
                _,
                (
                    i32,
                    i32,
                    i16,
                    i16,
                    i16,
                    i32,
                    f32,
                    f32,
                    f32,
                    f32,
                    i32,
                    i32,
                    bool,
                ),
            >(sql)
            .bind(account_prefix)
            .fetch_all(&inner.pool)
            .await
        });
        match rows {
            Ok(rows) => rows
                .into_iter()
                .map(
                    |(
                        account_id,
                        guid,
                        race,
                        class,
                        level,
                        map,
                        x,
                        y,
                        z,
                        o,
                        guild_id,
                        group_id,
                        priority,
                    )| BotCandidateInfo {
                        account_id: u32::try_from(account_id).unwrap_or(0),
                        guid: u32::try_from(guid).unwrap_or(0),
                        race: u8::try_from(race).unwrap_or(0),
                        cls: u8::try_from(class).unwrap_or(0),
                        level: u32::try_from(level).unwrap_or(0),
                        is_online: false,
                        total_played_time: 0,
                        map_id: u32::try_from(map).unwrap_or(0),
                        x,
                        y,
                        z,
                        o,
                        guild_id: u32::try_from(guild_id).unwrap_or(0),
                        group_id: u32::try_from(group_id).unwrap_or(0),
                        priority,
                    },
                )
                .collect(),
            Err(err) => {
                tracing::error!(?err, "querying bot login candidates");
                Vec::new()
            }
        }
    }

    fn send_holder(&self, account: u32, guid: u32) -> bool {
        // Mark the slot loading before spawning so a fast load can't be
        // overwritten back to `Loading`; the load task only publishes its
        // result while the slot is still `Loading` (a `clear_holder` in the
        // meantime cancels it).
        self.inner.holders.lock().insert(guid, HolderSlot::Loading);
        let inner = Arc::clone(&self.inner);
        inner.rt.spawn({
            let inner = Arc::clone(&inner);
            async move {
                let loot_store = inner.world.loot_store().await;
                let loaded = world_core::entities::load(
                    &inner.pool,
                    account,
                    guid,
                    &inner.config.rate.rest,
                    &loot_store,
                )
                .await;
                // A character on a player account (always-online) rather than the random-bot pool.
                // A failed read counts as the player's: their talents are then left alone too.
                let owned = sqlx::query_scalar::<_, bool>(
                    "SELECT kind <> 'bot' FROM realm.account WHERE id = $1",
                )
                .bind(i32::try_from(account).unwrap_or(0))
                .fetch_optional(&inner.pool)
                .await
                .map_or(true, |kind| kind.unwrap_or(true));
                let mut holders = inner.holders.lock();
                if !matches!(holders.get(&guid), Some(HolderSlot::Loading)) {
                    return; // cleared while loading — discard.
                }
                match loaded {
                    Ok(Some(mut player)) => {
                        // Mark it a server-side bot so the map task registers it with its in-map
                        // host on entry (and skips it from real-client-only paths).
                        player.is_bot = true;
                        player.owned_character = owned;
                        holders.insert(guid, HolderSlot::Ready(Box::new(player)));
                    }
                    Ok(None) => {
                        tracing::warn!(guid, "bot character not found for login holder");
                        holders.remove(&guid);
                    }
                    Err(err) => {
                        tracing::error!(?err, guid, "loading bot character for login holder");
                        holders.remove(&guid);
                    }
                }
            }
        });
        true
    }

    fn holder_state(&self, guid: u32) -> HolderState {
        match self.inner.holders.lock().get(&guid) {
            None => HolderState::Empty,
            Some(HolderSlot::Loading) => HolderState::Sent,
            Some(HolderSlot::Ready(_)) => HolderState::Received,
        }
    }

    fn clear_holder(&self, guid: u32) {
        self.inner.holders.lock().remove(&guid);
    }

    fn random_mgr_get_value(&self, guid: u32, key: &str) -> u32 {
        // DB-backed (owner 0 = the manager's own per-bot store). Runtime query, not the
        // `query!` macro, so the crate builds without a live DB to regenerate the offline cache;
        // the random-mgr KV is a cold path. Sound only off a Tokio worker — see the threading
        // contract; the manager runs on its dedicated thread.
        let inner = &self.inner;
        let sql = "SELECT value, last_change_time, valid_in \
                   FROM vanilla.ai_playerbot_random_bots \
                   WHERE owner = 0 AND bot = $1 AND event = $2";
        let row = inner.rt.block_on(async {
            sqlx::query_as::<_, (i64, i64, i64)>(sql)
                .bind(i64::from(guid))
                .bind(key)
                .fetch_optional(&inner.pool)
                .await
        });
        match row {
            Ok(Some((value, last_change, valid_in))) => {
                // A TTL'd row past its window reads as unset (0). upstream: GetValue's expiry check.
                if valid_in > 0 && unix_now().saturating_sub(last_change) > valid_in {
                    0
                } else {
                    u32::try_from(value).unwrap_or(0)
                }
            }
            Ok(None) => 0,
            Err(err) => {
                tracing::error!(?err, guid, key, "reading random-bot KV");
                0
            }
        }
    }

    fn random_mgr_set_value(&self, guid: u32, key: &str, value: u32, valid_in_s: i32) {
        let inner = &self.inner;
        let sql = "INSERT INTO vanilla.ai_playerbot_random_bots \
                       (owner, bot, event, value, last_change_time, valid_in) \
                   VALUES (0, $1, $2, $3, $4, $5) \
                   ON CONFLICT (owner, bot, event) DO UPDATE SET \
                       value = EXCLUDED.value, \
                       last_change_time = EXCLUDED.last_change_time, \
                       valid_in = EXCLUDED.valid_in";
        let result = inner.rt.block_on(async {
            sqlx::query(sql)
                .bind(i64::from(guid))
                .bind(key)
                .bind(i64::from(value))
                .bind(unix_now())
                .bind(i64::from(valid_in_s.max(0)))
                .execute(&inner.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, guid, key, "writing random-bot KV");
        }
    }

    fn players_level(&self) -> u32 {
        // Real-player average level gates random-bot levels in the population
        // policy (Phase G). A single static bot loads at its own row's level,
        // so a fixed vanilla cap is a safe placeholder until Phase G reads the
        // live online roster.
        60
    }

    fn max_online_bot_count(&self) -> u32 {
        // The ceiling on online random bots: the population model's `cap` when it runs (its
        // per-human target sits under this), else `[playerbots.random_bots].max_random_bots`.
        // upstream: `PlayerBotLoginMgr::GetMaxOnlineBotCount` -> maxRandomBots.
        let cfg = playerbot::config::get();
        if cfg.population.enabled {
            cfg.population.cap
        } else {
            cfg.max_random_bots
        }
    }

    fn online_bots(&self) -> Vec<u32> {
        // The live online-bot roster the maps keep in the registry directory — the ground truth the
        // login manager reconciles its pool against each tick. Sound off this (non-Tokio) manager
        // thread, same as `perform_login`. upstream: `PlayerBotLoginMgr::UpdateOnlineBots`.
        self.inner.rt.block_on(self.inner.world.online_bot_guids())
    }

    fn bot_in_battleground(&self, guid: u32) -> bool {
        // The running-battleground set is owned by the world-registry loop (cross-map); ask it, the
        // same seam the population manager's logout gate uses. Sound off this (non-Tokio) manager
        // thread, same as `online_bots` above. upstream: `Player::InBattleGround`.
        let player = ObjectGuid::from_high_counter(shared::HighGuid::Player, guid);
        self.inner
            .rt
            .block_on(self.inner.world.bot_in_battleground(player))
    }

    fn world_max_level(&self) -> u32 {
        60
    }

    fn database_delay_ms(&self) -> u32 {
        // No DB worker-queue backpressure is modelled yet; report no delay so
        // the manager never throttles its holder bursts.
        0
    }

    fn database_ping(&self) {}

    fn perform_login(&self, guid: u32) -> bool {
        self.perform_login_at(guid, None)
    }

    fn relocate_bot(&self, guid: u32, spot: LoginSpot) -> bool {
        // The world-side teleport gate refuses a relocation a human could see (either end), a dead
        // bot and a bot claimed by a human, so this only asks.
        self.inner.world.dispatch_bot(
            guid,
            BotDispatchOp::Teleport {
                map_id: spot.map_id,
                x: spot.x,
                y: spot.y,
                z: spot.z,
                orientation: spot.orientation,
            },
        );
        true
    }

    fn answer_group_need(&self, bot: u32, need: &playerbot_world::GroupNeedOrder) {
        // The bot's map runs its `need <role>` answer for the human it was logged in for.
        self.inner.world.dispatch_bot(
            bot,
            BotDispatchOp::AnswerGroupNeed(world_core::bot_host::AnsweredNeed {
                human: need.human,
                role: need.role,
                area_id: need.area_id,
                via_queue: need.via_queue,
            }),
        );
    }

    fn wild_spots(
        &self,
        map_id: u32,
        x: f32,
        y: f32,
        min_yards: f32,
        max_yards: f32,
        limit: u32,
    ) -> Vec<WildSpot> {
        // Teleport-cache rows (a lootable spawn per level whose mid-level sits in the window below
        // it — `PrepareTeleportCache`) in the ground ring around the human. Runtime query, like
        // the rest of this cold path; sound off a Tokio worker (the login worker thread).
        let sql = "SELECT level, x, y, z FROM vanilla.ai_playerbot_tele_cache \
                   WHERE map_id = $1 \
                     AND ((x - $2) * (x - $2) + (y - $3) * (y - $3)) BETWEEN $4 AND $5 \
                   ORDER BY random() LIMIT $6";
        let inner = &self.inner;
        let rows = inner.rt.block_on(async {
            sqlx::query_as::<_, (i16, f32, f32, f32)>(sql)
                .bind(i32::try_from(map_id).unwrap_or(0))
                .bind(x)
                .bind(y)
                .bind(f64::from(min_yards) * f64::from(min_yards))
                .bind(f64::from(max_yards) * f64::from(max_yards))
                .bind(i64::from(limit))
                .fetch_all(&inner.pool)
                .await
        });
        match rows {
            Ok(rows) => rows
                .into_iter()
                .map(|(level, x, y, z)| WildSpot {
                    level: u32::try_from(level).unwrap_or(0),
                    spot: LoginSpot {
                        map_id,
                        x,
                        y,
                        z,
                        orientation: 0.0,
                    },
                })
                .collect(),
            Err(err) => {
                tracing::error!(?err, map_id, "reading wild spots for the population model");
                Vec::new()
            }
        }
    }

    fn town_anchors(
        &self,
        map_id: u32,
        x: f32,
        y: f32,
        max_yards: f32,
        team: u32,
    ) -> Vec<TownAnchor> {
        crate::travel::town_anchors(map_id, x, y, max_yards, team)
            .into_iter()
            .map(|(ax, ay, az)| TownAnchor {
                spot: LoginSpot {
                    map_id,
                    x: ax,
                    y: ay,
                    z: az,
                    orientation: 0.0,
                },
            })
            .collect()
    }

    fn zone_team_at(&self, map_id: u32, x: f32, y: f32) -> playerbot_world::ZoneTeam {
        crate::area_team::zone_team_at(map_id, x, y)
    }

    fn load_affinity(&self, human: u32) -> Vec<(u32, u32)> {
        let sql = "SELECT bot, value FROM vanilla.ai_playerbot_random_bots \
                   WHERE owner = $1 AND event = $2 ORDER BY value DESC LIMIT $3";
        let inner = &self.inner;
        let rows = inner.rt.block_on(async {
            sqlx::query_as::<_, (i64, i64)>(sql)
                .bind(i64::from(human))
                .bind(AFFINITY_EVENT)
                .bind(AFFINITY_LIMIT)
                .fetch_all(&inner.pool)
                .await
        });
        match rows {
            Ok(rows) => rows
                .into_iter()
                .map(|(bot, value)| {
                    (
                        u32::try_from(bot).unwrap_or(0),
                        u32::try_from(value).unwrap_or(0),
                    )
                })
                .collect(),
            Err(err) => {
                tracing::error!(?err, human, "reading the familiar-faces memory");
                Vec::new()
            }
        }
    }

    fn record_affinity(&self, human: u32, bot: u32) {
        let sql = "INSERT INTO vanilla.ai_playerbot_random_bots \
                       (owner, bot, event, value, last_change_time, valid_in) \
                   VALUES ($1, $2, $3, 1, $4, 0) \
                   ON CONFLICT (owner, bot, event) DO UPDATE SET \
                       value = vanilla.ai_playerbot_random_bots.value + 1, \
                       last_change_time = EXCLUDED.last_change_time";
        let inner = &self.inner;
        let result = inner.rt.block_on(async {
            sqlx::query(sql)
                .bind(i64::from(human))
                .bind(i64::from(bot))
                .bind(AFFINITY_EVENT)
                .bind(unix_now())
                .execute(&inner.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, human, bot, "writing the familiar-faces memory");
        }
    }

    fn perform_login_at(&self, guid: u32, spot: Option<LoginSpot>) -> bool {
        // The holder load (`send_holder`) is async, and the manager dispatches the login in the same
        // tick it sent the holder, so the slot is usually still `Loading` here. Wait for it to finish
        // rather than dropping the in-flight load. Sound because `perform_login` runs on the dedicated
        // manager thread (never a Tokio worker) — see the threading contract.
        let player = match self.take_ready_holder(guid) {
            Ok(player) => player,
            // Two very different failures, so they get two different messages. `Absent` with
            // `waited_ms = 0` means the login manager queued a login for a bot it never sent a
            // holder for — a sequencing bug in the manager, not a slow database.
            Err(HolderMiss::Absent { waited_ms }) => {
                tracing::warn!(
                    guid,
                    waited_ms,
                    "perform_login: no holder slot for this bot — it was never sent, or its load \
                     failed and removed it (that path logs its own error)"
                );
                return false;
            }
            Err(HolderMiss::TimedOut { waited_ms }) => {
                tracing::warn!(
                    guid,
                    waited_ms,
                    "perform_login: holder still loading after the ceiling; dropped the stale slot \
                     so a later attempt can re-send"
                );
                return false;
            }
        };
        let mut player = player;
        if let Some(spot) = spot {
            let was_dead = player.health == 0
                || player.player_flags & world_core::entities::PLAYER_FLAGS_GHOST != 0;
            place_for_login(&mut player, spot);
            if was_dead {
                // `SpawnCorpseBones`: the body it left is disowned; drop its persisted row so the
                // old map does not rebuild it.
                let counter = player.guid.counter();
                let pool = self.inner.pool.clone();
                if let Err(err) = self.inner.rt.block_on(async move {
                    world_core::entities::delete_corpse(&pool, counter).await
                }) {
                    tracing::warn!(guid, ?err, "dropping a revived bot's old corpse");
                }
                tracing::info!(
                    guid,
                    "a bot that logged out dead is revived at its login spot"
                );
            }
        }
        let player_guid = player.guid;
        let (session_tx, session_rx) =
            world_core::session_channel::session_channel(player.account_id, "bot");
        // Bridge the sync seam to the async world login. Sound only off a Tokio
        // worker thread — see the module's threading contract.
        let map = self
            .inner
            .rt
            .block_on(self.inner.world.login(*player, session_tx));
        if map.is_none() {
            tracing::error!(guid, "world login failed for bot (registry gone?)");
            return false;
        }
        // Sink: drain everything the world sends this bot. A real client pumps these packets to its
        // socket; the bot has none, so they are dropped — EXCEPT a far-teleport completion. A
        // cross-map teleport (a warlock ritual accept, the `summon` command, following a master
        // through an instance portal) leaves the source map via `teleport_player_far`, which removes
        // the bot and hands us its `Player` (already positioned at the destination) as
        // `Outgoing::TransferToMap`. A real client finishes the hop with `MSG_MOVE_WORLDPORT_ACK` →
        // `complete_worldport` → `WorldHandle::login`; the bot has no client, so we complete it here
        // by re-logging the in-memory player onto the destination map with a fresh sink channel (the
        // destination map's host re-adopts it via `bot_entered`). Without this the bot would leave
        // the source map and never arrive — it would simply vanish from the world.
        //
        // A `Disconnect` ends the bot's session: its owner is logging that character in, and the world
        // has already logged the bot out (`WorldHandle::hand_character_to_player`). The sink drops
        // the bot from the live roster so no later logout of this guid reaches the owner's session.
        let world = self.inner.world.clone();
        let inner = Arc::clone(&self.inner);
        let id = self.inner.next_live_id.fetch_add(1, Ordering::Relaxed);
        let sink = self.inner.rt.spawn(async move {
            let mut rx = session_rx;
            while let Some(message) = rx.recv().await {
                let player = match message {
                    Outgoing::TransferToMap { player } => player,
                    Outgoing::Disconnect => {
                        let mut live = inner.live.lock();
                        if live.get(&guid).is_some_and(|bot| bot.id == id) {
                            live.remove(&guid);
                        }
                        tracing::info!(guid, "bot session ended: its owner logged it in");
                        break;
                    }
                    _ => continue,
                };
                let (next_tx, next_rx) =
                    world_core::session_channel::session_channel(player.account_id, "bot");
                if world.login(*player, next_tx).await.is_none() {
                    // The registry is gone (or refused the entry): the bot is out of the world.
                    break;
                }
                rx = next_rx;
            }
        });
        self.inner.live.lock().insert(
            guid,
            LiveBot {
                guid: player_guid,
                sink,
                id,
            },
        );
        // Stamp the random-bot manager's in-world timer (`add`) with a random in-world duration so its
        // population loop treats this freshly-added bot as valid and keeps it online until the time
        // elapses, then logs it out and re-adds it later. Without this the loop reads `add == 0` for a
        // just-logged-in bot and (with the default `timedLogout` on, `asyncBotLogin` off) logs it
        // straight back out of the world directory — leaving the bot ticking on its map but absent
        // from `online`, so `/who` never lists it. The population login is split out into this worker,
        // so the upstream single manager's "set `add` when I log a bot in" must happen here.
        // upstream: `RandomPlayerbotMgr::ProcessBots` — `SetEventValue(bot, "add", 1,
        // urand(MinRandomBotInWorldTime, MaxRandomBotInWorldTime))`.
        let bot_cfg = playerbot::config::get();
        let (min_ttl, max_ttl) = (
            bot_cfg.min_random_bot_in_world_time,
            bot_cfg.max_random_bot_in_world_time,
        );
        let in_world_ttl = rand::rng().random_range(min_ttl..=max_ttl.max(min_ttl));
        self.random_mgr_set_value(
            guid,
            "add",
            1,
            i32::try_from(in_world_ttl).unwrap_or(i32::MAX),
        );
        tracing::info!(guid, "bot logged in");
        self.leave_group_left_behind(guid, player_guid);
        true
    }

    fn perform_logout(&self, guid: u32) -> bool {
        let Some(bot) = self.inner.live.lock().remove(&guid) else {
            return false;
        };
        self.inner.world.logout(bot.guid);
        bot.sink.abort();
        tracing::info!(guid, "bot logged out");
        true
    }

    fn log_debug(&self, msg: &str) {
        tracing::debug!(target: "playerbot", message = msg);
    }
}

#[cfg(test)]
mod tests {
    use super::{Vitals, group_left_behind, revived};

    /// R13: a bot that logged out dead (a corpse, or a ghost) is revived for a login at a fresh
    /// spot — full health and mana, no rage, the ghost flag off — and a living one is left alone.
    #[test]
    fn a_bot_that_logged_out_dead_logs_in_alive() {
        let ghost = Vitals {
            health: 1,
            max_health: 900,
            power: 0,
            max_power: 1000,
            flags: 0x10 | 0x20,
            class: 1,
        };
        let alive = revived(ghost).expect("a ghost is revived");
        assert_eq!((alive.health, alive.power, alive.flags), (900, 0, 0x20));
        let corpse = Vitals {
            health: 0,
            flags: 0,
            class: 5,
            ..ghost
        };
        let alive = revived(corpse).expect("a corpse is revived");
        assert_eq!(
            (alive.health, alive.power),
            (900, 1000),
            "a priest's mana is full"
        );
        let living = Vitals {
            health: 300,
            flags: 0,
            ..ghost
        };
        assert_eq!(revived(living), None);
    }

    /// A bot logging in to a group of random bots only (its human left, or the realm emptied with
    /// the group standing) leaves it; one with any other member — a human, online or not — keeps it.
    #[test]
    fn a_bot_leaves_a_group_with_no_human_in_it_at_login() {
        assert!(group_left_behind(&[true, true, true]), "random bots only");
        assert!(
            !group_left_behind(&[true, false, true]),
            "a human member keeps the group"
        );
        assert!(!group_left_behind(&[]), "not grouped: nothing to leave");
    }
}
