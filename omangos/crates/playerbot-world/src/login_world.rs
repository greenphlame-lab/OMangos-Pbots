//! `LoginWorld` — the module-level interface the bot login queue worker
//! uses to talk to `CMaNGOS`.
//!
//! Unlike [`World`](crate::World) which is per-bot, `LoginWorld` is shared
//! across all candidate bots: it owns the random-bot candidate enumeration,
//! the async holder lifecycle, the `RandomPlayerbotMgr` KV store, and the
//! actual login/logout dispatch. Separating it from `World` keeps the
//! per-bot trait focused on per-bot semantics and lets the login worker
//! thread carry a single `LoginWorld` handle instead of a per-bot vtable.
//!
//! The production implementation lives in `playerbot-host` (over the world
//! registry and login path); [`MockLoginWorld`] — feature-gated under `mock` —
//! is the fixture-backed impl used by the `crates/playerbot` login tests.

use crate::{BotCandidateInfo, ZoneTeam};

/// Where the population model logs a bot in (or re-places it): a continent position, out of every
/// human's sight. The bot is put here BEFORE it enters the world, so nobody sees it arrive — the
/// "log in AT the spot, never a visible teleport" rule (design D22).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LoginSpot {
    /// Map id (a continent).
    pub map_id: u32,
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z (a spawn's ground height).
    pub z: f32,
    /// Facing, radians.
    pub orientation: f32,
}

/// One zone-appropriate wild spot near a human: a teleport-cache row (a lootable creature spawn
/// whose mid-level sits in the level window below `level`), so a bot of exactly `level` fits there
/// (design D21). upstream: one entry of `RandomPlayerbotMgr::locsPerLevelCache[level]`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WildSpot {
    /// The bot level this row is cached for.
    pub level: u32,
    /// Where.
    pub spot: LoginSpot,
}

/// One town anchor near a human: an innkeeper, flight master, auctioneer or banker that does not
/// attack the asking team — the places a town bot stands (design D22).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TownAnchor {
    /// Where the NPC stands.
    pub spot: LoginSpot,
}

/// Mirrors the C `PLAYERBOT_HOLDER_*` constants with named variants.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum HolderState {
    #[default]
    Empty,
    Sent,
    Received,
}

impl HolderState {
    /// Decode from the raw u8 returned by `get_holder_state`. Unknown
    /// values map to [`HolderState::Empty`] — the safest fallback since
    /// `Empty` causes the login queue to try again later.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Sent,
            2 => Self::Received,
            _ => Self::Empty,
        }
    }
}

/// Abstract interface the login worker uses to reach `CMaNGOS`.
///
/// Every method is callable from the worker thread except
/// [`perform_login`](LoginWorld::perform_login) and
/// [`perform_logout`](LoginWorld::perform_logout), which mutate map state
/// and must be dispatched on the main thread. The worker forwards those
/// as commands via an `mpsc::channel`; the main thread's
/// `playerbot_login_update` entry point drains the channel and calls them
/// on a `LoginWorld` it owns directly.
pub trait LoginWorld: Send + Sync {
    /// Scan random-bot accounts whose username begins with `account_prefix`
    /// (case-insensitively) and return every matching character row.
    ///
    /// Called once after startup and then at most once per worker loop
    /// iteration when the pool needs refreshing.
    fn query_candidates(&self, account_prefix: &str) -> Vec<BotCandidateInfo>;

    /// Kick off the async `DelayQueryHolder` for `(account, guid)`.
    /// Returns `true` if the request was queued, `false` on immediate
    /// failure (e.g. the database is not reachable). The bridge tracks
    /// holders internally keyed on `guid`; the worker polls
    /// [`holder_state`](LoginWorld::holder_state) until the holder
    /// arrives.
    fn send_holder(&self, account: u32, guid: u32) -> bool;

    /// Read the current holder state for `guid`.
    fn holder_state(&self, guid: u32) -> HolderState;

    /// Discard the holder for `guid` — used when the login queue resets
    /// a bot's state or the holder has been consumed by `perform_login`.
    fn clear_holder(&self, guid: u32);

    /// `RandomPlayerbotMgr::GetValue` — thin FFI passthrough.
    fn random_mgr_get_value(&self, guid: u32, key: &str) -> u32;

    /// `RandomPlayerbotMgr::SetValue` — thin FFI passthrough. `valid_in_s`
    /// matches the C++ overload; pass `-1` for "use default".
    fn random_mgr_set_value(&self, guid: u32, key: &str, value: u32, valid_in_s: i32);

    /// Current average level of online real players (used to cap the
    /// random bot level).
    fn players_level(&self) -> u32;

    /// Current target bot population (from
    /// `RandomPlayerbotMgr::GetValue(0, "bot_count")`).
    fn max_online_bot_count(&self) -> u32;

    /// The low guids of bots ACTUALLY online in the world right now. The login manager reconciles its
    /// in-memory candidate pool against this set at the top of every tick — the port of
    /// `PlayerBotLoginMgr::UpdateOnlineBots` — so a bot the random-population manager logged out on its
    /// in-world timer is seen as offline again and re-becomes a login candidate. Without this the pool
    /// drifts to "everyone still online", the manager believes it is at target, and it stops refilling
    /// — the population then drains to zero and never recovers. Default empty for mocks that drive the
    /// pool's `login_state` directly.
    fn online_bots(&self) -> Vec<u32> {
        Vec::new()
    }

    /// Whether `guid` is standing inside a battleground that is still being fought. Consulted only
    /// on the population-pressure logout path, which passes such a bot over and evicts a different
    /// one instead.
    ///
    /// **This has no counterpart in the reference.** `PlayerbotLoginMgr.cpp` contains no
    /// `BattleGround` reference at all — upstream's login manager will happily evict a bot out of a
    /// running match. It is guarded here by maintainer decision (2026-08-03), the same decision
    /// already recorded on the population manager's logout gate in `step_bot_lifecycle`: this
    /// port's battleground holds a logged-out participant's slot for `MAX_OFFLINE_TIME` and then
    /// stamps `AT_LOGIN_ADD_BG_DESERTER` on them, so an eviction costs the bot the deserter debuff
    /// and locks it out of the very queues it exists to fill.
    ///
    /// Defaults to `false`: only the native world can see the registry's battleground state, and a
    /// headless mock has no battlegrounds at all.
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
    /// `RandomPlayerbotMgr::ProcessBot(Player*)` (`if (player->InBattleGround()) return false;`,
    /// `:2295`) — borrowed from there; `PlayerbotLoginMgr` has no such guard.
    fn bot_in_battleground(&self, _guid: u32) -> bool {
        false
    }

    /// `sWorld.getConfig(CONFIG_UINT32_MAX_PLAYER_LEVEL)`. Exposed
    /// through the vtable because we can't reach the `CMaNGOS` global
    /// directly from Rust.
    fn world_max_level(&self) -> u32;

    /// Current `CharacterDatabase` delay in milliseconds — the legacy
    /// queue uses this to back off from `SendHolder` bursts.
    fn database_delay_ms(&self) -> u32;

    /// Send an async `select 1` ping — the legacy queue issues this
    /// before its holder burst so `GetDatabaseDelay` sees an up-to-date
    /// value.
    fn database_ping(&self);

    /// Dispatch the actual login for `guid`. Main-thread only.
    fn perform_login(&self, guid: u32) -> bool;

    /// Dispatch the login for `guid` with the character placed at `spot` first (when given), so it
    /// enters the world there rather than where it last logged out. Main-thread only. The default
    /// ignores the spot, for worlds that cannot relocate a character before entry.
    fn perform_login_at(&self, guid: u32, spot: Option<LoginSpot>) -> bool {
        let _ = spot;
        self.perform_login(guid)
    }

    /// Move an online bot to `spot` (a relocation the world refuses when a human could see the bot
    /// leave or arrive). Returns whether the request was sent. Default `false`: a mock without a
    /// world has nowhere to send it.
    fn relocate_bot(&self, _guid: u32, _spot: LoginSpot) -> bool {
        false
    }

    /// Zone-appropriate wild spots on `map_id` between `min_yards` and `max_yards` (ground distance)
    /// of `(x, y)`, every level mixed, at most `limit`, in random order. Default empty.
    fn wild_spots(
        &self,
        _map_id: u32,
        _x: f32,
        _y: f32,
        _min_yards: f32,
        _max_yards: f32,
        _limit: u32,
    ) -> Vec<WildSpot> {
        Vec::new()
    }

    /// Town anchors (innkeeper / flight master / auctioneer / banker) on `map_id` within
    /// `max_yards` of `(x, y)` that are not hostile to `team` (`0` Alliance, `1` Horde), nearest
    /// first. Default empty.
    fn town_anchors(
        &self,
        _map_id: u32,
        _x: f32,
        _y: f32,
        _max_yards: f32,
        _team: u32,
    ) -> Vec<TownAnchor> {
        Vec::new()
    }

    /// Whose land `(x, y)` on `map_id` is — the `AreaTable` team of the zone the terrain puts it in
    /// ([`ZoneTeam::of`]). A bot is only ever placed on its own side's land or contested land, and the
    /// wild around a human standing in the other side's zone is filled with that zone's own side.
    /// Default [`ZoneTeam::Contested`]: a world without terrain knows no sides.
    fn zone_team_at(&self, _map_id: u32, _x: f32, _y: f32) -> ZoneTeam {
        ZoneTeam::Contested
    }

    /// The bots `human` has met before (familiar faces) with how often, most familiar first.
    /// Persisted across sessions. Default empty.
    fn load_affinity(&self, _human: u32) -> Vec<(u32, u32)> {
        Vec::new()
    }

    /// Remember that `bot` was placed around `human` once more (the familiar-faces memory).
    /// Default no-op.
    fn record_affinity(&self, _human: u32, _bot: u32) {}

    /// Have the online bot `bot`, logged in for `need`, answer it (it runs `need <role>` for the
    /// human, design D26 "spawn on demand"). Main-thread only. Default no-op.
    fn answer_group_need(&self, _bot: u32, _need: &GroupNeedOrder) {}

    /// Dispatch the actual logout for `guid`. Main-thread only.
    fn perform_logout(&self, guid: u32) -> bool;

    /// Forward a debug line to the C++ log sink (used when
    /// `PlayerBotLoginMgr::debug` is on). The default implementation
    /// does nothing so mocks don't have to care.
    fn log_debug(&self, _msg: &str) {}
}

/// A role a human's group lacks that no online bot could fill: the population manager logs in an
/// offline bot of that role, inside the level window, near the human and out of sight, and once it
/// is in the world it answers (design D26 "spawn on demand").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupNeedOrder {
    /// The human (raw guid).
    pub human: u64,
    /// The LFG role bit wanted.
    pub role: u8,
    /// Lowest level that fits.
    pub min_level: u32,
    /// Highest level that fits.
    pub max_level: u32,
    /// The human's side (`true` Alliance).
    pub alliance: bool,
    /// Where the human stood: map.
    pub map_id: u32,
    /// x.
    pub x: f32,
    /// y.
    pub y: f32,
    /// z.
    pub z: f32,
    /// The dungeon named (`meetingstone.areaID`), `0` for none.
    pub area_id: u32,
    /// The bot fills the meeting-stone queue the human waits in (it queues for `area_id`) rather
    /// than joining the human's party.
    pub via_queue: bool,
}

#[cfg(any(test, feature = "mock"))]
pub use mock_impl::{MockLoginEvent, MockLoginWorld};

#[cfg(any(test, feature = "mock"))]
mod mock_impl {
    use super::{
        BotCandidateInfo, GroupNeedOrder, HolderState, LoginSpot, LoginWorld, TownAnchor, WildSpot,
        ZoneTeam,
    };
    use parking_lot::Mutex;
    use std::collections::HashMap;

    /// An event recorded by [`MockLoginWorld`]. Tests assert on the
    /// event list after running the login queue to verify transitions.
    #[derive(Clone, Debug, PartialEq)]
    pub enum MockLoginEvent {
        SendHolder {
            account: u32,
            guid: u32,
        },
        ClearHolder(u32),
        SetValue {
            guid: u32,
            key: String,
            value: u32,
            valid_in_s: i32,
        },
        DatabasePing,
        PerformLogin(u32),
        /// A login with a placement spot (`perform_login_at` with `Some`).
        PerformLoginAt(u32, LoginSpot),
        PerformLogout(u32),
        Relocate(u32, LoginSpot),
        /// `answer_group_need` — the bot was told to answer `need`.
        AnswerGroupNeed(u32, GroupNeedOrder),
        RecordAffinity {
            human: u32,
            bot: u32,
        },
        Debug(String),
    }

    #[derive(Default)]
    struct MockState {
        candidates: Vec<BotCandidateInfo>,
        holder_states: HashMap<u32, HolderState>,
        values: HashMap<(u32, String), u32>,
        players_level: u32,
        max_online_bot_count: u32,
        world_max_level: u32,
        database_delay_ms: u32,
        logins: HashMap<u32, bool>,
        logouts: HashMap<u32, bool>,
        events: Vec<MockLoginEvent>,
        online_bots: Vec<u32>,
        in_battleground: std::collections::HashSet<u32>,
        wild_spots: Vec<WildSpot>,
        town_anchors: Vec<TownAnchor>,
        affinity: HashMap<u32, Vec<(u32, u32)>>,
        zone_teams: Vec<ZoneBox>,
    }

    /// One mock zone: a box on a map and whose land it is.
    #[derive(Clone, Copy)]
    struct ZoneBox {
        map_id: u32,
        x: (f32, f32),
        y: (f32, f32),
        team: ZoneTeam,
    }

    /// Fixture-backed [`LoginWorld`] impl for unit/integration tests.
    ///
    /// Thread-safe (`Send + Sync`) by internal `Mutex`; tests that spawn
    /// the login worker thread can share a single `Arc<MockLoginWorld>`.
    #[derive(Default)]
    pub struct MockLoginWorld {
        state: Mutex<MockState>,
    }

    impl MockLoginWorld {
        #[must_use]
        pub fn new() -> Self {
            Self::default()
        }

        /// Replace the fixture candidate list.
        pub fn set_candidates(&self, rows: Vec<BotCandidateInfo>) {
            self.state.lock().candidates = rows;
        }

        /// Seed a holder state for `guid`. Unknown guids return
        /// [`HolderState::Empty`] on query.
        pub fn set_holder_state(&self, guid: u32, state: HolderState) {
            self.state.lock().holder_states.insert(guid, state);
        }

        /// Seed a KV entry.
        pub fn set_value(&self, guid: u32, key: &str, value: u32) {
            self.state
                .lock()
                .values
                .insert((guid, key.to_string()), value);
        }

        /// Set the fake `players_level()` return value.
        pub fn set_players_level(&self, lvl: u32) {
            self.state.lock().players_level = lvl;
        }

        /// Set the fake `max_online_bot_count()` return value.
        pub fn set_max_online_bot_count(&self, n: u32) {
            self.state.lock().max_online_bot_count = n;
        }

        /// Set the fake `online_bots()` roster the login manager reconciles its pool against.
        pub fn set_online_bots(&self, guids: Vec<u32>) {
            self.state.lock().online_bots = guids;
        }

        /// Put `guid` inside a running battleground (so `bot_in_battleground` returns `true`).
        pub fn set_in_battleground(&self, guid: u32) {
            self.state.lock().in_battleground.insert(guid);
        }

        /// Seed the wild spots `wild_spots` answers from (filtered by map and distance band).
        pub fn set_wild_spots(&self, spots: Vec<WildSpot>) {
            self.state.lock().wild_spots = spots;
        }

        /// Seed the town anchors `town_anchors` answers from (filtered by map and range; the mock
        /// treats every anchor as friendly to both teams).
        pub fn set_town_anchors(&self, anchors: Vec<TownAnchor>) {
            self.state.lock().town_anchors = anchors;
        }

        /// Make the box `x` × `y` (inclusive bounds) on `map_id` the land of `team` for
        /// `zone_team_at`; the first box holding a point wins, a point in none is contested.
        pub fn set_zone_team(&self, map_id: u32, x: (f32, f32), y: (f32, f32), team: ZoneTeam) {
            self.state
                .lock()
                .zone_teams
                .push(ZoneBox { map_id, x, y, team });
        }

        /// Seed the familiar-faces memory `load_affinity` answers for `human`.
        pub fn set_affinity(&self, human: u32, bots: Vec<(u32, u32)>) {
            self.state.lock().affinity.insert(human, bots);
        }

        /// Set the fake `world_max_level()` return value.
        pub fn set_world_max_level(&self, lvl: u32) {
            self.state.lock().world_max_level = lvl;
        }

        /// Set the fake `database_delay_ms()` return value.
        pub fn set_database_delay_ms(&self, ms: u32) {
            self.state.lock().database_delay_ms = ms;
        }

        /// Control what `perform_login(guid)` returns.
        pub fn set_login_result(&self, guid: u32, ok: bool) {
            self.state.lock().logins.insert(guid, ok);
        }

        /// Control what `perform_logout(guid)` returns.
        pub fn set_logout_result(&self, guid: u32, ok: bool) {
            self.state.lock().logouts.insert(guid, ok);
        }

        /// Take the recorded event log, clearing it.
        pub fn take_events(&self) -> Vec<MockLoginEvent> {
            std::mem::take(&mut self.state.lock().events)
        }

        /// Peek at the event log without clearing it.
        pub fn events(&self) -> Vec<MockLoginEvent> {
            self.state.lock().events.clone()
        }
    }

    impl LoginWorld for MockLoginWorld {
        fn query_candidates(&self, _account_prefix: &str) -> Vec<BotCandidateInfo> {
            self.state.lock().candidates.clone()
        }

        fn send_holder(&self, account: u32, guid: u32) -> bool {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::SendHolder { account, guid });
            // In the mock, the holder is immediately "sent". Tests can
            // seed a later state via `set_holder_state` between ticks
            // to simulate the async callback.
            s.holder_states
                .entry(guid)
                .and_modify(|st| {
                    if *st == HolderState::Empty {
                        *st = HolderState::Sent;
                    }
                })
                .or_insert(HolderState::Sent);
            true
        }

        fn holder_state(&self, guid: u32) -> HolderState {
            self.state
                .lock()
                .holder_states
                .get(&guid)
                .copied()
                .unwrap_or(HolderState::Empty)
        }

        fn clear_holder(&self, guid: u32) {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::ClearHolder(guid));
            s.holder_states.remove(&guid);
        }

        fn random_mgr_get_value(&self, guid: u32, key: &str) -> u32 {
            self.state
                .lock()
                .values
                .get(&(guid, key.to_string()))
                .copied()
                .unwrap_or(0)
        }

        fn random_mgr_set_value(&self, guid: u32, key: &str, value: u32, valid_in_s: i32) {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::SetValue {
                guid,
                key: key.to_string(),
                value,
                valid_in_s,
            });
            s.values.insert((guid, key.to_string()), value);
        }

        fn players_level(&self) -> u32 {
            self.state.lock().players_level
        }

        fn max_online_bot_count(&self) -> u32 {
            self.state.lock().max_online_bot_count
        }

        fn online_bots(&self) -> Vec<u32> {
            self.state.lock().online_bots.clone()
        }

        fn bot_in_battleground(&self, guid: u32) -> bool {
            self.state.lock().in_battleground.contains(&guid)
        }

        fn world_max_level(&self) -> u32 {
            self.state.lock().world_max_level
        }

        fn database_delay_ms(&self) -> u32 {
            self.state.lock().database_delay_ms
        }

        fn database_ping(&self) {
            self.state.lock().events.push(MockLoginEvent::DatabasePing);
        }

        fn perform_login(&self, guid: u32) -> bool {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::PerformLogin(guid));
            s.logins.get(&guid).copied().unwrap_or(true)
        }

        fn perform_login_at(&self, guid: u32, spot: Option<LoginSpot>) -> bool {
            let mut s = self.state.lock();
            s.events.push(match spot {
                Some(spot) => MockLoginEvent::PerformLoginAt(guid, spot),
                None => MockLoginEvent::PerformLogin(guid),
            });
            s.logins.get(&guid).copied().unwrap_or(true)
        }

        fn perform_logout(&self, guid: u32) -> bool {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::PerformLogout(guid));
            s.logouts.get(&guid).copied().unwrap_or(true)
        }

        fn relocate_bot(&self, guid: u32, spot: LoginSpot) -> bool {
            self.state
                .lock()
                .events
                .push(MockLoginEvent::Relocate(guid, spot));
            true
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
            let (min_sq, max_sq) = (min_yards * min_yards, max_yards * max_yards);
            self.state
                .lock()
                .wild_spots
                .iter()
                .filter(|w| {
                    let d = (w.spot.x - x).powi(2) + (w.spot.y - y).powi(2);
                    w.spot.map_id == map_id && d >= min_sq && d <= max_sq
                })
                .take(limit as usize)
                .copied()
                .collect()
        }

        fn town_anchors(
            &self,
            map_id: u32,
            x: f32,
            y: f32,
            max_yards: f32,
            _team: u32,
        ) -> Vec<TownAnchor> {
            let max_sq = max_yards * max_yards;
            let mut anchors: Vec<(f32, TownAnchor)> = self
                .state
                .lock()
                .town_anchors
                .iter()
                .filter(|a| a.spot.map_id == map_id)
                .map(|a| ((a.spot.x - x).powi(2) + (a.spot.y - y).powi(2), *a))
                .filter(|(d, _)| *d <= max_sq)
                .collect();
            anchors.sort_by(|a, b| a.0.total_cmp(&b.0));
            anchors.into_iter().map(|(_, a)| a).collect()
        }

        fn zone_team_at(&self, map_id: u32, x: f32, y: f32) -> ZoneTeam {
            self.state
                .lock()
                .zone_teams
                .iter()
                .find(|z| {
                    z.map_id == map_id
                        && (z.x.0..=z.x.1).contains(&x)
                        && (z.y.0..=z.y.1).contains(&y)
                })
                .map_or(ZoneTeam::Contested, |z| z.team)
        }

        fn load_affinity(&self, human: u32) -> Vec<(u32, u32)> {
            self.state
                .lock()
                .affinity
                .get(&human)
                .cloned()
                .unwrap_or_default()
        }

        fn answer_group_need(&self, bot: u32, need: &GroupNeedOrder) {
            self.state
                .lock()
                .events
                .push(MockLoginEvent::AnswerGroupNeed(bot, *need));
        }

        fn record_affinity(&self, human: u32, bot: u32) {
            let mut s = self.state.lock();
            s.events.push(MockLoginEvent::RecordAffinity { human, bot });
            let entry = s.affinity.entry(human).or_default();
            if let Some(slot) = entry.iter_mut().find(|(b, _)| *b == bot) {
                slot.1 += 1;
            } else {
                entry.push((bot, 1));
            }
        }

        fn log_debug(&self, msg: &str) {
            self.state
                .lock()
                .events
                .push(MockLoginEvent::Debug(msg.to_string()));
        }
    }

    #[cfg(test)]
    mod tests {
        // Test assertions index fixtures whose length is asserted first.
        #![expect(clippy::indexing_slicing)]
        use super::*;

        #[test]
        fn holder_state_round_trip() {
            let m = MockLoginWorld::new();
            assert_eq!(m.holder_state(42), HolderState::Empty);
            m.set_holder_state(42, HolderState::Received);
            assert_eq!(m.holder_state(42), HolderState::Received);
        }

        #[test]
        fn send_holder_promotes_empty_to_sent() {
            let m = MockLoginWorld::new();
            assert!(m.send_holder(1, 42));
            assert_eq!(m.holder_state(42), HolderState::Sent);
        }

        #[test]
        fn set_value_writes_and_reads() {
            let m = MockLoginWorld::new();
            m.random_mgr_set_value(42, "add", 1, -1);
            assert_eq!(m.random_mgr_get_value(42, "add"), 1);
        }

        #[test]
        fn candidates_round_trip() {
            let m = MockLoginWorld::new();
            m.set_candidates(vec![BotCandidateInfo {
                account_id: 1,
                guid: 42,
                race: 1,
                cls: 1,
                level: 30,
                is_online: false,
                total_played_time: 0,
                map_id: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                o: 0.0,
                guild_id: 0,
                group_id: 0,
                priority: false,
            }]);
            let rows = m.query_candidates("rndbot");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].guid, 42);
        }

        #[test]
        fn events_track_ordered_calls() {
            let m = MockLoginWorld::new();
            m.send_holder(1, 42);
            m.perform_login(42);
            m.random_mgr_set_value(42, "add", 1, -1);
            let events = m.take_events();
            assert_eq!(events.len(), 3);
            assert!(matches!(
                events[0],
                MockLoginEvent::SendHolder { guid: 42, .. }
            ));
            assert!(matches!(events[1], MockLoginEvent::PerformLogin(42)));
            assert!(matches!(
                events[2],
                MockLoginEvent::SetValue { guid: 42, .. }
            ));
            assert!(m.take_events().is_empty());
        }
    }
}
