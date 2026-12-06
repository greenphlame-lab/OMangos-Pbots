//! Per-map battleground state, extracted from [`MapState`](super::MapState).
//!
//! Groups the Warsong Gulch / Arathi Basin / Alterac Valley match state and the shared
//! battleground framework (scoreboard, warmup, end timers) that previously lived
//! as ~two-dozen flat fields on `MapState`. This is a pure structural move — the map task still
//! owns this state directly (no locking, no sharing), it is only grouped behind one field. The
//! behaviour, and the methods that drive it, are unchanged; the mode-specific state lives in
//! the `BgMode` variant and is reached through the `wsg`/`ab`/`av` accessors.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

// The relocated battleground code reaches back into the parent `world` module for map/packet
// primitives, the BG gameobject/worldstate/spell consts, and the pure `wsg_*` helper fns that are
// still defined in world.rs. The per-mode `impl MapState` methods it calls are reached through
// `self` instead (a child module's impl sees the parent's private methods), so they are not listed
// here. This import narrows as those consts and helper fns move into this module in later slices.
use super::aura_state::AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS;
use super::bg_spawn_event;
use super::{
    AB_HONOR_TICK_KILLS, AB_SOUND_NEAR_VICTORY_ALLIANCE, AB_SOUND_NEAR_VICTORY_HORDE,
    AB_SOUND_NODE_ASSAULTED_ALLIANCE, AB_SOUND_NODE_ASSAULTED_HORDE,
    AB_SOUND_NODE_CAPTURED_ALLIANCE, AB_SOUND_NODE_CAPTURED_HORDE, AB_SOUND_NODE_CLAIMED,
    AV_KILL_TOWER, AV_NPC_PVP_MINE_CREDIT, AV_REP_TOWER, AV_SOUND_ALLIANCE_ASSAULTS,
    AV_SOUND_ALLIANCE_GOOD, AV_SOUND_BOTH_TOWER_DEFEND, AV_SOUND_HORDE_ASSAULTS,
    AV_SOUND_HORDE_GOOD, AV_SOUND_NEAR_LOSE, Entity, INVITE_REMIND_SECS, INVITE_WAIT_SECS,
    InstanceManager, MapHandle, MapState, OnlinePlayer, Position, PowerKind, TICK_INTERVAL,
    WS_FLAG_POS_ALLIANCE, WS_FLAG_POS_HORDE, WSG_FLAG_RESPAWN_TIME, WSG_HONOR_CAPTURE_KILLS,
    WSG_HONOR_WIN_KILLS, chat, chat_wire, honor, outdoor_pvp, power_kind, send_raw_to, update,
};
use crate::entities::GameObject;
use crate::groups;
use crate::{bg, bg_ab, bg_av, bg_wsg};

/// The Warsong Gulch match state, owned by a WSG battleground instance (map 489).
pub(crate) struct BgWsg {
    /// The Warsong Gulch match. upstream: the `BattleGround` owned by a `BattleGroundMap`.
    pub(crate) game: bg_wsg::WarsongGulch,
    /// Flags lying on the ground, by base team, each with its auto-return time. A new drop of the
    /// same flag replaces its entry. upstream: `m_flagsDropTimer`.
    pub(crate) dropped_flags: Vec<(bg_wsg::Team, Instant)>,
    /// The dropped-flag object (`179785`/`179786`) each team's flag drop summoned, learnt when it
    /// is created. upstream: `m_droppedFlagGuid`, set by `BattleGroundWS::HandleGameObjectCreate`.
    pub(crate) dropped_flag_guids: HashMap<bg_wsg::Team, ObjectGuid>,
    /// Base flags captured and awaiting their post-capture respawn: `(base team, respawn time)`. The
    /// flag object is absent (un-clickable) until the deadline. upstream: `m_flagsTimer` set to
    /// `BG_WS_FLAG_RESPAWN_TIME` on capture.
    pub(crate) flag_respawn_at: Vec<(bg_wsg::Team, Instant)>,
    /// Base flag objects removed from the field while their flag is away from base, re-placed on
    /// return/capture. upstream: the base flag object despawn while `ON_PLAYER`/`ON_GROUND`.
    pub(crate) stored_base_flags: HashMap<bg_wsg::Team, GameObject>,
    /// Dropped flags a handled event deactivated, taken off the field once the use or cast that
    /// raised the event is done with them. upstream: `go->SetLootState(GO_JUST_DEACTIVATED)` in
    /// `BattleGroundWS::HandleEvent`, carried out by the object's next `GameObject::Update`.
    pub(crate) deactivated_flags: Vec<ObjectGuid>,
}

/// The Arathi Basin match state, owned by an AB battleground instance (map 529).
pub(crate) struct BgAb {
    /// The Arathi Basin match. upstream: the `BattleGround` owned by a `BattleGroundMap`.
    pub(crate) game: bg_ab::ArathiBasin,
    /// Each AB node's current map-icon world-state id, so a status change can hide the old icon
    /// before showing the new one. upstream: `m_nodeVisualState`.
    pub(crate) node_visual: HashMap<bg_ab::Node, u32>,
    /// AB node banner objects not currently on the field, keyed by `(node, gameobject entry)`. A node
    /// has one banner per ownership state; the event system shows one at a time. upstream: the
    /// per-node `SpawnEvent` banner set.
    pub(crate) banners: HashMap<(bg_ab::Node, u32), GameObject>,
    /// The banner object currently shown for each AB node. upstream: the active `SpawnEvent` banner.
    pub(crate) node_banner: HashMap<bg_ab::Node, ObjectGuid>,
    /// Every AB banner object's node, so a banner click resolves its node regardless of which
    /// ownership banner is shown (team/contested banners share entries). upstream: the
    /// `GetGameObjectEventIndex` node lookup.
    pub(crate) banner_node: HashMap<ObjectGuid, bg_ab::Node>,
}

/// The Alterac Valley match state, owned by an AV battleground instance (map 30).
pub(crate) struct BgAv {
    /// The Alterac Valley match. upstream: the `BattleGround` owned by a `BattleGroundMap`.
    pub(crate) game: bg_av::AlteracValley,
    /// Each AV node banner object's node, resolved from `gameobject_battleground` (`event1` = node),
    /// so a banner click maps to its node. upstream: `MapDataContainer::GetGameObjectEventIndex`.
    pub(crate) banner_node: HashMap<ObjectGuid, bg_av::AvNode>,
    /// AV named waypoint coordinates (Snowfall graveyard + the two captain-staging points) keyed by
    /// name, loaded from `ai_playerbot_named_location` for the bot AV-endgame objective seam. Empty
    /// off AV. upstream: the rows `RandomPlayerbotMgr::GetNamedLocation` reads.
    pub(crate) named_location: HashMap<String, (f32, f32, f32)>,
    /// Each AV node's current map-icon world-state id, so a status change hides the old icon before
    /// showing the new one. upstream: `m_nodes[node].worldState`.
    pub(crate) node_visual: HashMap<bg_av::AvNode, u32>,
    /// Every AV node banner object grouped by `(node, event2 state)` — the canonical off-field copies
    /// (`event2` = `teamIdx * 2 + state`), of which one state's clones are on the field at a time.
    /// upstream: the per-node `SpawnEvent` banner sets.
    pub(crate) node_banners: HashMap<(bg_av::AvNode, u8), Vec<GameObject>>,
    /// The banner state (`event2`) currently shown for each AV node. upstream: the active `SpawnEvent`.
    pub(crate) node_shown: HashMap<bg_av::AvNode, u8>,
    /// The captain-death fire/visual objects, pulled off the field at setup and shown when that
    /// captain dies, keyed by the `gameobject_battleground` event id (`AV_CAPTAIN_DEAD_A`/`_H`).
    /// upstream: the `SpawnEvent(BG_AV_NODE_CAPTAIN_DEAD_*)` objects.
    pub(crate) captain_fires: HashMap<u8, Vec<GameObject>>,
    /// When the two neutral mine bosses claim their mines out loud, once per match; `None` once they
    /// have. upstream: `m_mineYellTimer`, armed with `BG_AV_MINE_YELL` in the ctor and `Reset`.
    pub(crate) mine_yell_at: Option<Instant>,
}

/// Which battleground a map is running. Exactly one variant — the map's `map_id` picks it at
/// construction — so the three matches can never be simultaneously live, an invariant the old
/// three-`Option<Game>` layout could not express.
#[expect(
    clippy::large_enum_variant,
    reason = "a BgState holds exactly one BgMode, never a collection; Alterac Valley is legitimately the widest match state (15 nodes, 2 mines, both teams' quest counters) and boxing it would add a pointer hop on the hot BG tick, exactly as for MapKind"
)]
pub(crate) enum BgMode {
    Wsg(BgWsg),
    Ab(BgAb),
    Av(BgAv),
}

impl BgMode {
    /// Each side's standing on the mode's own score, `(alliance, horde)`, for deciding a premature
    /// finish: Alterac Valley's reinforcements, Arathi Basin's resources, Warsong Gulch's
    /// captures. upstream: the `GetPrematureWinner` overrides (BattleGroundAV.cpp:936,
    /// BattleGroundAB.cpp:469, BattleGroundWS.cpp:577), each reading the score variables.
    pub(crate) fn premature_score(&self) -> (u32, u32) {
        use bg_wsg::Team::{Alliance, Horde};
        match self {
            BgMode::Wsg(wsg) => (
                u32::from(wsg.game.score(Alliance)),
                u32::from(wsg.game.score(Horde)),
            ),
            BgMode::Ab(ab) => (ab.game.resources(Alliance), ab.game.resources(Horde)),
            BgMode::Av(av) => (
                av.game.reinforcements(Alliance),
                av.game.reinforcements(Horde),
            ),
        }
    }

    /// The battleground mode for a map, or `None` if it is not a battleground instance
    /// (`instance_id == 0`, or the `map_id` is not a battleground map). upstream:
    /// `BattleGroundMgr::CreateNewBattleGround` keyed on the map's `BattleGroundTypeId`.
    pub(crate) fn for_map(map_id: u32, instance_id: u32) -> Option<Self> {
        if instance_id == 0 {
            return None;
        }
        Some(match bg::BattlegroundType::from_map_id(map_id)? {
            bg::BattlegroundType::WarsongGulch => BgMode::Wsg(BgWsg {
                game: bg_wsg::WarsongGulch::new(),
                dropped_flags: Vec::new(),
                dropped_flag_guids: HashMap::new(),
                flag_respawn_at: Vec::new(),
                stored_base_flags: HashMap::new(),
                deactivated_flags: Vec::new(),
            }),
            bg::BattlegroundType::ArathiBasin => BgMode::Ab(BgAb {
                game: bg_ab::ArathiBasin::new(),
                node_visual: HashMap::new(),
                banners: HashMap::new(),
                node_banner: HashMap::new(),
                banner_node: HashMap::new(),
            }),
            bg::BattlegroundType::AlteracValley => BgMode::Av(BgAv {
                game: bg_av::AlteracValley::new(),
                banner_node: HashMap::new(),
                named_location: HashMap::new(),
                node_visual: HashMap::new(),
                node_banners: HashMap::new(),
                node_shown: HashMap::new(),
                captain_fires: HashMap::new(),
                mine_yell_at: Some(Instant::now() + AV_MINE_YELL_DELAY),
            }),
        })
    }
}

/// The shared battleground framework, common to every mode (WSG/AB/AV): scoreboard, warmup,
/// and the end / premature-finish timers. A BG mode method that needs it
/// receives `&mut BgShared` alongside its own `&mut self` (disjoint borrows of the `BgState` fields).
pub(crate) struct BgShared {
    /// When a decided battleground ports its players out (the scoreboard lingers until then).
    /// upstream: `BattleGround::m_EndTime` after `EndBattleGround`.
    pub(crate) end_at: Option<Instant>,
    /// Whether the match has been decided (`EndBattleGround` ran). Unlike `end_at`, which is the
    /// linger timer and is cleared once the players are ported out, this never goes back: a decided
    /// match is never in progress again. upstream: `BattleGround::m_status == STATUS_WAIT_LEAVE`.
    pub(crate) ended: bool,
    /// Per-player battleground scoreboard lines, keyed by player guid (any BG: WSG/AB/AV). Seeded
    /// when a player enters the match, read by `MSG_PVP_LOG_DATA` and the end-of-match scoreboard.
    /// upstream: `BattleGround::m_PlayerScores`.
    pub(crate) scores: HashMap<ObjectGuid, bg::BgPlayerScore>,
    /// The authoritative participant roster, including players in their five-minute offline hold.
    /// Map sessions are only the online subset and must not drive team counts or scoreboard rows.
    /// upstream: classic/src/game/BattleGround/BattleGround.h `BattleGround::m_players`.
    pub(crate) roster: HashMap<ObjectGuid, BgRosterPlayer>,
    /// When the battleground object was created. This is the `GetStartTime()` status clock.
    /// upstream: classic/src/game/BattleGround/BattleGround.h `BattleGround::m_startTime`.
    pub(crate) formed_at: Instant,
    /// The decided battleground's winner, set at `EndBattleGround` (drives the `MSG_PVP_LOG_DATA`
    /// "ended" status + winner byte). upstream: `BattleGround::m_Winner`.
    pub(crate) winner: Option<bg_wsg::Team>,
    /// The battleground's start-delay warmup: `Some` while the doors are shut and the 2-minute
    /// countdown runs, `None` once the match is in progress. Objectives (flag/node captures) only
    /// score while in progress. upstream: `BattleGround::m_Status` (`STATUS_WAIT_JOIN` →
    /// `STATUS_IN_PROGRESS`) + `m_StartDelayTime` / the `BG_STARTING_EVENT_*` schedule.
    pub(crate) warmup: Option<BgWarmup>,
    /// When the premature-finish countdown will end the match because a team fell below the minimum
    /// player count; `None` while both teams are full enough. upstream:
    /// `BattleGround::m_prematureCountDownTimer`.
    pub(crate) premature_at: Option<Instant>,
    /// How much of the premature-finish countdown was left at the previous tick, so a warning fires
    /// exactly when the countdown crosses a whole-minute (above a minute) or 15-second (below one)
    /// boundary. Upstream compares the post-subtraction `newtime` against the timer's previous value
    /// for the same purpose; this is that previous value. upstream:
    /// `BattleGround::m_prematureCountDownTimer` as read on the *next* `Update`.
    pub(crate) premature_last_remaining: Duration,
    /// When the start-delay pass next checks that everyone is still in their start pen. Only read
    /// while the warmup runs. upstream: `BattleGround::m_validStartPositionTimer` (which starts at
    /// zero, so the first check lands on the first update).
    pub(crate) start_position_check_at: Instant,
    /// Whether this match runs during its battleground's Call to Arms holiday weekend, which pays
    /// richer honor / reputation. Latched on the instance's first tick (the earliest point the map's
    /// game-event set is reachable, and the counterpart of upstream reading it in `Reset` at
    /// battleground creation) and never re-read, so a holiday starting or ending mid-match cannot
    /// change the rates under the players. `None` until that first tick. upstream: the
    /// `bool isBgWeekend = BattleGroundMgr::IsBgWeekend(GetTypeId())` local each `Reset` takes.
    pub(crate) weekend: Option<bool>,
    /// The match's event-driven creature spawns (`creature_battleground`) and which event of each
    /// family is live. Node ownership drives it: capturing a node is what swaps one faction's spirit
    /// guide and staff for the other's. upstream: `BattleGround::m_eventObjects` +
    /// `BattleGround::m_activeEvents` (both on the base class, hence here rather than on a mode).
    pub(crate) events: bg_spawn_event::BgEventCreatures,
}

/// The map-owned part of one battleground participant, retained while they are offline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BgRosterPlayer {
    /// The side this player joined on.
    pub(crate) team: bg_wsg::Team,
    /// The client's queue slot for this battleground.
    pub(crate) queue_slot: u32,
    /// The low client-visible instance id, distinct from the server map instance id.
    pub(crate) client_instance_id: u32,
}

/// The battleground state owned by one map task. Present (`MapState.kind == Battleground`) only on a
/// battleground instance; a non-battleground map carries no `BgState` at all.
pub(crate) struct BgState {
    /// The shared framework (scoreboard, warmup, timers), common to every mode.
    pub(crate) shared: BgShared,
    /// The active match plus its mode-specific bookkeeping (WSG/AB/AV).
    pub(crate) mode: BgMode,
}

/// Replies to `CMSG_AREA_SPIRIT_HEALER_QUERY` with the time until `healer`'s next mass
/// resurrection: what is left of the channel it is running (its Spirit Heal Channel, 22011,
/// fires Spirit Heal as it completes), or 0 while it channels nothing. Each guide runs its own
/// channel, so two guides on one field answer independently. A unit that is not on the map, or
/// offers no spirit service, gets no answer.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleAreaSpiritHealerQueryOpcode` (:596-615 — `GetCreature(guid)`,
/// `isSpiritService()`) → classic/src/game/Entities/Creature.cpp
/// `Creature::SendAreaSpiritHealerQueryOpcode` (:2700-2709 —
/// `GetCurrentSpell(CURRENT_CHANNELED_SPELL)->GetCastedTime()`, the channel's remaining time)
pub(super) fn bg_spirit_healer_query(world: &MapState, player: ObjectGuid, healer: ObjectGuid) {
    /// `UNIT_NPC_FLAG_SPIRITHEALER | UNIT_NPC_FLAG_SPIRITGUIDE` — `Creature::isSpiritService`.
    const SPIRIT_SERVICE: u32 = 0x20 | 0x40;
    if !matches!(world.sim.map.get(healer), Some(Entity::Creature(c))
        if c.npc_flags & SPIRIT_SERVICE != 0)
    {
        return;
    }
    // `m_timer`, whichever way the spell in the slot is counting it down.
    let ends_at = world
        .sim
        .cast
        .channels
        .get(&healer)
        .map(|channel| channel.ends_at)
        .or_else(|| {
            let spell = world.timed_channel_beside(healer)?;
            world
                .sim
                .cast
                .beside_casts
                .iter()
                .find(|(unit, cast)| *unit == healer && cast.spell == spell)
                .map(|(_, cast)| cast.complete_at)
        });
    let ms = ends_at.map_or(0, |ends_at| {
        u32::try_from(
            ends_at
                .saturating_duration_since(Instant::now())
                .as_millis(),
        )
        .unwrap_or(u32::MAX)
    });
    let (opcode, body) = wire::server::bg::area_spirit_healer_time(healer.raw(), ms);
    world.send_raw(player, opcode, body);
}

/// Queues a dead player at the battleground spirit guide `healer`: when `healer` is a creature on
/// this map offering spirit service, its script's gossip hello runs — the spirit guide's casts
/// Waiting to Resurrect (2584) on the player, the aura the guide's next Spirit Heal looks for
/// (cancelling it opts out). Any other guid queues nothing.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleAreaSpiritHealerQueueOpcode` (:618-637 — `GetCreature(guid)`,
/// `isSpiritService()`, `sScriptDevAIMgr.OnGossipHello(GetPlayer(), unit)`)
pub(super) fn bg_spirit_healer_queue(world: &mut MapState, player: ObjectGuid, healer: ObjectGuid) {
    /// `UNIT_NPC_FLAG_SPIRITHEALER | UNIT_NPC_FLAG_SPIRITGUIDE` — `Creature::isSpiritService`.
    const SPIRIT_SERVICE: u32 = 0x20 | 0x40;
    if !matches!(world.sim.map.get(healer), Some(Entity::Creature(c))
        if c.npc_flags & SPIRIT_SERVICE != 0)
    {
        return;
    }
    world.dispatch_script(healer, |script, ctx| {
        script.on_gossip_hello(ctx, player);
    });
}

impl BgState {
    /// Seed a battleground instance's shared state around a freshly-created `mode`. It opens with
    /// the two-minute start-delay warmup (always live at construction, since a `BgState` exists
    /// only on a battleground map). Each spirit guide's resurrection runs on its own Spirit Heal
    /// channel, not on a battleground timer.
    pub(crate) fn new(mode: BgMode) -> Self {
        Self {
            shared: BgShared {
                end_at: None,
                ended: false,
                scores: HashMap::new(),
                roster: HashMap::new(),
                formed_at: Instant::now(),
                winner: None,
                warmup: Some(BgWarmup {
                    active_at: Instant::now() + BG_WARMUP,
                    announced: 0,
                }),
                premature_at: None,
                premature_last_remaining: Duration::ZERO,
                start_position_check_at: Instant::now(),
                weekend: None,
                events: bg_spawn_event::BgEventCreatures::default(),
            },
            mode,
        }
    }

    /// Seeds the spawn-event families that are live the moment the match opens, before
    /// `creature_battleground` is registered against them (which is what despawns everything else).
    ///
    /// Upstream splits this between `BattleGround::Reset`, each mode's `Reset`, and — for Alterac
    /// Valley's nodes — `InitializeNode`; all of them assign `m_activeEvents[...]` directly rather
    /// than calling `SpawnEvent`, because at that point the map's spawns have not loaded yet.
    ///
    /// upstream: `BattleGroundAV::Reset` + `BattleGroundAV::InitializeNode` +
    /// `BattleGroundWS::Reset` (`BattleGroundAB::Reset` seeds nothing).
    pub(super) fn seed_initial_spawn_events(&mut self) {
        let events = &mut self.shared.events;
        match &self.mode {
            // Both factions' spirit guides sit out the start-delay warmup and arrive together when
            // the gates open — there is nowhere to resurrect to until the match is live. upstream:
            // `m_activeEvents[WS_EVENT_SPIRITGUIDES_SPAWN] = BG_EVENT_NONE`.
            BgMode::Wsg(_) => {
                events.seed_active(WSG_EVENT_SPIRIT_GUIDES, bg_spawn_event::BG_EVENT_NONE);
            }
            // Arathi Basin seeds nothing at all: `BattleGroundAB::Reset` leaves `m_activeEvents`
            // untouched, so every node's staff starts off the field (all five nodes are neutral) and
            // the first capture of each brings its owner's set in.
            BgMode::Ab(_) => {}
            BgMode::Av(_) => {
                for node in bg_av::AvNode::ALL {
                    let owner = node.initial_owner();
                    let family = u8::try_from(node.index()).unwrap_or(0);
                    // Every node starts CONTROLLED by its default owner (Snowfall by nobody).
                    events.seed_active(family, av_event2(owner, false));
                    // A graveyard also fields guards; a tower does not. The armour-scrap guard rank
                    // is 0 at the start of every match — `BattleGroundAV::Reset` zeroes
                    // `m_teamQuestStatus`, so `graveDefenderType` is 0 for both teams here and the
                    // seeded event is the plain `initialOwner * BG_AV_MAX_GRAVETYPES`. It climbs
                    // from there as the scraps come in (see `BgAv::handle_quest_complete`).
                    // upstream: `InitializeNode`'s
                    // `m_activeEvents[node + BG_AV_MAX_NODES] = initialOwner * BG_AV_MAX_GRAVETYPES`.
                    if !node.is_tower() {
                        events.seed_active(
                            AV_EVENT_GRAVE_DEFENDERS + family,
                            bg_team_index(owner) * AV_EVENT_MAX_GRAVETYPES,
                        );
                    }
                }
                // Both mines start neutral, so it is the neutral mine crews and bosses that stand in
                // them. upstream: `m_activeEvents[BG_AV_MINE_{BOSSES,EVENT} + i] = TEAM_INDEX_NEUTRAL`.
                for mine in bg_av::AvMine::ALL {
                    let index = u8::try_from(mine.index()).unwrap_or(0);
                    events.seed_active(AV_EVENT_MINE_BOSSES + index, bg_team_index(None));
                    events.seed_active(AV_EVENT_MINE + index, bg_team_index(None));
                }
                // The captains, the two heralds and the two generals are each a single-event family
                // that is up for the whole match.
                for family in [
                    AV_EVENT_CAPTAIN_A,
                    AV_EVENT_CAPTAIN_H,
                    AV_EVENT_HERALD,
                    AV_EVENT_BOSS_A,
                    AV_EVENT_BOSS_H,
                ] {
                    events.seed_active(family, 0);
                }
                // One marshal / warmaster per tower, up until that tower falls.
                for tower in 0..AV_TOWER_COUNT {
                    events.seed_active(AV_EVENT_MARSHAL_A_SOUTH + tower, 0);
                }
                // …and the two captains' death events start unfired.
                events.seed_active(AV_CAPTAIN_DEAD_A, bg_spawn_event::BG_EVENT_NONE);
                events.seed_active(AV_CAPTAIN_DEAD_H, bg_spawn_event::BG_EVENT_NONE);
            }
        }
    }

    /// The battleground type this state is running. upstream: `BattleGround::GetTypeId`.
    pub(crate) fn current_bg_type(&self) -> bg::BattlegroundType {
        match self.mode {
            BgMode::Wsg(_) => bg::BattlegroundType::WarsongGulch,
            BgMode::Ab(_) => bg::BattlegroundType::ArathiBasin,
            BgMode::Av(_) => bg::BattlegroundType::AlteracValley,
        }
    }
}

impl BgState {
    /// Advance this battleground each world step: port a decided match's players out once its
    /// scoreboard has lingered, count the start-delay warmup down (or, once live, watch for a
    /// premature finish when a team drops below the minimum), pulse the spirit-healer
    /// mass-resurrection, then step the mode-specific timers (WSG flag auto-return / base-flag
    /// respawn, or the AB/AV node ticks).
    ///
    /// Runs off a [`MapState`] whose `kind` has been taken out (the take-reinstate in
    /// [`MapState::with_battleground`]), so the shared framework and the active mode are reached
    /// through disjoint `&mut` borrows of `self` rather than the map's `kind` accessors.
    pub(crate) fn tick(&mut self, world: &mut MapState, now: Instant) {
        let bg_type = self.current_bg_type();
        let BgState { shared, mode } = self;
        // Latch the Call to Arms weekend for the whole match on the first tick after the instance is
        // built — the counterpart of upstream reading `IsBgWeekend` once in each `Reset`. Arathi
        // Basin's rates live inside its rules engine, so they are pushed down here; the WSG/AV
        // magnitudes are read off `shared.weekend` at reward time.
        if shared.weekend.is_none() {
            let weekend = is_bg_weekend(world, bg_type);
            shared.weekend = Some(weekend);
            if let BgMode::Ab(ab) = mode {
                ab.game.set_weekend(weekend);
            }
        }
        // A decided battleground ports its players out once the scoreboard has lingered.
        if shared.end_at.is_some() {
            shared.port_out_if_ended(world, now);
        }
        // The start-delay warmup counts down before the doors open; once live, a team dropping
        // below the minimum runs the premature-finish countdown instead.
        if shared.warmup.is_some() {
            shared.tick_warmup(world, bg_type, now);
            // Warsong Gulch's base flags come up with the gates. upstream:
            // `BattleGroundWS::StartingEventOpenDoors` → `SpawnEvent(WS_EVENT_FLAG_A, 0, true);
            // SpawnEvent(WS_EVENT_FLAG_H, 0, true);`.
            if shared.warmup.is_none()
                && let BgMode::Wsg(wsg) = mode
            {
                wsg.respawn_base_flag(world, bg_wsg::Team::Alliance, false);
                wsg.respawn_base_flag(world, bg_wsg::Team::Horde, false);
            }
        } else {
            shared.tick_premature_finish(world, mode, bg_type, now);
        }
        // The mine bosses' opening yell is the one battleground timer that runs before the doors
        // open: upstream counts it down at the head of `BattleGroundAV::Update`, *above* that
        // method's `STATUS_IN_PROGRESS` guard.
        if let BgMode::Av(av) = mode {
            av.tick_mine_yell(world, now);
        }
        // A dropped flag an event deactivated leaves on its next update, whatever the match status.
        // upstream: `GameObject::Update` (`GO_JUST_DEACTIVATED`)
        if let BgMode::Wsg(wsg) = mode {
            wsg.despawn_deactivated_flags(world);
        }
        // Everything below is the battleground's own `Update` body, which runs only while the
        // match is in progress — not during the warmup, and not once it is decided (a premature
        // finish leaves the mode's own engine undecided, so its timers would otherwise keep paying).
        // upstream: the `if (GetStatus() != STATUS_IN_PROGRESS) return;` each of
        // `BattleGround{WS,AB,AV}::Update` opens with.
        if !shared.in_progress() {
            return;
        }
        match mode {
            BgMode::Wsg(wsg) => {
                // Dropped flags auto-return after their ground timer.
                if !wsg.dropped_flags.is_empty() {
                    wsg.expire_dropped_flags(shared, world, now);
                }
                // Captured base flags respawn after their 23 s timer.
                if !wsg.flag_respawn_at.is_empty() {
                    wsg.respawn_pending_flags(world, now);
                }
            }
            // The Arathi Basin match advances its node/banner timers and resource ticks.
            BgMode::Ab(ab) => ab.tick(shared, world),
            // The Alterac Valley match advances its mine + node timers.
            BgMode::Av(av) => av.tick(shared, world),
        }
    }
}

impl BgShared {
    /// Once a decided match's scoreboard has lingered, far-teleports every player home (out of the
    /// battleground). Shared across modes — an AB/AV win arms `end_at` the same as a WSG win.
    /// upstream: `BattleGround::Update`'s `TIME_TO_AUTOREMOVE` removal.
    fn port_out_if_ended(&mut self, world: &mut MapState, now: Instant) {
        if self.end_at.is_none_or(|at| now < at) {
            return;
        }
        self.end_at = None;
        let leavers: Vec<(ObjectGuid, Position)> = world
            .sim
            .sessions
            .keys()
            .filter_map(|&guid| match world.sim.map.get(guid) {
                Some(Entity::Player(player)) => Some((
                    guid,
                    bg_leave_destination(player.bg_entry_point, player.home),
                )),
                _ => None,
            })
            .collect();
        for (player, home) in leavers {
            // The end-of-match movement block is lifted as they leave. upstream:
            // `RemovePlayerAtLeave`'s `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)`.
            bg_release_client_control(world, player);
            if let Some(Entity::Player(player)) = world.sim.map.get_mut(player) {
                player.bg_entry_point = None;
            }
            world.persist_bg_entry_point(player);
            world.begin_far_teleport(player, home, None);
        }
    }

    /// Advances the start-delay warmup: holds everyone in their start pen, fires the 1-minute /
    /// 30-second countdown announcements, and, at zero, opens the gates and the match (objectives
    /// begin scoring). upstream: `BattleGround::Update`'s start-delay arm + the
    /// `BG_STARTING_EVENT_*` announcements.
    fn tick_warmup(&mut self, world: &mut MapState, bg_type: bg::BattlegroundType, now: Instant) {
        let Some(warmup) = self.warmup else {
            return;
        };
        // A player who strayed out of the start pen is put back, once a second. upstream: the
        // `GetStartMaxDist()` / player-position-check block of the `STATUS_WAIT_JOIN` arm.
        if now >= self.start_position_check_at {
            self.start_position_check_at = now + BG_START_POSITION_CHECK;
            bg_return_strays_to_start(world, bg_type);
        }
        if now >= warmup.active_at {
            // The gates open and the match goes in progress. upstream: StartingEventOpenDoors +
            // SendMessageToAll(m_startMessageIds[FOURTH]) + PlaySoundToAll(SOUND_BG_START).
            self.warmup = None;
            bg_open_start_doors(world, now);
            // Warsong Gulch's two spirit guides arrive with the gates — they are held off the field
            // through the countdown, since nobody can die before the match is live. The other two
            // battlegrounds spawn no creature event here. upstream:
            // `BattleGroundWS::StartingEventOpenDoors` → `SpawnEvent(WS_EVENT_SPIRITGUIDES_SPAWN,
            // 0, true)`.
            if bg_type == bg::BattlegroundType::WarsongGulch {
                self.events
                    .spawn_event(world, WSG_EVENT_SPIRIT_GUIDES, 0, true, now);
            }
            // Alterac Valley's reinforcement counters come up on everyone's HUD with the gates.
            // upstream: `BattleGroundAV::StartingEventOpenDoors` →
            // `SetVariable(BG_AV_STATE_SCORE_SHOW_H, WORLD_STATE_ADD)` then `_A`.
            if bg_type == bg::BattlegroundType::AlteracValley {
                world.broadcast_world_state(WS_AV_SCORE_SHOW_HORDE, 1);
                world.broadcast_world_state(WS_AV_SCORE_SHOW_ALLIANCE, 1);
            }
            bg_announce_to_all(world, bg_start_message(bg_type, BgStartPhase::Begun));
            world.play_sound_to_all(SOUND_BG_START);
            // …and, when `Battleground.QueueAnnouncer.Start` is on, the realm is told. The line
            // names the bracket, so the world registry composes it (it owns the templates).
            // upstream: `BattleGround::Update`'s `LANG_BG_STARTED_ANNOUNCE_WORLD` broadcast.
            world
                .sim
                .script_services
                .world
                .announce_battleground_start(bg_type);
            // upstream Eluna: BG_EVENT_ON_START — the doors-open edge. Keyless map-scoped server
            // event; the drain reads the map/instance off the task.
            #[cfg(feature = "plugins")]
            world
                .sim
                .pending_plugin_events
                .push(super::gossip_state::PendingPluginEvent::BgStart);
            return;
        }
        let remaining = warmup.active_at.saturating_duration_since(now).as_secs();
        let mut announced = warmup.announced;
        // Classic suppresses the two-minute (first) start message — `m_startMessageIds[FIRST] = 0`,
        // only sent `if (m_startMessageIds[FIRST])` — so the countdown announces at 1 min, 30 s, and
        // begun, never at 2 min. upstream: `BattleGround::StartBattleGround` start-event messages.
        if remaining <= 60 && announced & 0b010 == 0 {
            announced |= 0b010;
            bg_announce_to_all(world, bg_start_message(bg_type, BgStartPhase::OneMinute));
        }
        if remaining <= 30 && announced & 0b100 == 0 {
            announced |= 0b100;
            bg_announce_to_all(world, bg_start_message(bg_type, BgStartPhase::HalfMinute));
        }
        if let Some(warmup) = self.warmup.as_mut() {
            warmup.announced = announced;
        }
    }

    /// Runs the premature-finish countdown: a live, undecided match in which a team has dropped below
    /// the minimum player count starts a (config) timer, and when it expires the match ends. The
    /// winner is the side ahead on the mode's own score (AV reinforcements, AB resources, WSG
    /// captures), then the larger team; a full tie ends as a draw. The countdown resets if the
    /// teams refill. upstream: `BattleGround::Update`'s premature-finish arm + the per-mode
    /// `GetPrematureWinner` overrides.
    fn tick_premature_finish(
        &mut self,
        world: &mut MapState,
        mode: &mut BgMode,
        bg_type: bg::BattlegroundType,
        now: Instant,
    ) {
        // Only a live, undecided match with the feature enabled runs the timer.
        if self.warmup.is_some()
            || self.ended
            || world.sim.config.battleground.premature_finish_timer == 0
        {
            self.premature_at = None;
            return;
        }
        let alliance = self
            .roster
            .values()
            .filter(|player| player.team == bg_wsg::Team::Alliance)
            .count();
        let horde = self
            .roster
            .values()
            .filter(|player| player.team == bg_wsg::Team::Horde)
            .count();
        let min = bg_type.min_per_team() as usize;
        if alliance >= min && horde >= min {
            self.premature_at = None;
            return;
        }
        match self.premature_at {
            None => {
                let timer = Duration::from_millis(u64::from(
                    world.sim.config.battleground.premature_finish_timer,
                ));
                self.premature_at = Some(now + timer);
                self.premature_last_remaining = timer;
            }
            Some(deadline) if now >= deadline => {
                // The mode's score first, the player count only on a tie. upstream:
                // `BattleGround{AV,AB,WS}::GetPrematureWinner` → `BattleGround::GetPrematureWinner`.
                let (alliance_score, horde_score) = mode.premature_score();
                let winner = match alliance_score.cmp(&horde_score).then(alliance.cmp(&horde)) {
                    std::cmp::Ordering::Greater => Some(bg_wsg::Team::Alliance),
                    std::cmp::Ordering::Less => Some(bg_wsg::Team::Horde),
                    std::cmp::Ordering::Equal => None,
                };
                self.end_premature(world, mode, bg_type, winner);
            }
            // upstream's third arm is `else if (!sBattleGroundMgr.IsTesting())`, so while
            // `.debug bg` is on the countdown is neither decremented nor announced. It is not
            // cancelled either — `m_prematureCountDown` stays armed at the FULL
            // `PrematureFinishTime`, frozen there for as long as testing lasts, and the arm above
            // that would end the match can therefore never fire. This port keeps an absolute
            // deadline rather than a remaining duration, so "frozen at the full timer" is the
            // deadline pushed back to `now + timer` on each tick; turning testing off leaves a
            // whole fresh countdown to run, exactly as upstream's frozen value does.
            Some(_) if world.sim.bg_testing => {
                let timer = Duration::from_millis(u64::from(
                    world.sim.config.battleground.premature_finish_timer,
                ));
                self.premature_at = Some(now + timer);
                self.premature_last_remaining = timer;
            }
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(now);
                let previous = self.premature_last_remaining;
                self.premature_last_remaining = remaining;
                if let Some(message) = premature_finish_warning(remaining, previous) {
                    bg_system_message_to_all(
                        world,
                        &message,
                        wire::server::chat::CHAT_MSG_SYSTEM,
                        ObjectGuid::EMPTY,
                    );
                }
            }
        }
    }
}

impl BgWsg {
    /// Auto-returns any dropped flag whose ground timer has elapsed. upstream: the `m_flagsDropTimer`
    /// expiry in `BattleGroundWS::Update`.
    pub(super) fn expire_dropped_flags(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        now: Instant,
    ) {
        let expired: Vec<bg_wsg::Team> = self
            .dropped_flags
            .iter()
            .filter(|(_, at)| now >= *at)
            .map(|(team, _)| *team)
            .collect();
        if expired.is_empty() {
            return;
        }
        self.dropped_flags.retain(|(_, at)| now < *at);
        for team in expired {
            let events = self.game.return_dropped(team);
            self.apply_events(shared, world, ObjectGuid::EMPTY, events);
            // "despawn the temp summoned flag". upstream: `RespawnDroppedFlag` —
            // `flag->SetLootState(GO_JUST_DEACTIVATED)` + `ClearDroppedFlagGuid(team)`.
            if let Some(guid) = self.dropped_flag_guids.remove(&team) {
                world.despawn_gameobject(guid, now);
            }
        }
    }

    /// A gameobject was created on the map: a dropped flag is remembered as its team's, for the
    /// drop timer to take off the field. upstream: `BattleGroundWS::HandleGameObjectCreate`
    /// (:422-434), called from `GameObject::Create` on a battleground map.
    pub(super) fn handle_gameobject_create(&mut self, guid: ObjectGuid, entry: u32) {
        if let Some(team) = wsg_team_of_drop_go(entry) {
            self.dropped_flag_guids.insert(team, guid);
        }
    }

    /// Re-places base flags whose post-capture respawn timer (23 s) has elapsed, making them
    /// clickable again. upstream: `BattleGroundWS::Update` resetting `m_flagsTimer` → `RespawnFlag`.
    pub(super) fn respawn_pending_flags(&mut self, world: &mut MapState, now: Instant) {
        let due: Vec<bg_wsg::Team> = self
            .flag_respawn_at
            .iter()
            .filter(|(_, at)| now >= *at)
            .map(|(team, _)| *team)
            .collect();
        if due.is_empty() {
            return;
        }
        self.flag_respawn_at.retain(|(_, at)| now < *at);
        for team in due {
            self.respawn_base_flag(world, team, true);
        }
    }
}

impl BgAb {
    /// Advances the Arathi Basin match one world tick and applies whatever it produced. upstream:
    /// `BattleGroundAB::Update`.
    fn tick(&mut self, shared: &mut BgShared, world: &mut MapState) {
        let diff = u32::try_from(TICK_INTERVAL.as_millis()).unwrap_or(500);
        let events = self.game.update(diff);
        if !events.is_empty() {
            self.apply_events(shared, world, events);
        }
    }
}

impl BgAv {
    /// Fires the two neutral mine bosses' one-shot claim yell once its 25 s timer elapses — each to
    /// his own audience, and only if he is on the field. upstream: the `m_mineYellTimer` arm of
    /// `BattleGroundAV::Update`.
    fn tick_mine_yell(&mut self, world: &MapState, now: Instant) {
        let Some(at) = self.mine_yell_at else {
            return;
        };
        if now < at {
            return;
        }
        self.mine_yell_at = None;
        for (entry, text_id, team) in AV_MINE_YELLS {
            av_creature_yell_to_team(world, entry, text_id, team);
        }
    }

    /// Advances the Alterac Valley match one world tick and applies whatever it produced. upstream:
    /// `BattleGroundAV::Update`.
    fn tick(&mut self, shared: &mut BgShared, world: &mut MapState) {
        let diff = u32::try_from(TICK_INTERVAL.as_millis()).unwrap_or(500);
        let events = self.game.update(diff);
        if !events.is_empty() {
            self.apply_events(shared, world, events);
        }
    }
}

impl BgWsg {
    /// In a Warsong Gulch instance, the dying player's team main graveyard. During the match only the
    /// two main graveyards are active — the flagroom graveyards are both-team links the generic path
    /// would wrongly pick, so WSG resurrection is pinned to the team's main. upstream:
    /// `BattleGroundWS::StartingEventOpenDoors` (`SetGraveYardLinkTeam`).
    #[expect(
        clippy::unused_self,
        reason = "WSG's graveyards are the two fixed team mains — they don't vary with match state \
                  the way AB/AV node ownership does; kept a method to parallel BgAb/BgAv::owned_graveyards"
    )]
    pub(super) fn owned_graveyards(&self, alliance: bool) -> Vec<u32> {
        vec![if alliance {
            WS_GRAVEYARD_MAIN_ALLIANCE
        } else {
            WS_GRAVEYARD_MAIN_HORDE
        }]
    }

    /// Sends the Warsong Gulch scoreboard (scores, max, flag icons) to one player who just entered.
    /// upstream: `BattleGroundWS::FillInitialWorldStates`.
    pub(super) fn send_scoreboard_to(&self, world: &MapState, player: ObjectGuid) {
        let game = &self.game;
        world.send_world_state_to(player, WS_WSG_CAPTURES_MAX, u32::from(bg_wsg::MAX_SCORE));
        world.send_world_state_to(
            player,
            WS_WSG_CAPTURES_ALLIANCE,
            u32::from(game.score(bg_wsg::Team::Alliance)),
        );
        world.send_world_state_to(
            player,
            WS_WSG_CAPTURES_HORDE,
            u32::from(game.score(bg_wsg::Team::Horde)),
        );
        // The two flag-carrier HUD icons are indexed by the **carrying** team, not by the flag's
        // owner: an alliance player carries the *horde* base flag, so 2339
        // (`BG_WS_STATE_FLAG_ALLIANCE`) lights off the horde flag's state and 2338 off the alliance
        // flag's. upstream: every write is `wsFlagHUDPickedUp[teamIdx]` with `teamIdx` the acting
        // player's own team index (`BattleGroundWS.cpp:192,246,268,297,320`), against
        // `wsFlagHUDPickedUp[] = { BG_WS_STATE_FLAG_ALLIANCE, BG_WS_STATE_FLAG_HORDE }`
        // (`BattleGroundWS.h:149`).
        for carrier in [bg_wsg::Team::Alliance, bg_wsg::Team::Horde] {
            world.send_world_state_to(
                player,
                wsg_carrier_hud_world_state(carrier),
                wsg_flag_icon(game.flag(carrier.opposite())),
            );
        }
    }

    /// The battleground's answer to a scripted event: a flag's pickup event (raised by the carrier
    /// aura's `SEND_EVENT`, the player its source and the flag object its target) and a dropped
    /// flag's own `flagdrop.eventID` (raised by the dropped flag's use, the object its source and
    /// the user its target). Answers whether the event was fully handled, which keeps the
    /// `dbscripts_on_event` rows from running: the reference answers `true` only for the events it
    /// throws away (a wrong source or target, an enemy's click on a dropped flag) and `false` after
    /// acting on one.
    ///
    /// The flag object a handled event names is deactivated (`SetLootState(GO_JUST_DEACTIVATED)`),
    /// which the reference carries out on the object's next update: the object is queued here and
    /// leaves the field once the use or cast that raised the event has finished with it
    /// ([`Self::despawn_deactivated_flags`]). A base stand needs nothing more: a pickup has already
    /// taken it off the field with its flag.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::HandleEvent`
    /// (:437-490)
    pub(super) fn handle_event(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        event: u32,
        source: ObjectGuid,
        target: ObjectGuid,
    ) -> bool {
        match event {
            WS_EVENT_ALLIANCE_FLAG_DROPPED_PICKUP | WS_EVENT_HORDE_FLAG_DROPPED_PICKUP => {
                let Some(Entity::GameObject(go)) = world.sim.map.get(source) else {
                    return true;
                };
                let entry = go.entry;
                if !target.is_player() {
                    return true;
                }
                // "only handles return, not pickup of dropped".
                let Some(team) = world.player_team(target) else {
                    return true;
                };
                if wsg_team_of_drop_go(entry) != Some(team) {
                    return true;
                }
                self.dropped_flag_actions(shared, world, target, entry);
                self.deactivated_flags.push(source);
                false
            }
            WS_EVENT_ALLIANCE_FLAG_PICKUP | WS_EVENT_HORDE_FLAG_PICKUP => {
                let Some(Entity::GameObject(go)) = world.sim.map.get(target) else {
                    return true;
                };
                let (entry, kind) = (go.entry, go.go_type);
                if !source.is_player() {
                    return true;
                }
                if kind == crate::entities::go_type::FLAGDROP {
                    self.dropped_flag_actions(shared, world, source, entry);
                    self.deactivated_flags.push(target);
                } else {
                    self.clicked_on_flag(shared, world, source, entry);
                }
                false
            }
            _ => false,
        }
    }

    /// A player clicked a base flag: inert outside a match in progress, otherwise a pickup of the
    /// enemy's flag from its base. upstream: `BattleGroundWS::HandlePlayerClickedOnFlag` (:332-346)
    fn clicked_on_flag(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        entry: u32,
    ) {
        if !shared.in_progress() {
            return;
        }
        if wsg_flag_team_of_go(entry).is_some() {
            self.pick_up_flag_from_base(shared, world, player);
        }
    }

    /// The enemy's flag leaves its base with `player`: only while it sits there (a flag waiting out
    /// its post-capture respawn is off the field). The pickup clears what entering PvP cancels.
    /// upstream: `BattleGroundWS::ProcessFlagPickUpFromBase` (:255-276)
    fn pick_up_flag_from_base(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
    ) {
        let Some(team) = world.player_team(player) else {
            return;
        };
        let enemy = team.opposite();
        if self.game.flag(enemy) != bg_wsg::FlagState::OnBase {
            return;
        }
        let events = self.game.touch_flag(player, team, enemy);
        if events.is_empty() {
            return;
        }
        self.apply_events(shared, world, player, events);
        super::aura_state::interrupt_auras(world, player, AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS);
    }

    /// A player clicked a dropped flag: its own team returns it home, the enemy takes it up — each
    /// only while it lies on the ground. Either action clears what entering PvP cancels.
    /// upstream: `BattleGroundWS::ProcessDroppedFlagActions` (:278-329)
    fn dropped_flag_actions(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        entry: u32,
    ) {
        let (Some(flag_team), Some(team)) = (wsg_team_of_drop_go(entry), world.player_team(player))
        else {
            return;
        };
        if self.game.flag(flag_team) != bg_wsg::FlagState::OnGround {
            return;
        }
        let events = self.game.touch_flag(player, team, flag_team);
        if events.is_empty() {
            return;
        }
        self.apply_events(shared, world, player, events);
        super::aura_state::interrupt_auras(world, player, AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS);
    }

    /// Takes the dropped flags a handled event deactivated off the field. upstream: the
    /// `GO_JUST_DEACTIVATED` arm of `GameObject::Update`, the object's next update after
    /// `BattleGroundWS::HandleEvent`'s `go->SetLootState(GO_JUST_DEACTIVATED)`.
    pub(super) fn despawn_deactivated_flags(&mut self, world: &mut MapState) {
        if self.deactivated_flags.is_empty() {
            return;
        }
        let now = Instant::now();
        for guid in std::mem::take(&mut self.deactivated_flags) {
            // The flag left the ground with the click, so its drop timer has nothing to return.
            // upstream: `BattleGroundWS::Update` only runs `m_flagsDropTimer` while the flag is
            // `BG_WS_FLAG_STATE_ON_GROUND`.
            let teams: Vec<bg_wsg::Team> = self
                .dropped_flag_guids
                .iter()
                .filter(|&(_, dropped)| *dropped == guid)
                .map(|(team, _)| *team)
                .collect();
            for team in teams {
                self.dropped_flag_guids.remove(&team);
                self.dropped_flags.retain(|(dropped, _)| *dropped != team);
            }
            world.despawn_gameobject(guid, now);
        }
    }

    /// A carrier reached the `base_team` capture point: capture if it is their own base. upstream:
    /// `BattleGroundWS::HandleAreaTrigger` → `EventPlayerCapturedFlag`.
    pub(super) fn try_capture(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        base_team: bg_wsg::Team,
    ) {
        // No captures until the start-delay warmup ends. upstream: objectives are inert until
        // STATUS_IN_PROGRESS.
        if shared.warmup.is_some() {
            return;
        }
        if world.player_team(player) != Some(base_team) {
            return;
        }
        let events = self.game.try_capture(player, base_team);
        self.apply_events(shared, world, player, events);
    }

    /// A flag carrier died, or lost the carrier aura any other way (a right-click cancel, a Divine
    /// Shield / Ice Block / Blessing of Protection purge): the carrier casts the flag's drop spell,
    /// which summons the flag on the ground where they stand, and it lies there until a player
    /// retrieves it or its [`WSG_FLAG_DROP_TIME`] auto-return elapses. A player carrying nothing is
    /// a no-op. upstream: `BattleGroundWS::HandlePlayerDroppedFlag`, reached from
    /// `FlagAuraBg::OnApply(apply = false)`.
    ///
    /// Once the match has left progress (the end linger, a premature finish) the flag no longer
    /// drops: the carrier is only cleared and stripped of the carrier aura — no drop spell, no
    /// announcement, no ground timer. upstream: the `GetStatus() != STATUS_IN_PROGRESS` arm of
    /// `HandlePlayerDroppedFlag` (:229-236), whose carrier check is fixed here to look at the enemy
    /// flag the player holds — `UPSTREAM_BUGS.md` (WSG end-of-match drop checks the carrier's own
    /// flag).
    pub(super) fn player_dropped_flag(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
    ) {
        if !shared.in_progress() {
            if let Some(team) = self.game.release_carrier(player) {
                // `player->RemoveAurasDueToSpell(wsgFlagData[..][PICKEDUP].spellId)`. Its removal
                // hook re-enters nothing: the battleground state is checked out right now.
                super::aura_state::remove_aura(world, player, team.flag_spell());
            }
            return;
        }
        let events = self.game.drop_flag(player);
        self.apply_events(shared, world, player, events);
    }

    /// A Warsong Gulch flag carrier who leaves the battleground (logout / disconnect / exit portal)
    /// while still on the map drops the flag where they stand, exactly as a death does: it lies on
    /// the ground on its [`WSG_FLAG_DROP_TIME`] auto-return for a teammate to pick up or an enemy to
    /// return. upstream: `BattleGroundWS::RemovePlayer` — with a live `player` (both the
    /// `RemovePlayerAtLeave` and the `EventPlayerLoggedOut` paths pass one) it calls
    /// `HandlePlayerDroppedFlag(player)`; only the `!player` arm (`ClearFlagCarrier` +
    /// `RespawnFlagAtBase`) sends it home, and every departure here still has its player.
    pub(super) fn player_left(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
    ) {
        self.player_dropped_flag(shared, world, player);
    }

    /// Removes a team's base flag object from the field while its flag is away (carried or dropped),
    /// keeping it to re-place on return. upstream: the base flag despawn on pickup.
    pub(super) fn despawn_base_flag(&mut self, world: &mut MapState, team: bg_wsg::Team) {
        let Some(guid) = world.gameobject_by_entry(wsg_base_flag_entry(team)) else {
            return;
        };
        let Some(Entity::GameObject(object)) = world.sim.map.remove(guid) else {
            return;
        };
        let at = object.position;
        self.stored_base_flags.insert(team, object);
        for observer in world.players_near_pos(&at) {
            world.refresh(observer);
        }
    }

    /// Re-places a team's base flag object once its flag returns home. A respawn that follows an
    /// enemy capture (`was_captured`) additionally announces both flags are back at their bases and
    /// plays the respawn fanfare; a plain return does neither. upstream:
    /// `BattleGroundWS::RespawnFlagAtBase(team, wasCaptured)`.
    pub(super) fn respawn_base_flag(
        &mut self,
        world: &mut MapState,
        team: bg_wsg::Team,
        was_captured: bool,
    ) {
        let Some(object) = self.stored_base_flags.remove(&team) else {
            return;
        };
        let at = object.position;
        world.sim.map.add(Entity::GameObject(object));
        for observer in world.players_near_pos(&at) {
            world.refresh(observer);
        }
        if was_captured {
            // The scorer's own flag, taken off its stand by the capture, comes back with it.
            // upstream: `RespawnFlagAtBase`'s `if (wasCaptured)` — `SpawnEvent(WS_EVENT_FLAG_A, 0,
            // true); SpawnEvent(WS_EVENT_FLAG_H, 0, true);`.
            let scorer = team.opposite();
            if self.game.flag(scorer) == bg_wsg::FlagState::OnBase
                && let Some(own) = self.stored_base_flags.remove(&scorer)
            {
                let own_at = own.position;
                world.sim.map.add(Entity::GameObject(own));
                for observer in world.players_near_pos(&own_at) {
                    world.refresh(observer);
                }
            }
            // upstream: SendMessageToAll(LANG_BG_WS_F_PLACED, CHAT_MSG_BG_SYSTEM_NEUTRAL) +
            // PlaySoundToAll(BG_WS_SOUND_FLAGS_RESPAWNED).
            bg_announce_to_all(world, WSG_FLAGS_PLACED_MESSAGE);
            world.play_sound_to_all(WSG_SOUND_FLAGS_RESPAWNED);
        }
    }
}

// The flag objects' own use and the two flag spell scripts. A flag is taken through a spell cast,
// not a direct state change: the object casts its `pickupSpell` at the user, whose script has the
// user cast the carrier aura, whose `SEND_EVENT` tells the battleground.
impl MapState {
    /// `GameObject::Use`'s `GAMEOBJECT_TYPE_FLAGSTAND` arm: a living, vulnerable player has the
    /// stand cast its `flagstand.pickupSpell` (`data1`) at them, untriggered — `CheckCast` vets it
    /// with the stand as the caster and `SMSG_SPELL_START` announces it from the stand.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1955-1972, then the
    /// `new Spell(spellCaster, …, triggeredFlags = 0)` → `SpellStart` tail at :2014-2033)
    pub(super) fn use_flag_stand(&mut self, user: ObjectGuid, object: ObjectGuid) {
        if !user.is_player() || !self.can_use_battleground_object(user) {
            return;
        }
        let Some(Entity::GameObject(go)) = self.sim.map.get(object) else {
            return;
        };
        let pickup = go.data[1];
        if pickup != 0 {
            self.begin_gameobject_cast(object, pickup, user, Instant::now());
        }
        self.despawn_deactivated_wsg_flags();
    }

    /// `GameObject::Use`'s `GAMEOBJECT_TYPE_FLAGDROP` arm: in a battleground, a living, vulnerable
    /// player's click first raises the dropped flag's `flagdrop.eventID` (`data1`) with the object as
    /// its source and the player as its target — the battleground answers the flag's own team,
    /// whose click returns it — and then has the object cast its `flagdrop.pickupSpell` (`data2`) at
    /// them, as a stand does.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1987-2008)
    pub(super) fn use_flag_drop(&mut self, user: ObjectGuid, object: ObjectGuid) {
        if !user.is_player()
            || !self.can_use_battleground_object(user)
            || !matches!(self.sim.kind, super::MapKind::Battleground(_))
        {
            return;
        }
        let Some(Entity::GameObject(go)) = self.sim.map.get(object) else {
            return;
        };
        let (event, pickup) = (go.data[1], go.data[2]);
        if event == 0 {
            return;
        }
        self.start_events(event, object, user);
        if pickup != 0 {
            self.begin_gameobject_cast(object, pickup, user, Instant::now());
        }
        self.despawn_deactivated_wsg_flags();
    }

    /// `Player::CanUseBattleGroundObject`: a living player who is not immune to every school.
    /// upstream: classic/src/game/Entities/Player.cpp (:19187-19193, `isTotalImmune` :19195-19207)
    fn can_use_battleground_object(&self, player: ObjectGuid) -> bool {
        /// `SPELL_SCHOOL_MASK_ALL`. upstream: SharedDefines.h
        const SPELL_SCHOOL_MASK_ALL: u32 = 0x7F;
        matches!(self.sim.map.get(player), Some(Entity::Player(p)) if !p.is_dead())
            && !self
                .sim
                .aura
                .school_immune_mask(player, SPELL_SCHOOL_MASK_ALL)
    }

    /// Takes the dropped flags a Warsong Gulch event deactivated off the field, now that the use
    /// or cast that raised it is done with them.
    fn despawn_deactivated_wsg_flags(&mut self) {
        self.with_battleground(|bg, world| {
            if let BgMode::Wsg(wsg) = &mut bg.mode {
                wsg.despawn_deactivated_flags(world);
            }
        });
    }

    /// `StartEvents_Event`: a scripted event goes first to its native handler, then — for a unit
    /// or object source — to the battleground's `HandleEvent` on a battleground map, or to the
    /// outdoor-PvP script of the source's zone anywhere else, and only when none fully handled it
    /// to its `dbscripts_on_event` rows.
    ///
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `StartEvents_Event` (:3445-3483)
    pub(super) fn start_events(&mut self, event: u32, source: ObjectGuid, target: ObjectGuid) {
        if self.dispatch_event_script(event, source, target) {
            return;
        }
        if source.is_unit() || source.is_game_object() {
            let handled = if matches!(self.sim.kind, super::MapKind::Battleground(_)) {
                self.with_battleground(|bg, world| bg.handle_event(world, event, source, target))
            } else {
                // "Use the go, because GOs don't move": a player's cached zone, any other
                // object's zone under it.
                let zone = self.event_source_zone(source);
                self.with_continent(|opvp, world| opvp.handle_event(world, zone, event, source))
            };
            if handled == Some(true) {
                return;
            }
        }
        self.start_event_dbscript(event, source, target, Instant::now());
    }

    /// The zone `StartEvents_Event` picks the outdoor-PvP script by: a player's cached zone, any
    /// other object's zone off the terrain under it.
    ///
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `StartEvents_Event` (:3459-3462 —
    /// `Player::GetCachedZoneId` / `WorldObject::GetZoneId`)
    fn event_source_zone(&mut self, source: ObjectGuid) -> u32 {
        let Some(entity) = self.sim.map.get(source) else {
            return 0;
        };
        let at = entity.position();
        if matches!(entity, Entity::Player(_)) {
            return at.zone;
        }
        let area = self.area_at(at.x, at.y, at.z).unwrap_or(0);
        self.sim.dbc.area_zone(area)
    }

    /// The target a `SEND_EVENT` effect raises its event with when a spell script names one:
    /// a flag-carrier aura's second effect raises it on its affective caster object — the flag the
    /// click passed along as the original caster, else the caster itself. `None` leaves the
    /// effect's own target.
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
    /// `FlagAuraBg::OnEffectExecute` (`if (effIdx == EFFECT_INDEX_1)
    /// spell->SetEventTarget(spell->GetAffectiveCasterObject())`), bound to 23333 / 23335 / 29519;
    /// classic/src/game/Spells/Spell.cpp `Spell::GetAffectiveCasterObject` (:7370-7380)
    pub(super) fn flag_aura_event_target(
        &self,
        caster: ObjectGuid,
        spell_id: u32,
        slot: usize,
    ) -> Option<ObjectGuid> {
        if slot != 1
            || !matches!(
                spell_id,
                bg_wsg::SPELL_WARSONG_FLAG
                    | bg_wsg::SPELL_SILVERWING_FLAG
                    | outdoor_pvp::SPELL_SILITHYST
            )
        {
            return None;
        }
        Some(
            self.sim
                .cast
                .original_caster
                .get(&(caster, spell_id))
                .copied()
                .unwrap_or(caster),
        )
    }

    /// A flag click (Alliance Flag Click 23383 / Horde Flag Click 23384) landing on `target`: the
    /// clicker casts the carrier aura of that flag (Silverwing Flag 23335 / Warsong Flag 23333) on
    /// themselves — untriggered, but off the global cooldown, beside whatever they are casting and
    /// hidden from the combat log — with the flag object as the original caster, so the aura's
    /// event names the flag.
    ///
    /// A click on a dropped flag by the flag's own team is a return, already handled by the dropped
    /// flag's own event, and casts nothing. Upstream tells the two apart by the team of the player
    /// whose drop spawned the flag, so a flag whose dropper has left the map is "returned" by
    /// handing its own team the carrier aura; a click on a team's own base flag, or on any flag
    /// outside a match in progress, likewise hands out an aura with no carry behind it. The port
    /// judges by the flag's own team and the match status instead: `UPSTREAM_BUGS.md` (A Warsong
    /// Gulch flag click hands out a carrier aura nobody carries).
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
    /// `FlagClickBg::OnEffectExecute` — `target->CastSpell(target, spellId, TRIGGERED_IGNORE_GCD |
    /// TRIGGERED_HIDE_CAST_IN_COMBAT_LOG | TRIGGERED_IGNORE_CURRENT_CASTED_SPELL, nullptr, nullptr,
    /// spell->GetTrueCaster()->GetObjectGuid())`. Its `OnCheckCast` arms name 23333 / 23335, which
    /// the script is never bound to (`spell_scripts` binds `spell_flag_click_bg` to 23383 / 23384
    /// only), so they never run.
    pub(super) fn flag_click(&mut self, caster: ObjectGuid, spell_id: u32, target: ObjectGuid) {
        let aura = match spell_id {
            SPELL_ALLIANCE_FLAG_CLICK => bg_wsg::SPELL_SILVERWING_FLAG,
            SPELL_HORDE_FLAG_CLICK => bg_wsg::SPELL_WARSONG_FLAG,
            _ => return,
        };
        // Only a player uses a flag object: `GameObject::Use`'s FLAGSTAND / FLAGDROP arms return
        // for any other user.
        let Some(team) = self.player_team(target) else {
            return;
        };
        if let Some(Entity::GameObject(go)) = self.sim.map.get(caster) {
            let (entry, kind) = (go.entry, go.go_type);
            match kind {
                // "return of own flag already handled".
                crate::entities::go_type::FLAGDROP if wsg_team_of_drop_go(entry) == Some(team) => {
                    return;
                }
                crate::entities::go_type::FLAGSTAND => {
                    let in_progress = self
                        .with_battleground(|bg, _| bg.shared.in_progress())
                        .unwrap_or(false);
                    if !in_progress || wsg_flag_team_of_go(entry) == Some(team) {
                        return;
                    }
                }
                _ => {}
            }
        }
        // "misusing original caster to pass along original flag GO".
        let key = (target, aura);
        let previous = self.sim.cast.original_caster.insert(key, caster);
        self.sim.cast.next_ignore_gcd = true;
        self.sim.cast.next_ignore_current_cast = true;
        self.sim.cast.next_hide_in_combat_log = true;
        self.cast_untriggered(target, aura, target);
        match previous {
            Some(previous) => self.sim.cast.original_caster.insert(key, previous),
            None => self.sim.cast.original_caster.remove(&key),
        };
    }
}

// Generic "do X to everyone on this map" utilities. Not battleground-specific — the battleground
// event handlers are just their only current callers — so they live on `MapState`, not the BG types.
/// Awards a flag capture's reputation to every scoring-team member (Silverwing Sentinels for the
/// Alliance, Warsong Outriders for the Horde). upstream: `BattleGroundWS::EventPlayerCapturedFlag`
/// → `RewardReputationToTeam(team == ALLIANCE ? 890 : 889, m_reputationCapture, team)`.
fn wsg_reward_reputation(world: &mut MapState, team: bg_wsg::Team, weekend: bool) {
    let faction = match team {
        bg_wsg::Team::Alliance => WSG_REP_FACTION_ALLIANCE,
        bg_wsg::Team::Horde => WSG_REP_FACTION_HORDE,
    };
    let amount = wsg_capture_reputation(weekend);
    let recipients: Vec<ObjectGuid> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter(|&guid| world.player_team(guid) == Some(team))
        .collect();
    for player in recipients {
        world.modify_reputation(
            player,
            faction,
            amount,
            crate::hooks::ReputationSource::Battleground,
        );
    }
}

/// Sends a battleground system chat line to every player in the instance. `sender` (the acting
/// player, or `EMPTY`) fills the client-side `$n` substitution; the `$NNNNW` worldstate references
/// the client fills too. upstream: `BattleGround::SendMessage2ToAll` / `SendMessageToAll` (the
/// `CHAT_MSG_BG_SYSTEM_*` broadcast).
fn bg_system_message_to_all(world: &MapState, message: &str, chat_type: u32, sender: ObjectGuid) {
    let players: Vec<ObjectGuid> = world.sim.sessions.keys().copied().collect();
    let (opcode, body) = chat_wire::ChatSpeaker::from_unit(chat_type, sender).plain(message);
    for player in players {
        world.send_raw(player, opcode, body.clone());
    }
}

/// Broadcasts the live participant-list notice for `subject` — `SMSG_BATTLEGROUND_PLAYER_JOINED`
/// (`0x2EC`) or `SMSG_BATTLEGROUND_PLAYER_LEFT` (`0x2ED`) — to everyone on `subject`'s own team in
/// this match, the subject themself excepted.
///
/// This is the *live* roster feed the client's battleground score frame keeps between updates;
/// `MSG_PVP_LOG_DATA` only carries the full table when it is asked for (and at the end). Own team
/// only, and never echoed to the subject: upstream passes the acting player as `sender` with
/// `toSelf = false`. upstream: `BattleGround::AddPlayer` / `BattleGround::RemovePlayerAtLeave` →
/// `SendPacketToTeam(team, data, player, false)`.
pub(super) fn bg_broadcast_roster_notice(
    world: &MapState,
    subject: ObjectGuid,
    notice: RosterNotice,
) {
    let Some(team) = world.player_team(subject) else {
        return;
    };
    bg_broadcast_roster_notice_to_team(world, subject, team, notice);
}

/// One of the two roster-notice builders — [`wire::server::bg::player_joined`] or
/// [`wire::server::bg::player_left`]. They share a body and differ only in opcode, so the broadcast
/// below takes the builder itself rather than an opcode plus a separately built body.
pub(super) type RosterNotice = fn(u64) -> (wire::ServerOpcode, Vec<u8>);

/// [`bg_broadcast_roster_notice`] for a subject who is no longer on the map to read a team off —
/// the participant whose five-minute offline hold has just lapsed, announced to the side whose slot
/// they were holding. Everyone on `team` hears it; the subject is skipped as ever, which here is
/// only belt and braces since they are offline.
///
/// upstream: `BattleGround::RemovePlayerAtLeave` reached from the offline-queue expiry in
/// `BattleGround::Update`, where `sObjectMgr.GetPlayer(playerGuid)` is null and the team therefore
/// comes from the roster entry (`GetPlayerTeam`), not from the player object.
pub(super) fn bg_broadcast_roster_notice_to_team(
    world: &MapState,
    subject: ObjectGuid,
    team: bg_wsg::Team,
    notice: RosterNotice,
) {
    let (opcode, body) = notice(subject.raw());
    let recipients: Vec<ObjectGuid> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter(|&guid| guid != subject && world.player_team(guid) == Some(team))
        .collect();
    for guid in recipients {
        world.send_raw(guid, opcode, body.clone());
    }
}

/// A participant's five-minute offline hold has lapsed unclaimed: their slot is gone for good, so
/// the side that was holding it hears `SMSG_BATTLEGROUND_PLAYER_LEFT` and the client drops them out
/// of its battleground score frame — rather than listing a long-departed name until the final
/// whistle.
///
/// The world registry owns the holds (they outlive any one map task), so this arrives as a
/// [`MapCommand::BattlegroundHoldExpired`](super::MapCommand) addressed at the match's own map task,
/// which is the only place the recipients' sessions live. `alliance` is the side whose slot was
/// held, taken from the hold — the departed player is not here to be asked.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp — `BattleGround::Update`'s offline-queue
/// expiry calling `RemovePlayerAtLeave(guid, true, true)`, whose `participant` arm builds
/// `BuildPlayerLeftBattleGroundPacket` and `SendPacketToTeam`s it. (`EventPlayerLoggedOut`, which
/// armed the hold, deliberately sends nothing — this is the separate announcement of the removal
/// that the hold was deferring.)
pub(crate) fn bg_offline_hold_expired(
    shared: &mut BgShared,
    world: &MapState,
    player: ObjectGuid,
    alliance: bool,
) {
    // The command is addressed at the hold's own `(map_id, instance_id)`, so this is belt and
    // braces — a map that is not running a match has no roster to announce a departure from.
    if !matches!(world.sim.kind, super::MapKind::Battleground(_)) {
        return;
    }
    let team = if alliance {
        bg_wsg::Team::Alliance
    } else {
        bg_wsg::Team::Horde
    };
    shared.roster.remove(&player);
    shared.scores.remove(&player);
    bg_broadcast_roster_notice_to_team(world, player, team, wire::server::bg::player_left);
}

/// The premature-finish warning to broadcast, if the countdown just crossed an announcement boundary
/// between the previous tick's `previous` remaining and this tick's `remaining`. Strictly above a
/// minute left the boundary is each whole minute; at or below a minute it is each 15 seconds. The
/// number announced is the **previous** value, not the new one — upstream passes
/// `m_prematureCountDownTimer` (pre-subtraction) while testing the post-subtraction `newtime`, so the
/// first line of a 5-minute countdown reads "5 mins", not "4". Both strings are their `mangos_string`
/// rows verbatim (750 / 751), and the line is `CHAT_MSG_SYSTEM`, not a battleground system type.
/// Pure, so it is testable without a map. upstream: the
/// `LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING[_SECS]` block of `BattleGround::Update`.
fn premature_finish_warning(remaining: Duration, previous: Duration) -> Option<String> {
    /// `mangos_string` 750, `LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING` (`Language.h:766`).
    const MINUTES: &str = "Not enough players. This game will close in {} mins.";
    /// `mangos_string` 751, `LANG_BATTLEGROUND_PREMATURE_FINISH_WARNING_SECS` (`Language.h:767`).
    const SECONDS: &str = "Not enough players. This game will close in {} seconds.";
    let (new_ms, old_ms) = (remaining.as_millis(), previous.as_millis());
    if new_ms > 60_000 {
        (new_ms / 60_000 != old_ms / 60_000)
            .then(|| MINUTES.replace("{}", &(old_ms / 60_000).to_string()))
    } else {
        (new_ms / 15_000 != old_ms / 15_000)
            .then(|| SECONDS.replace("{}", &(old_ms / 1_000).to_string()))
    }
}

/// The `Holidays.dbc` id of `bg_type`'s Call to Arms weekend. upstream:
/// `BattleGroundMgr::BgTypeToWeekendHolidayId`.
pub(crate) const fn bg_weekend_holiday(bg_type: bg::BattlegroundType) -> u16 {
    match bg_type {
        bg::BattlegroundType::AlteracValley => HOLIDAY_CALL_TO_ARMS_AV,
        bg::BattlegroundType::WarsongGulch => HOLIDAY_CALL_TO_ARMS_WS,
        bg::BattlegroundType::ArathiBasin => HOLIDAY_CALL_TO_ARMS_AB,
    }
}

/// Whether `bg_type`'s Call to Arms holiday weekend is running right now, read off this map's
/// applied game events. upstream: `BattleGroundMgr::IsBgWeekend` →
/// `GameEventMgr::IsActiveHoliday(BgTypeToWeekendHolidayId(bgTypeId))`.
fn is_bg_weekend(world: &MapState, bg_type: bg::BattlegroundType) -> bool {
    world
        .sim
        .events
        .store
        .is_active_holiday(&world.sim.events.applied, bg_weekend_holiday(bg_type))
}

/// Reputation one Warsong Gulch flag capture pays the scoring team. upstream:
/// `BattleGroundWS::Reset` → `m_reputationCapture`.
pub(crate) const fn wsg_capture_reputation(weekend: bool) -> i32 {
    if weekend {
        WSG_CAPTURE_REPUTATION_WEEKEND
    } else {
        WSG_CAPTURE_REPUTATION
    }
}

/// Bonus-honor kill-equivalents a Warsong Gulch win pays the winners. upstream:
/// `BattleGroundWS::Reset` → `m_honorWinKills`, spent in `BattleGroundWS::EndBattleGround`.
pub(crate) const fn wsg_win_kills(weekend: bool) -> u32 {
    if weekend {
        WSG_HONOR_WIN_KILLS_WEEKEND
    } else {
        WSG_HONOR_WIN_KILLS
    }
}

/// Bonus-honor kill-equivalents a finished Warsong Gulch pays each team, win or lose. upstream:
/// `BattleGroundWS::Reset` → `m_honorEndKills`, paid here the way `BattleGroundAB::EndBattleGround`
/// pays its "complete `map_end` rewards (even if no team wins)".
pub(crate) const fn wsg_map_complete_kills(weekend: bool) -> u32 {
    if weekend {
        WSG_HONOR_MAP_COMPLETE_KILLS_WEEKEND
    } else {
        WSG_HONOR_MAP_COMPLETE_KILLS
    }
}

/// Reputation for slaying the enemy general. upstream: `BattleGroundAV::Reset` → `m_repBoss`.
pub(crate) const fn av_rep_boss(weekend: bool) -> i32 {
    if weekend {
        AV_REP_BOSS_WEEKEND
    } else {
        AV_REP_BOSS
    }
}

/// Reputation for slaying the enemy captain. upstream: `m_repCaptain`.
pub(crate) const fn av_rep_captain(weekend: bool) -> i32 {
    if weekend {
        AV_REP_CAPTAIN_WEEKEND
    } else {
        AV_REP_CAPTAIN
    }
}

/// Reputation for destroying an enemy tower. upstream: `m_repTowerDestruction`.
pub(crate) const fn av_rep_tower(weekend: bool) -> i32 {
    if weekend {
        AV_REP_TOWER_WEEKEND
    } else {
        AV_REP_TOWER
    }
}

/// End-game reputation per surviving home tower. upstream: `m_repSurviveTower`.
pub(crate) const fn av_rep_surviving_tower(weekend: bool) -> i32 {
    if weekend {
        AV_REP_SURVIVING_TOWER_WEEKEND
    } else {
        AV_REP_SURVIVING_TOWER
    }
}

/// End-game reputation for a surviving captain. upstream: `m_repSurviveCaptain`.
pub(crate) const fn av_rep_surviving_captain(weekend: bool) -> i32 {
    if weekend {
        AV_REP_SURVIVING_CAPTAIN_WEEKEND
    } else {
        AV_REP_SURVIVING_CAPTAIN
    }
}

/// End-game reputation per held graveyard. upstream: `m_repOwnedGrave`.
pub(crate) const fn av_rep_owned_grave(weekend: bool) -> i32 {
    if weekend {
        AV_REP_OWNED_GRAVE_WEEKEND
    } else {
        AV_REP_OWNED_GRAVE
    }
}

/// End-game reputation per held mine. upstream: `m_repOwnedMine`.
pub(crate) const fn av_rep_owned_mine(weekend: bool) -> i32 {
    if weekend {
        AV_REP_OWNED_MINE_WEEKEND
    } else {
        AV_REP_OWNED_MINE
    }
}

/// Raw honor both teams get for completing an Alterac Valley match (0 outside the weekend, so
/// nothing is paid). upstream: `m_honorMapComplete`.
pub(crate) const fn av_map_complete_honor(weekend: bool) -> u32 {
    if weekend {
        AV_HONOR_MAP_COMPLETE_WEEKEND
    } else {
        AV_HONOR_MAP_COMPLETE
    }
}

/// Which of the three announced start-delay events a countdown line belongs to. The first
/// (two-minute) event announces nothing: all three battlegrounds set `m_startMessageIds[FIRST] = 0`
/// and the send is guarded on it. upstream: `BG_STARTING_EVENT_{SECOND,THIRD,FOURTH}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BgStartPhase {
    /// One minute to go. upstream: `LANG_BG_{WS,AB,AV}_START_ONE_MINUTE`.
    OneMinute,
    /// Thirty seconds to go. upstream: `LANG_BG_{WS,AB,AV}_START_HALF_MINUTE`.
    HalfMinute,
    /// The doors are open. upstream: `LANG_BG_{WS,AB,AV}_HAS_BEGUN`.
    Begun,
}

/// The countdown line `bg_type` announces at `phase`, verbatim from `mangos_string` (602/603/604
/// Warsong Gulch, 661/662/663 Arathi Basin, 784/785/786 Alterac Valley). The three battlegrounds do
/// not share a wording, so this cannot be built from a battleground name. upstream:
/// `m_startMessageIds[...]` per `BattleGround{WS,AB,AV}` constructor.
pub(crate) const fn bg_start_message(
    bg_type: bg::BattlegroundType,
    phase: BgStartPhase,
) -> &'static str {
    match (bg_type, phase) {
        (bg::BattlegroundType::WarsongGulch, BgStartPhase::OneMinute) => {
            "The battle for Warsong Gulch begins in 1 minute."
        }
        (bg::BattlegroundType::WarsongGulch, BgStartPhase::HalfMinute) => {
            "The battle for Warsong Gulch begins in 30 seconds. Prepare yourselves!"
        }
        (bg::BattlegroundType::WarsongGulch, BgStartPhase::Begun) => {
            "Let the battle for Warsong Gulch begin!"
        }
        (bg::BattlegroundType::ArathiBasin, BgStartPhase::OneMinute) => {
            "The Battle for Arathi Basin begins in 1 minute."
        }
        (bg::BattlegroundType::ArathiBasin, BgStartPhase::HalfMinute) => {
            "The Battle for Arathi Basin begins in 30 seconds. Prepare yourselves!"
        }
        (bg::BattlegroundType::ArathiBasin, BgStartPhase::Begun) => {
            "The Battle for Arathi Basin has begun!"
        }
        (bg::BattlegroundType::AlteracValley, BgStartPhase::OneMinute) => {
            "1 minute until the battle for Alterac Valley begins."
        }
        (bg::BattlegroundType::AlteracValley, BgStartPhase::HalfMinute) => {
            "30 seconds until the battle for Alterac Valley begins. Prepare yourselves!"
        }
        (bg::BattlegroundType::AlteracValley, BgStartPhase::Begun) => {
            "The battle for Alterac Valley has begun!"
        }
    }
}

/// How far from its start spawn a team may wander before the doors open. upstream:
/// `battleground_template.StartMaxDist` → `BattleGround::GetStartMaxDist` (75 / 75 / 100).
pub(crate) const fn bg_start_max_dist(bg_type: bg::BattlegroundType) -> f32 {
    match bg_type {
        bg::BattlegroundType::WarsongGulch | bg::BattlegroundType::ArathiBasin => 75.0,
        bg::BattlegroundType::AlteracValley => 100.0,
    }
}

/// A team's start spawn as `(x, y, z, orientation)`, from the `world_safe_locs` row
/// `battleground_template.AllianceStartLoc`/`HordeStartLoc` names (769/770 Warsong Gulch, 890/889
/// Arathi Basin, 611/610 Alterac Valley). Pinned here because the templates the queue loads live on
/// the world loop, not the map task. upstream: `BattleGround::GetTeamStartLoc`.
#[expect(
    clippy::approx_constant,
    reason = "the Warsong Gulch alliance spawn's stored orientation, not an intended pi"
)]
pub(crate) const fn bg_team_start_loc(
    bg_type: bg::BattlegroundType,
    team: bg_wsg::Team,
) -> (f32, f32, f32, f32) {
    match (bg_type, team) {
        (bg::BattlegroundType::WarsongGulch, bg_wsg::Team::Alliance) => {
            (1519.53, 1481.87, 352.024, 3.14159)
        }
        (bg::BattlegroundType::WarsongGulch, bg_wsg::Team::Horde) => {
            (933.331, 1433.72, 345.536, 0.0)
        }
        (bg::BattlegroundType::ArathiBasin, bg_wsg::Team::Alliance) => {
            (1313.9, 1310.74, -9.010_43, 3.83972)
        }
        (bg::BattlegroundType::ArathiBasin, bg_wsg::Team::Horde) => {
            (684.014, 681.22, -12.9159, 0.802_851)
        }
        (bg::BattlegroundType::AlteracValley, bg_wsg::Team::Alliance) => {
            (873.002, -491.284, 96.5419, 3.92699)
        }
        (bg::BattlegroundType::AlteracValley, bg_wsg::Team::Horde) => {
            (-818.557, -619.255, 54.0389, 2.02458)
        }
    }
}

/// Puts every player who has strayed farther than the battleground's start-max-dist from their
/// team's start spawn back on it — the start pen enforced while the gates are shut. A player whose
/// team cannot be resolved is left alone. upstream: the `IsWithinDist3d(x, y, z, maxDist)` →
/// `TeleportTo(GetMapId(), x, y, z, o)` sweep in `BattleGround::Update`'s `STATUS_WAIT_JOIN` arm.
fn bg_return_strays_to_start(world: &mut MapState, bg_type: bg::BattlegroundType) {
    let max_dist = bg_start_max_dist(bg_type);
    let strays: Vec<(ObjectGuid, (f32, f32, f32, f32))> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter_map(|guid| {
            let team = world.player_team(guid)?;
            let start = bg_team_start_loc(bg_type, team);
            let at = world.sim.map.get(guid)?.position();
            let (dx, dy, dz) = (at.x - start.0, at.y - start.1, at.z - start.2);
            (dx.mul_add(dx, dy.mul_add(dy, dz * dz)) > max_dist * max_dist).then_some((guid, start))
        })
        .collect();
    for (player, (x, y, z, orientation)) in strays {
        let map = world.sim.map_id;
        world.teleport_player(
            player,
            Position {
                map,
                zone: 0,
                x,
                y,
                z,
                orientation,
            },
        );
    }
}

/// Opens every start gate on this battleground map (they spawn closed and are opened exactly once).
/// upstream: `OpenDoorEvent(BG_EVENT_DOOR)` → `DoorOpen` → `UseDoorOrButton(RESPAWN_ONE_DAY)`.
fn bg_open_start_doors(world: &mut MapState, now: Instant) {
    let doors: Vec<ObjectGuid> = world
        .sim
        .map
        .iter()
        .filter_map(|entity| match entity {
            Entity::GameObject(object) if BG_DOOR_ENTRIES.contains(&object.entry) => {
                Some(object.guid)
            }
            _ => None,
        })
        .collect();
    for door in doors {
        world.change_door(door, true, BG_DOOR_OPEN_SECS, false, now);
    }
}

/// Sends a battleground-system announcement to everyone on the map. upstream:
/// `BattleGround::SendMessageToAll` with `CHAT_MSG_BG_SYSTEM_NEUTRAL`.
fn bg_announce_to_all(world: &MapState, message: &str) {
    bg_system_message_to_all(
        world,
        message,
        wire::server::chat::CHAT_MSG_BG_SYSTEM_NEUTRAL,
        ObjectGuid::EMPTY,
    );
}

/// Tells a player who stepped into the *other* faction's battleground exit portal that only that
/// faction may use it — they are not ported out. `owner` is the faction the portal belongs to.
/// upstream: `HandleAreaTrigger` → `SendNotification(LANG_BATTLEGROUND_ONLY_{ALLIANCE,HORDE}_USE)`.
pub(super) fn bg_wrong_faction_exit_notice(
    world: &MapState,
    player: ObjectGuid,
    owner: bg_wsg::Team,
) {
    let message = match owner {
        bg_wsg::Team::Alliance => BG_ONLY_ALLIANCE_USE_NOTICE,
        bg_wsg::Team::Horde => BG_ONLY_HORDE_USE_NOTICE,
    };
    let (opcode, body) = chat::notification(message);
    world.send_raw(player, opcode, body);
}

/// `mangos_string` 752 / 753 verbatim — no trailing full stop, no exclamation mark, and "the
/// Alliance" rather than "Alliance players". upstream: `LANG_BATTLEGROUND_ONLY_ALLIANCE_USE` (752) /
/// `LANG_BATTLEGROUND_ONLY_HORDE_USE` (753), ids from `Language.h:768-769`.
const BG_ONLY_ALLIANCE_USE_NOTICE: &str = "Only the Alliance can use that portal";
/// See [`BG_ONLY_ALLIANCE_USE_NOTICE`].
const BG_ONLY_HORDE_USE_NOTICE: &str = "Only the Horde can use that portal";
/// `mangos_string` 715 verbatim. upstream: `LANG_YOUR_BG_LEVEL_REQ_ERROR` (715, `Language.h:729`).
const BG_LEVEL_REQ_NOTICE: &str = "You don't meet Battleground level requirements";

/// The bracket a battleground's own minimum level puts it in — upstream's
/// `battleground_bracket = GetMinLevel() / 10`, recorded on the finished-match row.
///
/// The map does not carry its `battleground_template`, so the minimum comes from the type. These are
/// the shipped `battleground_template.MinLvl` values, and a realm that edits them only shifts the
/// recorded bracket of a log nothing reads back.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround` (:739)
const fn bg_bracket_id(bg_type: bg::BattlegroundType) -> u8 {
    // The shipped `battleground_template.MinLvl`, divided by ten as upstream divides it.
    let min_level: u8 = match bg_type {
        bg::BattlegroundType::AlteracValley => 51,
        bg::BattlegroundType::WarsongGulch => 10,
        bg::BattlegroundType::ArathiBasin => 20,
    };
    min_level / 10
}

/// Rewards every player at match end: the winning team gets the winner's mark (3) + the win
/// quest credit, the losing team gets the loser's mark (1). The marks/credit are granted by
/// casting the per-battleground reward spells. upstream: `BattleGround::EndBattleGround` →
/// `RewardMark(ITEM_WINNER_COUNT)` + `RewardQuestComplete` for winners, `RewardMark(ITEM_LOSER_COUNT)`
/// for losers.
#[expect(
    clippy::too_many_lines,
    reason = "the exact EndBattleGround ordering is one behavioral transaction: persist, freeze, settle, reward, status, and announce"
)]
fn bg_end_battleground(
    world: &mut MapState,
    shared: &mut BgShared,
    bg_type: bg::BattlegroundType,
    winner: Option<bg_wsg::Team>,
) {
    // `Battleground.ScoreStatistics`: log the finished match for out-of-game reporting. Written
    // from the one funnel every end path reaches, and off the map thread — nothing in the server
    // reads the table, so a slow write must not stall the port-out.
    // upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround`'s
    // `if (CONFIG_BOOL_BATTLEGROUND_SCORE_STATISTICS)` insert (:733-745)
    if world.sim.config.battleground.score_statistics {
        let (pool, instance_id) = (world.sim.pool.clone(), world.sim.instance_id);
        // The statistics encoding is intentionally reversed from TeamIndex: Horde 0, Alliance 1,
        // draw 2. upstream: `EndBattleGround`'s `bgScoresWinner` assignment.
        let bracket = bg_bracket_id(bg_type);
        let winner_team = bg_winner_code(winner);
        let type_id = u8::try_from(bg_type.id()).unwrap_or(0);
        let scores: Vec<_> = shared
            .roster
            .keys()
            .filter(|guid| world.sim.sessions.contains_key(guid))
            .map(|&guid| {
                (
                    guid.counter(),
                    shared
                        .scores
                        .get(&guid)
                        .copied()
                        .unwrap_or_else(|| bg::BgPlayerScore::new(bg_type)),
                )
            })
            .collect();
        tokio::spawn(async move {
            if let Err(err) = crate::entities::record_battleground_result(
                &pool,
                instance_id,
                winner_team,
                bracket,
                type_id,
                &scores,
            )
            .await
            {
                tracing::error!(
                    ?err,
                    instance_id,
                    "could not record the battleground result"
                );
            }
        });
    }
    // Out of the free-slot queue first, before anything else here runs: the moment the match is
    // decided the cross-map queue must stop inviting players into it, or a late arrival lands alone
    // on a finished map. This is the one funnel every end path reaches (the three `Won` arms and the
    // premature finish), which is exactly the shape upstream has — `RemovedFromBgFreeSlotQueue(true)`
    // is the FIRST statement of `EndBattleGround`, ahead of the marks, the freeze and the announce.
    // upstream: `BattleGround::EndBattleGround`'s opening `RemovedFromBgFreeSlotQueue(true)`.
    world
        .sim
        .script_services
        .world
        .battleground_ended(world.sim.instance_id);
    // The match leaves `STATUS_IN_PROGRESS` for good. upstream: `EndBattleGround`'s
    // `SetStatus(STATUS_WAIT_LEAVE)`.
    shared.ended = true;
    // upstream Eluna: BG_EVENT_ON_END — the shared end-of-match funnel for every battleground.
    // Keyless map-scoped server event; the drain reads the map/instance off the task.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(super::gossip_state::PendingPluginEvent::BgEnd {
            winner: bg_winner_code(winner),
        });
    let (mark_winner, mark_loser, quest) = match bg_type {
        bg::BattlegroundType::WarsongGulch => (
            SPELL_WS_MARK_WINNER,
            SPELL_WS_MARK_LOSER,
            SPELL_WS_QUEST_REWARD,
        ),
        bg::BattlegroundType::ArathiBasin => (
            SPELL_AB_MARK_WINNER,
            SPELL_AB_MARK_LOSER,
            SPELL_AB_QUEST_REWARD,
        ),
        bg::BattlegroundType::AlteracValley => (
            SPELL_AV_MARK_WINNER,
            SPELL_AV_MARK_LOSER,
            SPELL_AV_QUEST_REWARD,
        ),
    };
    bg_freeze_creatures(world);
    let players: Vec<(ObjectGuid, bool)> = world
        .sim
        .sessions
        .keys()
        .map(|&guid| {
            (
                guid,
                winner.is_some_and(|team| world.player_team(guid) == Some(team)),
            )
        })
        .collect();
    // Settle every player before the rewards: a priest in Spirit of Redemption drops the form (and
    // dies with it), the dead are raised where they lie, and the living are pulled out of combat —
    // "needed cause else in av some creatures will kill the players at the end". upstream: the
    // per-player head of `BattleGround::EndBattleGround`.
    for &(player, _) in &players {
        bg_settle_player_at_end(world, player);
    }
    // The win fanfare to the winners. upstream: PlaySoundToTeam(SOUND_{ALLIANCE,HORDE}_WINS).
    let sound = winner.map(|team| {
        wire::server::sound::play_sound(match team {
            bg_wsg::Team::Alliance => SOUND_ALLIANCE_WINS,
            bg_wsg::Team::Horde => SOUND_HORDE_WINS,
        })
    });
    for &(player, won) in &players {
        if won {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(
                world,
                player,
                mark_winner,
                player,
                0,
                None,
                None,
                true,
            );
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(world, player, quest, player, 0, None, None, true);
            if let Some((opcode, body)) = &sound {
                world.send_raw(player, *opcode, body.clone());
            }
        } else {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(world, player, mark_loser, player, 0, None, None, true);
        }
        // With the rewards paid, the match is over for this player: their pets stop fighting too,
        // and they are pinned where they stand for the scoreboard linger. upstream: the
        // `plr->CombatStopWithPets(true); BlockMovement(plr);` pair that closes the per-player loop.
        world.combat_stop_with_pets(player, true);
        bg_block_movement(world, player);
    }
    // The final PvP log precedes the end-status clock. upstream: the two packet builds at the tail
    // of `EndBattleGround`'s per-player loop; sharing one body across recipients preserves the same
    // order without rebuilding identical bytes for each player.
    shared.broadcast_pvp_log_data(world, bg_type);
    for &(player, _) in &players {
        let roster = shared
            .roster
            .get(&player)
            .copied()
            .unwrap_or(BgRosterPlayer {
                team: world.player_team(player).unwrap_or(bg_wsg::Team::Horde),
                queue_slot: 0,
                client_instance_id: 0,
            });
        let (opcode, body) = wire::server::bg::battlefield_status(
            roster.queue_slot,
            bg_type.map_id(),
            roster.client_instance_id,
            wire::server::bg::BattlefieldStatus::InProgress {
                auto_leave_ms: u32::try_from(bg::TIME_TO_AUTOREMOVE.as_millis())
                    .unwrap_or(u32::MAX),
                since_start_ms: u32::try_from(
                    Instant::now()
                        .saturating_duration_since(shared.formed_at)
                        .as_millis(),
                )
                .unwrap_or(u32::MAX),
            },
        );
        world.send_raw(player, opcode, body);
    }
    // Announce the winner to everyone, except in Alterac Valley (which has its own end flavor).
    // upstream: `if (winmsg_id && GetTypeId() != BATTLEGROUND_AV) SendMessageToAll(LANG_BG_*_WINS)`.
    if bg_type != bg::BattlegroundType::AlteracValley
        && let Some(winner) = winner
    {
        let message = match winner {
            bg_wsg::Team::Alliance => "The Alliance wins!",
            bg_wsg::Team::Horde => "The Horde wins!",
        };
        bg_announce_to_all(world, message);
    }
    // Alterac Valley's end flavor: the neutral herald announces the loser's general dead, then the
    // winner. upstream: the tail of `BattleGroundAV::EndBattleGround`, after
    // `BattleGround::EndBattleGround(winner)`.
    if bg_type == bg::BattlegroundType::AlteracValley
        && let Some(winner) = winner
    {
        let lines = match winner {
            bg_wsg::Team::Alliance => [AV_YELL_FROSTWOLF_DEAD, AV_YELL_ALLIANCE_WINS],
            bg_wsg::Team::Horde => [AV_YELL_STORMPIKE_DEAD, AV_YELL_HORDE_WINS],
        };
        // A draw has no winner and no dead general, so the herald stays silent. Upstream's `else`
        // arm also catches `TEAM_NONE` and yells the Horde's victory. See UPSTREAM_BUGS.md (Alterac
        // Valley's herald calls a draw for the Horde).
        for text_id in lines {
            av_creature_yell(world, AV_NPC_HERALD, text_id, None);
        }
    }
}

/// The winner byte shared by `MSG_PVP_LOG_DATA`, plugins, and PvP statistics.
/// upstream: classic/src/game/Globals/SharedDefines.h `BattleGroundWinner`.
const fn bg_winner_code(winner: Option<bg_wsg::Team>) -> u8 {
    match winner {
        Some(bg_wsg::Team::Horde) => 0,
        Some(bg_wsg::Team::Alliance) => 1,
        None => 2,
    }
}

/// `UNIT_FLAG_CLIENT_CONTROL_LOST` — the marker upstream sets alongside the "you do not steer
/// yourself" packet, so movement checks know the loss of control was server-initiated. Read by
/// number from `classic/src/game/Entities/Unit.h:471` (the same bit older cores, and this repo's
/// `crates/content` scripts, call `UNIT_FLAG_DISABLE_MOVE`).
/// upstream: `UNIT_FLAG_CLIENT_CONTROL_LOST`.
const UNIT_FLAG_CLIENT_CONTROL_LOST: u32 = 0x0000_0004;

/// Pins a player where they stand as the battleground ends: the client is told it no longer steers
/// its own character, and the server-initiated marker flag goes up. Nothing hands control back here
/// — every way out of a decided battleground is a map change, and the client restores its own
/// control on one (upstream says so at the call site); [`bg_release_client_control`] only clears the
/// marker. upstream: `BattleGround::BlockMovement` (`UpdateClientControl(player, false)` +
/// `SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)`).
fn bg_block_movement(world: &mut MapState, player: ObjectGuid) {
    world.send_client_control(player, player, false);
    world.set_unit_flag_bit(player, UNIT_FLAG_CLIENT_CONTROL_LOST, true);
}

/// Clears the "server took your control away" marker as a player leaves the battleground, on either
/// way out (the exit portal, or the end-of-linger port home). upstream: the
/// `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)` at the head of
/// `BattleGround::RemovePlayerAtLeave` ("Remove flag set in `BattleGround::BlockMovement()`").
fn bg_release_client_control(world: &mut MapState, player: ObjectGuid) {
    world.set_unit_flag_bit(player, UNIT_FLAG_CLIENT_CONTROL_LOST, false);
}

/// Freezes every battleground creature the moment the match is decided: each one that is not
/// player-controlled becomes immune to players and NPCs and is stunned, so nothing can go on
/// fighting (or killing) during the end-of-match linger. A pet or charmed creature is left alone.
/// upstream: the `objectStore.begin<Creature>()` loop in `BattleGround::EndBattleGround`
/// (`IsClientControlled` skip → `SetImmuneToNPC(true)` + `SetImmuneToPlayer(true)` +
/// `SetStunned(true)`).
fn bg_freeze_creatures(world: &mut MapState) {
    /// `UNIT_FLAG_IMMUNE_TO_PLAYER` / `_NPC` / `UNIT_FLAG_STUNNED`. upstream: UnitDefines.h.
    const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
    const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
    const UNIT_FLAG_STUNNED: u32 = 0x0004_0000;
    let creatures: Vec<ObjectGuid> = world
        .sim
        .map
        .iter()
        .filter_map(|entity| match entity {
            Entity::Creature(creature) => Some(creature.guid),
            _ => None,
        })
        .filter(|&guid| world.player_controller_of(guid).is_none())
        .collect();
    for creature in creatures {
        world.set_unit_flag_bit(creature, UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        world.set_unit_flag_bit(creature, UNIT_FLAG_IMMUNE_TO_NPC, true);
        world.set_unit_flag_bit(creature, UNIT_FLAG_STUNNED, true);
        world.combat_stop(creature);
    }
}

/// Settles one player as the match ends: a Spirit of Redemption form is dropped first (removing the
/// shapeshift that sustains it, which lets the priest finish dying), then the dead are resurrected
/// at full health on the spot and the living are dropped out of combat. upstream: the
/// `RemoveSpellsCausingAura(SPELL_AURA_MOD_SHAPESHIFT)` / `ResurrectPlayer(1.0f)+SpawnCorpseBones` /
/// `CombatStop()` block of `BattleGround::EndBattleGround`.
fn bg_settle_player_at_end(world: &mut MapState, player: ObjectGuid) {
    if world
        .sim
        .aura
        .book
        .has_kind(player, crate::auras::AURA_SPIRIT_OF_REDEMPTION)
    {
        world.remove_spells_causing_aura(player, crate::auras::AURA_MOD_SHAPESHIFT);
    }
    if matches!(world.sim.map.get(player), Some(Entity::Player(p)) if p.is_dead()) {
        bg_request_revive(world, player);
    } else {
        world.combat_stop(player);
    }
}

/// Frees a battleground ghost from death at full health with no penalty (the battleground spirit
/// healer revive). upstream: the Spirit Heal resurrection (no `DurabilityLossAll` / sickness).
/// Revives `player` from a battleground spirit guide, first asking the loaded plugins whether this
/// character may return to life at all.
///
/// The periodic revive sweep runs from a `&mut MapState` method, which cannot fire the guest hook (the
/// shuttle needs the map state by value), so this defers to the command loop; the arm asks the plugins
/// and then calls [`bg_revive_player`]. One loop pass later, i.e. still inside the same tick.
pub(super) fn bg_request_revive(world: &mut MapState, player_guid: ObjectGuid) {
    #[cfg(feature = "plugins")]
    world.request_revive_ghost(player_guid, crate::hooks::ResurrectMethod::Battleground);
    #[cfg(not(feature = "plugins"))]
    bg_revive_player(world, player_guid);
}

pub(super) fn bg_revive_player(world: &mut MapState, player_guid: ObjectGuid) {
    use crate::entities::PLAYER_FLAGS_GHOST;
    let spirit_healed = world.sim.spirit_heal_pets.remove(&player_guid);
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    if !player.is_dead() {
        return;
    }
    player.health = player.max_health.max(1);
    player.power = match power_kind(player.class) {
        PowerKind::Rage => 0,
        _ => player.max_power,
    };
    player.player_flags &= !PLAYER_FLAGS_GHOST;
    player.corpse = None;
    let (health, power, flags, class) = (
        player.health,
        player.power,
        player.player_flags,
        player.class,
    );
    world.sim.corpse.reclaim_at.remove(&player_guid);
    if let Some(corpse) = world.sim.corpse.corpses.remove(&player_guid) {
        world.delete_persisted_corpse(player_guid);
        for observer in world.players_near_pos(&corpse.position) {
            world.refresh(observer);
        }
    }
    let (opcode, body) = update::player_flags_update(player_guid, flags);
    world.send_raw(player_guid, opcode, body);
    world.broadcast_health(player_guid, health, true);
    world.broadcast_class_power(player_guid, class, power);
    world.end_ghost(player_guid);
    world.refresh(player_guid);
    world.persist_death_state(player_guid);
    // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSpiritHeal` (:5478-5493) —
    // the hunter's beast reloads, the warlock recasts its remembered demon (else the Imp).
    if spirit_healed {
        world.resummon_bg_pet(player_guid);
    }
}

impl BgShared {
    /// Whether the match is being fought: past the start-delay warmup and not yet decided.
    /// upstream: `BattleGround::GetStatus() == STATUS_IN_PROGRESS`.
    pub(crate) const fn in_progress(&self) -> bool {
        self.warmup.is_none() && !self.ended
    }

    /// Whether this match is running during its battleground's Call to Arms holiday weekend, as
    /// latched on the instance's first tick. Unlatched (a reward somehow paid before the first tick)
    /// reads as "not the weekend", the pre-holiday rates. upstream: the `isBgWeekend` local each
    /// battleground's `Reset` takes from `BattleGroundMgr::IsBgWeekend`.
    pub(super) const fn is_weekend(&self) -> bool {
        matches!(self.weekend, Some(true))
    }

    /// Pays both teams Warsong Gulch's map-completion bonus, win or lose. upstream:
    /// `m_honorEndKills` (`BattleGroundWS::Reset`), which `BattleGroundWS::EndBattleGround` never
    /// spends — `UPSTREAM_BUGS.md` (Warsong Gulch never pays its map-completion honor).
    pub(super) fn wsg_reward_map_complete(&mut self, world: &mut MapState) {
        let kills = wsg_map_complete_kills(self.is_weekend());
        self.wsg_reward_team(world, bg_wsg::Team::Alliance, kills);
        self.wsg_reward_team(world, bg_wsg::Team::Horde, kills);
    }

    /// Pays bonus honor to every player of `team` on a Warsong Gulch map (a capture or a win).
    /// upstream: `BattleGround::RewardHonorToTeam(GetBonusHonorFromKill(kills), team)`.
    pub(super) fn wsg_reward_team(&mut self, world: &mut MapState, team: bg_wsg::Team, kills: u32) {
        let honor = honor::hk_honor_at_level(WSG_HONOR_LEVEL, kills);
        if honor.abs() < f32::EPSILON {
            return;
        }
        let recipients: Vec<ObjectGuid> = world
            .sim
            .sessions
            .keys()
            .copied()
            .filter(|&guid| world.player_team(guid) == Some(team))
            .collect();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounded bonus honor is small and non-negative"
        )]
        let bonus = honor.round() as u32;
        for player in recipients {
            world.add_honor_cp(player, honor, false, false, ObjectGuid::EMPTY, 0);
            // Scoreboard: accumulate the objective/win bonus honor. upstream: the `bonusHonor`
            // accrual in `BattleGround::RewardHonorToTeam` → `UpdatePlayerScore(SCORE_BONUS_HONOR)`.
            self.score_mut(bg::BattlegroundType::WarsongGulch, player)
                .bonus_honor += bonus;
        }
    }

    /// Ends a match early (the premature-finish path, and the GM `.bg stop`): pays the mode's own
    /// end-of-match bonuses, records the winner, rewards them (a draw rewards no one), and pops the
    /// final scoreboard. upstream: `EndBattleGround(GetPrematureWinner())` /
    /// `EndBattleGround(TEAM_NONE)` — virtual, so `BattleGround{WS,AB,AV}::EndBattleGround` pays
    /// its bonuses ahead of `BattleGround::EndBattleGround`.
    pub(super) fn end_premature(
        &mut self,
        world: &mut MapState,
        mode: &mut BgMode,
        bg_type: bg::BattlegroundType,
        winner: Option<bg_wsg::Team>,
    ) {
        match mode {
            // upstream: `BattleGroundWS::EndBattleGround` — `RewardHonorToTeam(
            // GetBonusHonorFromKill(m_honorWinKills), winner)`; `TEAM_NONE` wins nothing. Both teams
            // are then paid the map-completion bonus upstream forgets.
            BgMode::Wsg(_) => {
                if let Some(team) = winner {
                    let kills = wsg_win_kills(self.is_weekend());
                    self.wsg_reward_team(world, team, kills);
                }
                self.wsg_reward_map_complete(world);
            }
            // upstream: `BattleGroundAB::EndBattleGround` — the winner's reward, then the map-end
            // reward to both teams "even if no team wins".
            BgMode::Ab(_) => {
                if let Some(team) = winner {
                    self.ab_reward_team(world, team, AB_HONOR_TICK_KILLS);
                }
                self.ab_reward_team(world, bg_wsg::Team::Alliance, AB_HONOR_TICK_KILLS);
                self.ab_reward_team(world, bg_wsg::Team::Horde, AB_HONOR_TICK_KILLS);
            }
            // upstream: `BattleGroundAV::EndBattleGround`'s bonus loop.
            BgMode::Av(av) => av.award_end_bonuses(self, world),
        }
        self.premature_at = None;
        self.winner = winner;
        self.end_at = Some(Instant::now() + WSG_END_LINGER);
        bg_end_battleground(world, self, bg_type, winner);
    }

    /// A mutable handle to `player`'s scoreboard line, seeded zeroed on first touch. upstream: the
    /// implicit `m_PlayerScores[guid]` insert in `BattleGround::UpdatePlayerScore`.
    pub(super) fn score_mut(
        &mut self,
        bg_type: bg::BattlegroundType,
        player: ObjectGuid,
    ) -> &mut bg::BgPlayerScore {
        self.scores
            .entry(player)
            .or_insert_with(|| bg::BgPlayerScore::new(bg_type))
    }
}

impl BgState {
    /// Takes off the field whatever the freshly loaded map spawned that the mode keeps back until
    /// the gates open: Warsong Gulch's two base flags. Runs once the map's gameobjects are loaded,
    /// while the start-delay warmup still runs. upstream: `BattleGroundWS::Reset`'s
    /// `m_activeEvents[WS_EVENT_FLAG_A] = m_activeEvents[WS_EVENT_FLAG_H] = BG_EVENT_NONE`, which
    /// `BattleGround::OnObjectDBLoad` reads to keep both flags despawned.
    pub(crate) fn setup_warmup_field(&mut self, world: &mut MapState) {
        if self.shared.warmup.is_none() {
            return;
        }
        if let BgMode::Wsg(wsg) = &mut self.mode {
            wsg.despawn_base_flag(world, bg_wsg::Team::Alliance);
            wsg.despawn_base_flag(world, bg_wsg::Team::Horde);
        }
    }

    /// A player stepped into their faction's exit trigger: far-teleport them home, out of the
    /// battleground. upstream: `Player::LeaveBattleground`.
    pub(super) fn leave_battleground(&mut self, world: &mut MapState, player: ObjectGuid) {
        // Port back to where the player entered the battleground (their pre-queue position, saved at
        // `EnterBattleground`), falling back to the home bind only when no entry point was recorded —
        // mirroring upstream's `TeleportToBGEntryPoint` (which itself falls back to the home bind in
        // its error cases). upstream: `Player::LeaveBattleground` → `TeleportToBGEntryPoint`.
        let Some(dest) = (match world.sim.map.get(player) {
            Some(Entity::Player(p)) => Some(bg_leave_destination(p.bg_entry_point, p.home)),
            _ => None,
        }) else {
            return;
        };
        // A flag carrier leaving via the exit portal drops the flag where they stand.
        if let BgMode::Wsg(wsg) = &mut self.mode {
            wsg.player_left(&mut self.shared, world, player);
        }
        // Leaving a match that is still being fought applies the Deserter debuff (non-GM, when the
        // config enables it). A match that has already been decided (lingering on the scoreboard)
        // does not. upstream: `Player::LeaveBattleground` → `if (status == IN_PROGRESS ||
        // WAIT_JOIN) CastSpell(SPELL_ID_BATTLEGROUND_DESERTER)`, gated on `Battleground.CastDeserter`.
        if world.sim.config.battleground.cast_deserter
            && !self.shared.ended
            && !world.sim.gm.mode.contains(&player)
        {
            super::cast_state::mark_next_cast_at_unit(world);
            super::cast_state::execute_cast(
                world,
                player,
                SPELL_BATTLEGROUND_DESERTER,
                player,
                0,
                None,
                None,
                true,
            );
        }
        // The entry point is consumed by the leave — clear it so a later teleport never reuses a stale
        // BG origin. upstream: `Player::LeaveBattleground` clearing `m_bgData` on the way out.
        if let Some(Entity::Player(p)) = world.sim.map.get_mut(player) {
            p.bg_entry_point = None;
        }
        // …and drop the persisted copy with it, so a relog after the leave does not resurrect a
        // stale origin. upstream: `_SaveBGData`'s delete with no insert behind it.
        world.persist_bg_entry_point(player);
        // Someone who walks out through the exit portal during the scoreboard linger carries no
        // end-of-match movement block off the map with them. upstream: `RemovePlayerAtLeave`'s
        // `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)`.
        bg_release_client_control(world, player);
        world.begin_far_teleport(player, dest, None);
    }

    /// Routes a gameobject use through the active battleground's banner handler (only one of
    /// WSG/AB/AV is live on a given map), returning whether it consumed the use. Warsong Gulch has
    /// none: its flags are used through the object's own `FLAGSTAND` / `FLAGDROP` arm, a spell cast
    /// whose event reaches [`Self::handle_event`].
    pub(super) fn intercept_go_use(
        &mut self,
        world: &mut MapState,
        player: ObjectGuid,
        object_guid: ObjectGuid,
    ) -> bool {
        let BgState { shared, mode } = self;
        match mode {
            BgMode::Wsg(_) => false,
            BgMode::Ab(a) => a.intercept_go_use(shared, world, player, object_guid),
            BgMode::Av(v) => v.intercept_go_use(shared, world, player, object_guid),
        }
    }

    /// The running battleground's `HandleEvent`: only Warsong Gulch answers scripted events in
    /// 1.12; Arathi Basin and Alterac Valley keep the base `BattleGround::HandleEvent`, which answers
    /// `false`. upstream: classic/src/game/BattleGround/BattleGround.h `BattleGround::HandleEvent`
    /// (:466), `BattleGroundWS::HandleEvent`
    pub(super) fn handle_event(
        &mut self,
        world: &mut MapState,
        event: u32,
        source: ObjectGuid,
        target: ObjectGuid,
    ) -> bool {
        let BgState { shared, mode } = self;
        match mode {
            BgMode::Wsg(wsg) => wsg.handle_event(shared, world, event, source, target),
            BgMode::Ab(_) | BgMode::Av(_) => false,
        }
    }

    /// Offers a quest `player` just turned in to the running battleground. Only Alterac Valley
    /// tracks turn-ins; Warsong Gulch and Arathi Basin have no quest hooks in 1.12.
    ///
    /// upstream: `BattleGroundAV::HandleQuestComplete`
    pub(super) fn handle_quest_complete(
        &mut self,
        world: &mut MapState,
        player: ObjectGuid,
        quest: u32,
    ) {
        let BgState { shared, mode } = self;
        if let BgMode::Av(av) = mode {
            av.handle_quest_complete(shared, world, player, quest);
        }
    }
}

impl BgAb {
    /// In an Arathi Basin instance, the `world_safe_locs` graveyards the dying player's team currently
    /// owns — their start graveyard (always) plus every node they occupy. upstream: `BattleGroundAB`'s
    /// per-node `SetGraveYardLinkTeam` relinks, resolved at death by
    /// `GraveyardManager::GetClosestGraveYard`.
    pub(super) fn owned_graveyards(&self, alliance: bool) -> Vec<u32> {
        let game = &self.game;
        let team = if alliance {
            bg_wsg::Team::Alliance
        } else {
            bg_wsg::Team::Horde
        };
        let mut ids = vec![if alliance {
            AB_GRAVEYARD_ALLIANCE
        } else {
            AB_GRAVEYARD_HORDE
        }];
        ids.extend(
            bg_ab::Node::ALL
                .into_iter()
                .filter(|&node| {
                    matches!(game.node_status(node), bg_ab::NodeStatus::Occupied(t) if t == team)
                })
                .map(ab_node_graveyard),
        );
        ids
    }

    /// Indexes Arathi Basin's pre-placed node banners at instance start. The five neutral banners
    /// (node-specific entries) give each node's position; the team/contested banners share entries,
    /// so each is assigned to its nearest node by position. The neutral banner stays on the field
    /// (every node begins neutral); the other four per node are removed and stored for the
    /// [`banner_swap`](Self::banner_swap) on capture. upstream: `BattleGroundAB::Reset` (the
    /// node `SpawnEvent` banner set, indexed by `GetGameObjectEventIndex`).
    pub(super) fn setup_banners(&mut self, world: &mut MapState) {
        // The five node centres, from the node-identifying neutral banners.
        let node_centres: Vec<(bg_ab::Node, Position)> = world
            .sim
            .map
            .iter()
            .filter_map(|entity| match entity {
                Entity::GameObject(go) => {
                    ab_node_of_neutral_banner(go.entry).map(|node| (node, go.position))
                }
                _ => None,
            })
            .collect();

        // Every banner object → its node (neutral by entry, team/contested by nearest centre).
        let banners: Vec<(ObjectGuid, u32, Position)> = world
            .sim
            .map
            .iter()
            .filter_map(|entity| match entity {
                Entity::GameObject(go)
                    if matches!(
                        go.entry,
                        GO_AB_BANNER_STABLE
                            | GO_AB_BANNER_BLACKSMITH
                            | GO_AB_BANNER_FARM
                            | GO_AB_BANNER_LUMBER_MILL
                            | GO_AB_BANNER_MINE
                            | GO_AB_BANNER_ALLIANCE
                            | GO_AB_BANNER_CONTESTED_A
                            | GO_AB_BANNER_HORDE
                            | GO_AB_BANNER_CONTESTED_H
                    ) =>
                {
                    Some((go.guid, go.entry, go.position))
                }
                _ => None,
            })
            .collect();

        for (guid, entry, position) in banners {
            let Some(node) = ab_node_of_neutral_banner(entry)
                .or_else(|| ab_nearest_node(&node_centres, position))
            else {
                continue;
            };
            self.banner_node.insert(guid, node);
            if ab_node_of_neutral_banner(entry).is_some() {
                // The neutral banner is the node's starting visual; leave it on the field.
                self.node_banner.insert(node, guid);
            } else if let Some(Entity::GameObject(object)) = world.sim.map.remove(guid) {
                self.banners.insert((node, entry), object);
            }
        }

        for node in bg_ab::Node::ALL {
            self.node_visual.insert(
                node,
                bg_ab::node_visual_world_state(node, bg_ab::NodeStatus::Neutral),
            );
        }
    }

    /// Swaps a node's on-field banner object to the one for `status` (despawn the current, place the
    /// stored one), refreshing nearby observers. The replaced banner is stored for a later swap.
    /// upstream: `BattleGroundAB::DoUpdateBanner` → `SpawnEvent` (despawn-others, spawn-active).
    pub(super) fn banner_swap(
        &mut self,
        world: &mut MapState,
        node: bg_ab::Node,
        status: bg_ab::NodeStatus,
    ) {
        let desired_entry = ab_banner_entry(node, status);
        let Some(&current_guid) = self.node_banner.get(&node) else {
            return;
        };
        // Already showing the right banner (e.g. a redundant update): nothing to do.
        if world
            .sim
            .map
            .get(current_guid)
            .and_then(|entity| match entity {
                Entity::GameObject(go) => Some(go.entry),
                _ => None,
            })
            == Some(desired_entry)
        {
            return;
        }
        let Some(replacement) = self.banners.remove(&(node, desired_entry)) else {
            return;
        };
        // Remove the current banner from the field and keep it for a future swap.
        if let Some(Entity::GameObject(current)) = world.sim.map.remove(current_guid) {
            let at = current.position;
            let entry = current.entry;
            self.banners.insert((node, entry), current);
            for observer in world.players_near_pos(&at) {
                world.refresh(observer);
            }
        }
        let at = replacement.position;
        let guid = replacement.guid;
        world.sim.map.add(Entity::GameObject(replacement));
        self.node_banner.insert(node, guid);
        for observer in world.players_near_pos(&at) {
            world.refresh(observer);
        }
    }

    /// Sends the Arathi Basin scoreboard (resource bars, cap, warning, occupied-base counts, node
    /// icons) to a player who just entered. upstream: `BattleGroundAB::Reset` + `FillInitialWorldState`.
    pub(super) fn send_scoreboard_to(&self, world: &MapState, player: ObjectGuid) {
        let game = &self.game;
        world.send_world_state_to(player, bg_ab::WS_RESOURCES_MAX, bg_ab::MAX_TEAM_SCORE);
        world.send_world_state_to(
            player,
            bg_ab::WS_RESOURCES_WARNING,
            bg_ab::WARNING_NEAR_VICTORY_SCORE,
        );
        for team in [bg_wsg::Team::Alliance, bg_wsg::Team::Horde] {
            world.send_world_state_to(
                player,
                bg_ab::resources_world_state(team),
                game.resources(team),
            );
            world.send_world_state_to(
                player,
                bg_ab::occupied_bases_world_state(team),
                game.bases_occupied(team),
            );
        }
        for node in bg_ab::Node::ALL {
            let state =
                self.node_visual.get(&node).copied().unwrap_or_else(|| {
                    bg_ab::node_visual_world_state(node, game.node_status(node))
                });
            world.send_world_state_to(player, state, bg_ab::WORLD_STATE_ADD);
        }
    }

    /// A player used an Arathi Basin node banner; resolve its node (by the banner object, since the
    /// team/contested banners share entries) and run the capture state machine, returning whether the
    /// use was consumed. upstream: `GameObject::Use` → `BattleGroundAB::HandlePlayerClickedOnFlag`.
    fn intercept_go_use(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        object_guid: ObjectGuid,
    ) -> bool {
        // Banners are inert outside a match in progress — the start-delay warmup and the decided
        // match's linger — but still ours to consume. upstream: `HandlePlayerClickedOnFlag`'s
        // `if (GetStatus() != STATUS_IN_PROGRESS) return;`.
        if !shared.in_progress() {
            return true;
        }
        let Some(&node) = self.banner_node.get(&object_guid) else {
            return false;
        };
        let Some(team) = world.player_team(player) else {
            return true;
        };
        let events = self.game.click_banner(player, team, node);
        // The resulting node status tells assault from defend: an assault leaves the node Contested
        // (the 60 s timer); an instant defend of a friendly node being contested leaves it Occupied.
        // upstream: BattleGroundAB::EventPlayerClickedOnFlag SCORE_BASES_{ASSAULTED,DEFENDED}.
        let outcome = events.iter().find_map(|event| match event {
            bg_ab::AbEvent::NodeWorldState { node: n, status } if *n == node => Some(*status),
            _ => None,
        });
        self.apply_events(shared, world, events);
        if let Some(status) = outcome {
            let score = shared.score_mut(bg::BattlegroundType::ArathiBasin, player);
            match status {
                bg_ab::NodeStatus::Contested(_) => score.extra.add_base_assault(),
                bg_ab::NodeStatus::Occupied(_) => score.extra.add_base_defend(),
                bg_ab::NodeStatus::Neutral => {}
            }
        }
        true
    }
}

impl BgAv {
    /// In an Alterac Valley instance, the `world_safe_locs` graveyards the dying player's team
    /// currently controls — their main graveyard (always) plus every graveyard node they own and are
    /// not being assaulted out of. upstream: `BattleGroundAV`'s per-node `SetGraveYardLinkTeam` relinks
    /// (set to the owner on capture, `TEAM_INVALID` on assault).
    pub(super) fn owned_graveyards(&self, alliance: bool) -> Vec<u32> {
        let game = &self.game;
        let team = if alliance {
            bg_wsg::Team::Alliance
        } else {
            bg_wsg::Team::Horde
        };
        let mut ids = vec![if alliance {
            AV_GRAVEYARD_MAIN_ALLIANCE
        } else {
            AV_GRAVEYARD_MAIN_HORDE
        }];
        ids.extend(bg_av::AvNode::ALL.into_iter().filter_map(|node| {
            (game.node_owner(node) == Some(team) && !game.node_assaulted(node))
                .then(|| av_node_graveyard(node))
                .flatten()
        }));
        ids
    }

    /// Books `player`'s quest turn-in against their team's Alterac Valley counters and pays what it
    /// owes: reputation in the team's own Alterac Valley faction to everyone fighting for it, and —
    /// on the armour-scrap turn-in that crosses the 25th, 50th or 75th — a rank upgrade for the
    /// guards at every graveyard the team still controls.
    ///
    /// Only a match in progress counts a turn-in; during the start countdown or the end-of-match
    /// scoreboard linger nothing is booked.
    ///
    /// upstream: `BattleGroundAV::HandleQuestComplete`
    pub(super) fn handle_quest_complete(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        quest: u32,
    ) {
        // upstream: `if (GetStatus() != STATUS_IN_PROGRESS) return;`
        if !shared.in_progress() {
            return;
        }
        let Some(team) = world.player_team(player) else {
            return;
        };
        let Some(outcome) = self.game.handle_quest_complete(quest, team) else {
            return;
        };
        if outcome.upgrades_graveyard_guards {
            // Every graveyard the team controls re-fields its guards a rank higher. Upstream walks
            // `i < BG_AV_NODES_FROSTWOLF_HUT`, which stops one node short and leaves Frostwolf Hut's
            // guards at whatever rank they were posted at (filed as U16); this walks every graveyard,
            // which is the set the loop is reaching for.
            let rank = self.game.grave_defender_type(team);
            let upgraded: Vec<bg_av::AvNode> = bg_av::AvNode::ALL
                .into_iter()
                .filter(|&node| {
                    !node.is_tower()
                        && self.game.node_owner(node) == Some(team)
                        && !self.game.node_assaulted(node)
                })
                .collect();
            for node in upgraded {
                av_populate_node(shared, world, node, team, false, rank);
            }
        }
        // upstream: `RewardReputationToTeam(avTeamFactions[teamIdx], reputation, team)` — skipped
        // when the arm awarded none (upstream's `if (reputation)`).
        if outcome.reputation != 0 {
            av_reward_reputation(
                world,
                team,
                bg_av::quest_reputation_faction(team),
                outcome.reputation,
            );
        }
    }
}

impl BgShared {
    /// Pays bonus honor to every player of `team` on an Arathi Basin map (a resource tick or a win).
    /// upstream: `BattleGround::RewardHonorToTeam(GetBonusHonorFromKill(kills), team)`.
    pub(super) fn ab_reward_team(&mut self, world: &mut MapState, team: bg_wsg::Team, kills: u32) {
        let honor = honor::hk_honor_at_level(AB_HONOR_LEVEL, kills);
        if honor.abs() < f32::EPSILON {
            return;
        }
        let recipients: Vec<ObjectGuid> = world
            .sim
            .sessions
            .keys()
            .copied()
            .filter(|&guid| world.player_team(guid) == Some(team))
            .collect();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounded bonus honor is small and non-negative"
        )]
        let bonus = honor.round() as u32;
        for player in recipients {
            world.add_honor_cp(player, honor, false, false, ObjectGuid::EMPTY, 0);
            self.score_mut(bg::BattlegroundType::ArathiBasin, player)
                .bonus_honor += bonus;
        }
    }
}

/// Awards the matured resource reputation tick to every player of `team` (League of Arathor for
/// the Alliance, The Defilers for the Horde). upstream: `BattleGround::RewardReputationToTeam`.
fn ab_reward_reputation(world: &mut MapState, team: bg_wsg::Team) {
    let faction = match team {
        bg_wsg::Team::Alliance => AB_REP_FACTION_ALLIANCE,
        bg_wsg::Team::Horde => AB_REP_FACTION_HORDE,
    };
    let recipients: Vec<ObjectGuid> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter(|&guid| world.player_team(guid) == Some(team))
        .collect();
    for player in recipients {
        world.modify_reputation(
            player,
            faction,
            AB_REP_TICK_AMOUNT,
            crate::hooks::ReputationSource::Battleground,
        );
    }
}

impl BgAv {
    /// Sends the Alterac Valley reinforcement scoreboard to a player who just entered. The two
    /// counters are only shown once the gates have opened (`started`); during the start countdown
    /// they are sent hidden. upstream: `BattleGroundAV::Reset` (`SetVariableData(
    /// BG_AV_STATE_SCORE_SHOW_H/_A, true, 0, 0)`, registered at 0) + `FillInitialWorldState`.
    pub(super) fn send_scoreboard_to(&self, world: &MapState, player: ObjectGuid, started: bool) {
        let game = &self.game;
        let shown = u32::from(started);
        world.send_world_state_to(player, WS_AV_SCORE_SHOW_ALLIANCE, shown);
        world.send_world_state_to(player, WS_AV_SCORE_SHOW_HORDE, shown);
        world.send_world_state_to(
            player,
            WS_AV_SCORE_ALLIANCE,
            game.reinforcements(bg_wsg::Team::Alliance),
        );
        world.send_world_state_to(
            player,
            WS_AV_SCORE_HORDE,
            game.reinforcements(bg_wsg::Team::Horde),
        );
        // Each node's current map icon.
        for node in bg_av::AvNode::ALL {
            let state = self
                .node_visual
                .get(&node)
                .copied()
                .unwrap_or_else(|| bg_av::node_default_world_state(node));
            world.send_world_state_to(player, state, 1);
        }
        // Each mine's current ownership icon (neutral at the start). upstream: the
        // `avMineWorldStates` initial-state fill in `FillInitialWorldState`.
        for mine in [bg_av::AvMine::Irondeep, bg_av::AvMine::Coldtooth] {
            let states = match mine {
                bg_av::AvMine::Irondeep => AV_MINE_WS_IRONDEEP,
                bg_av::AvMine::Coldtooth => AV_MINE_WS_COLDTOOTH,
            };
            let owner_idx = match game.mine_owner(mine) {
                Some(bg_wsg::Team::Alliance) => 0,
                Some(bg_wsg::Team::Horde) => 1,
                None => 2,
            };
            for (idx, &state) in states.iter().enumerate() {
                let value = u32::from(idx == owner_idx);
                world.send_world_state_to(player, state, value);
            }
        }
    }

    /// A player died on the Alterac Valley map: their team loses one reinforcement. upstream:
    /// `BattleGroundAV::HandleKillPlayer`.
    pub(super) fn player_died(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
    ) {
        // Kills before the doors open cost nobody a reinforcement. upstream: the
        // `if (GetStatus() != STATUS_IN_PROGRESS) return;` opening `HandleKillPlayer`.
        if !shared.in_progress() {
            return;
        }
        let Some(team) = world.player_team(player) else {
            return;
        };
        let events = self.game.player_killed(team);
        self.apply_events(shared, world, events);
    }

    /// Swaps a node's on-field banner set to the one for `new_state` (`event2`): despawn the current
    /// state's banners and place clones of the new state's, refreshing observers. The canonical copies
    /// stay in `node_banners`. upstream: `BattleGroundAV::PopulateNode` → `SpawnEvent`.
    pub(super) fn banner_swap(&mut self, world: &mut MapState, node: bg_av::AvNode, new_state: u8) {
        if self.node_shown.get(&node).copied() == Some(new_state) {
            return;
        }
        if let Some(old) = self.node_shown.get(&node).copied() {
            let old_banners: Vec<(ObjectGuid, Position)> = self
                .node_banners
                .get(&(node, old))
                .map(|gos| gos.iter().map(|go| (go.guid, go.position)).collect())
                .unwrap_or_default();
            for (guid, at) in old_banners {
                world.sim.map.remove(guid);
                for observer in world.players_near_pos(&at) {
                    world.refresh(observer);
                }
            }
        }
        let new_banners: Vec<GameObject> = self
            .node_banners
            .get(&(node, new_state))
            .cloned()
            .unwrap_or_default();
        for go in new_banners {
            let at = go.position;
            world.sim.map.add(Entity::GameObject(go));
            for observer in world.players_near_pos(&at) {
                world.refresh(observer);
            }
        }
        self.node_shown.insert(node, new_state);
    }

    /// Shows the fire/visual objects at a slain captain's base (the `AV_CAPTAIN_DEAD_*` event GOs that
    /// were pulled off the field at setup). upstream: `SpawnEvent(BG_AV_NODE_CAPTAIN_DEAD_*)`.
    fn spawn_captain_fires(&mut self, world: &mut MapState, event1: u8) {
        let fires: Vec<GameObject> = self.captain_fires.get(&event1).cloned().unwrap_or_default();
        for go in fires {
            let at = go.position;
            world.sim.map.add(Entity::GameObject(go));
            for observer in world.players_near_pos(&at) {
                world.refresh(observer);
            }
        }
    }

    /// Updates an AV node's map-icon world state: hide the old icon, show the new one for `owner`
    /// (the grey/contested variant while `contested`). upstream: `BattleGroundAV::UpdateNodeWorldState`.
    pub(super) fn update_node_world_state(
        &mut self,
        world: &MapState,
        node: bg_av::AvNode,
        owner: bg_wsg::Team,
        contested: bool,
    ) {
        let new_state = bg_av::node_visual_world_state(node, owner, contested);
        if let Some(old) = self.node_visual.insert(node, new_state)
            && old != new_state
        {
            world.broadcast_world_state(old, 0);
        }
        world.broadcast_world_state(new_state, 1);
    }

    /// A player used an Alterac Valley node banner; resolve its node and assault or defend it (a
    /// click on a controlled node assaults, on an assaulted node defends), returning whether the use
    /// was consumed. upstream: `GameObject::Use` → `BattleGroundAV::HandlePlayerClickedOnFlag`.
    pub(super) fn intercept_go_use(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        player: ObjectGuid,
        object_guid: ObjectGuid,
    ) -> bool {
        // Banners are inert outside a match in progress — the start-delay warmup and the decided
        // match's linger — but still ours to consume. upstream: `HandlePlayerClickedOnFlag`'s
        // `if (GetStatus() != STATUS_IN_PROGRESS) return;`.
        if !shared.in_progress() {
            return true;
        }
        let Some(&node) = self.banner_node.get(&object_guid) else {
            return false;
        };
        let Some(team) = world.player_team(player) else {
            return true;
        };
        let events = if self.game.node_assaulted(node) {
            self.game.defend_node(node, team)
        } else {
            self.game.assault_node(node, team)
        };
        // An assaulted graveyard's defending spirit guide is told to teleport its ghosts away
        // before the node's events despawn it. upstream: `ProcessPlayerAssaultsPoint` — "before
        // despawn of GY spirit healer - need to TP players - must be after AssaultNode":
        // `GetClosestCreatureWithEntry(player, <other team's guide>, 100.f)` →
        // `SendAIEvent(AI_EVENT_CUSTOM_A, spiritHealer, spiritHealer)`.
        if !node.is_tower()
            && events
                .iter()
                .any(|event| matches!(event, bg_av::AvEvent::NodeAssaulted { .. }))
        {
            let defender_guide = match team {
                bg_wsg::Team::Alliance => BG_NPC_SPIRIT_GUIDE_HORDE,
                bg_wsg::Team::Horde => BG_NPC_SPIRIT_GUIDE_ALLIANCE,
            };
            if let Some(guide) =
                world.closest_creature_with_entry(player, defender_guide, AV_ASSAULT_GUIDE_SEARCH)
            {
                world.notify_script(guide, guide, crate::scripts::AI_EVENT_CUSTOM_A);
            }
        }
        // What the click turned out to be is read off what the node did, not off its state before
        // the click: a contested never-owned Snowfall arrives as a defend click but is re-assaulted
        // (upstream forwards it to `ProcessPlayerAssaultsPoint`), and a click the node rejects
        // books nothing at all (upstream's early `return`s precede the score and the credit).
        let assaulted = events
            .iter()
            .any(|event| matches!(event, bg_av::AvEvent::NodeAssaulted { .. }));
        let defended = events
            .iter()
            .any(|event| matches!(event, bg_av::AvEvent::NodeDefended { .. }));
        self.apply_events(shared, world, events);
        let is_tower = node.is_tower();
        if assaulted {
            // Scoreboard, then the clicker's (and nearby group's) objective quest credit — a tower
            // or a graveyard marker. upstream: ProcessPlayerAssaultsPoint →
            // `UpdatePlayerScore(SCORE_{TOWERS,GRAVEYARDS}_ASSAULTED)` +
            // RewardPlayerAndGroupAtEventCredit(BG_AV_NPC_PVP_{TOWER,GRAVEYARD}_CREDIT, player).
            shared
                .score_mut(bg::BattlegroundType::AlteracValley, player)
                .extra
                .add_av_assault(is_tower);
            let marker = if is_tower {
                AV_NPC_PVP_TOWER_CREDIT
            } else {
                AV_NPC_PVP_GRAVEYARD_CREDIT
            };
            av_event_credit_to_group(world, player, marker);
        } else if defended {
            // upstream: ProcessPlayerDefendsPoint → `UpdatePlayerScore(SCORE_{TOWERS,GRAVEYARDS}_DEFENDED)`.
            shared
                .score_mut(bg::BattlegroundType::AlteracValley, player)
                .extra
                .add_av_defend(is_tower);
        }
        true
    }

    /// An Alterac Valley special creature died: a general ends the match for the other team (with the
    /// quest-complete cast + boss reward), a captain costs its team reinforcements (with the captain
    /// reward to the slayers), and a mine leader hands the mine to the killer's team. upstream:
    /// `BattleGroundAV::HandleKillUnit`.
    pub(super) fn creature_killed(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        entry: u32,
        killer: ObjectGuid,
    ) {
        use bg_wsg::Team::{Alliance, Horde};
        // Nothing slain before the doors open scores. upstream: the
        // `if (GetStatus() != STATUS_IN_PROGRESS) return;` opening `HandleKillUnit`.
        if !shared.in_progress() {
            return;
        }
        let weekend = shared.is_weekend();
        let events = match entry {
            AV_NPC_VANNDAR => {
                // The Alliance general fell: the Horde wins.
                world.cast_on_team(Horde, AV_SPELL_COMPLETE_QUEST);
                av_reward_reputation(world, Horde, AV_REP_FACTION_FROSTWOLF, av_rep_boss(weekend));
                shared.av_reward_honor(world, Horde, AV_KILL_BOSS);
                // upstream: HandleKillUnit → DoSendYellToTeam(ALLIANCE, LANG_BG_AV_A_GENERAL_DEAD).
                av_herald_yell(world, Alliance, "The Stormpike General is Dead!");
                Some(self.game.general_slain(Alliance))
            }
            AV_NPC_DREKTHAR => {
                // The Horde general fell: the Alliance wins.
                world.cast_on_team(Alliance, AV_SPELL_COMPLETE_QUEST);
                av_reward_reputation(
                    world,
                    Alliance,
                    AV_REP_FACTION_STORMPIKE,
                    av_rep_boss(weekend),
                );
                shared.av_reward_honor(world, Alliance, AV_KILL_BOSS);
                // upstream: HandleKillUnit → DoSendYellToTeam(HORDE, LANG_BG_AV_H_GENERAL_DEAD).
                av_herald_yell(world, Horde, "The Frostwolf General is Dead!");
                Some(self.game.general_slain(Horde))
            }
            AV_NPC_CAPTAIN_STONEHEARTH => {
                av_reward_reputation(
                    world,
                    Horde,
                    AV_REP_FACTION_FROSTWOLF,
                    av_rep_captain(weekend),
                );
                shared.av_reward_honor(world, Horde, AV_KILL_CAPTAIN);
                Some(self.game.captain_slain(Alliance))
            }
            AV_NPC_CAPTAIN_GALVANGAR => {
                av_reward_reputation(
                    world,
                    Alliance,
                    AV_REP_FACTION_STORMPIKE,
                    av_rep_captain(weekend),
                );
                shared.av_reward_honor(world, Alliance, AV_KILL_CAPTAIN);
                Some(self.game.captain_slain(Horde))
            }
            _ if AV_NPC_IRONDEEP_LEADERS.contains(&entry) => {
                world.player_team(killer).map(|team| {
                    self.game
                        .change_mine_owner(bg_av::AvMine::Irondeep, Some(team))
                })
            }
            _ if AV_NPC_COLDTOOTH_LEADERS.contains(&entry) => {
                world.player_team(killer).map(|team| {
                    self.game
                        .change_mine_owner(bg_av::AvMine::Coldtooth, Some(team))
                })
            }
            _ => None,
        };
        // A slain captain lights the fires at his base (the BG event-spawn GOs). upstream:
        // `SpawnEvent(BG_AV_NODE_CAPTAIN_DEAD_A/H)`.
        match entry {
            AV_NPC_CAPTAIN_STONEHEARTH => {
                self.spawn_captain_fires(world, AV_CAPTAIN_DEAD_A);
                shared
                    .events
                    .spawn_event(world, AV_CAPTAIN_DEAD_A, 0, true, Instant::now());
            }
            AV_NPC_CAPTAIN_GALVANGAR => {
                self.spawn_captain_fires(world, AV_CAPTAIN_DEAD_H);
                shared
                    .events
                    .spawn_event(world, AV_CAPTAIN_DEAD_H, 0, true, Instant::now());
            }
            _ => {}
        }
        if let Some(events) = events {
            self.apply_events(shared, world, events);
        }
        // Scoreboard: a slain captain credits the killer a lieutenant kill; a slain mine leader
        // credits a "secondary objective" (mine claim). upstream:
        // BattleGroundAV::UpdatePlayerScore(SCORE_LIEUTNANT_COUNT / SCORE_SECONDARY_OBJECTIVES).
        match entry {
            AV_NPC_CAPTAIN_STONEHEARTH | AV_NPC_CAPTAIN_GALVANGAR => {
                shared
                    .score_mut(bg::BattlegroundType::AlteracValley, killer)
                    .extra
                    .add_av_lieutenant();
            }
            _ if AV_NPC_IRONDEEP_LEADERS.contains(&entry)
                || AV_NPC_COLDTOOTH_LEADERS.contains(&entry) =>
            {
                shared
                    .score_mut(bg::BattlegroundType::AlteracValley, killer)
                    .extra
                    .add_av_mine();
            }
            _ => {}
        }
    }

    /// Awards each team its end-of-match bonuses: honor + reputation per surviving home tower and a
    /// living captain, plus reputation per controlled node (upstream's `gravesOwned`, which counts
    /// towers as well as graveyards) and per held mine. upstream: the per-team bonus loop
    /// of `BattleGroundAV::EndBattleGround` (the map-complete honor is 0 outside the holiday weekend).
    pub(super) fn award_end_bonuses(&mut self, shared: &mut BgShared, world: &mut MapState) {
        let game = &self.game;
        // Read the tallies up front, releasing the borrow before awarding.
        let tallies: Vec<(bg_wsg::Team, u32, u32, u32)> =
            [bg_wsg::Team::Alliance, bg_wsg::Team::Horde]
                .into_iter()
                .map(|team| {
                    (
                        team,
                        game.surviving_home_towers(team),
                        game.graves_owned(team),
                        game.mines_owned(team),
                    )
                })
                .collect();
        let weekend = shared.is_weekend();
        for (team, towers, graves, mines) in tallies {
            let (faction, captain) = match team {
                bg_wsg::Team::Alliance => (AV_REP_FACTION_STORMPIKE, AV_NPC_CAPTAIN_STONEHEARTH),
                bg_wsg::Team::Horde => (AV_REP_FACTION_FROSTWOLF, AV_NPC_CAPTAIN_GALVANGAR),
            };
            let captain_alive = world.creature_by_entry(captain).is_some();
            if towers > 0 {
                shared.av_reward_honor(world, team, towers * AV_KILL_SURVIVING_TOWER);
                let rep = av_rep_surviving_tower(weekend) * i32::try_from(towers).unwrap_or(0);
                av_reward_reputation(world, team, faction, rep);
            }
            if graves > 0 {
                let rep = av_rep_owned_grave(weekend) * i32::try_from(graves).unwrap_or(0);
                av_reward_reputation(world, team, faction, rep);
            }
            if mines > 0 {
                let rep = av_rep_owned_mine(weekend) * i32::try_from(mines).unwrap_or(0);
                av_reward_reputation(world, team, faction, rep);
            }
            if captain_alive {
                shared.av_reward_honor(world, team, AV_KILL_SURVIVING_CAPTAIN);
                av_reward_reputation(world, team, faction, av_rep_surviving_captain(weekend));
            }
        }
        // Both teams get the map-completion honor — nothing outside the Call to Arms weekend, since
        // the amount is 0 there. It is a bonus-honor *kill count*, like every other AV honor award:
        // upstream `if (m_honorMapComplete) { RewardHonorToTeam(GetBonusHonorFromKill(
        // m_honorMapComplete), ALLIANCE); RewardHonorToTeam(GetBonusHonorFromKill(
        // m_honorMapComplete), HORDE); }`.
        let map_complete = av_map_complete_honor(weekend);
        if map_complete > 0 {
            for team in [bg_wsg::Team::Alliance, bg_wsg::Team::Horde] {
                shared.av_reward_honor(world, team, map_complete);
            }
        }
    }
}

impl BgShared {
    /// Pays bonus honor to every player of `team` on an Alterac Valley map. upstream:
    /// `RewardHonorToTeam`.
    pub(super) fn av_reward_honor(&mut self, world: &mut MapState, team: bg_wsg::Team, kills: u32) {
        self.av_reward_honor_amount(world, team, honor::hk_honor_at_level(AV_HONOR_LEVEL, kills));
    }

    /// Pays an already-computed honor amount to every player of `team` on an Alterac Valley map, and
    /// books it on their scoreboard line. upstream: `BattleGround::RewardHonorToTeam(honor, team)`.
    fn av_reward_honor_amount(&mut self, world: &mut MapState, team: bg_wsg::Team, honor: f32) {
        if honor.abs() < f32::EPSILON {
            return;
        }
        let recipients: Vec<ObjectGuid> = world
            .sim
            .sessions
            .keys()
            .copied()
            .filter(|&guid| world.player_team(guid) == Some(team))
            .collect();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounded bonus honor is small and non-negative"
        )]
        let bonus = honor.round() as u32;
        for player in recipients {
            world.add_honor_cp(player, honor, false, false, ObjectGuid::EMPTY, 0);
            self.score_mut(bg::BattlegroundType::AlteracValley, player)
                .bonus_honor += bonus;
        }
    }
}

/// Updates a mine's ownership HUD: shows the owner's mine icon and hides the other two (a `None`
/// owner shows the neutral icon). upstream: `ChangeMineOwner` →
/// `SetVariable(avMineWorldStates[mine][old], REMOVE)` + `SetVariable(.., [new], ADD)`, made
/// idempotent here by writing all three states rather than tracking the previous owner.
fn av_broadcast_mine_world_state(
    world: &MapState,
    mine: bg_av::AvMine,
    owner: Option<bg_wsg::Team>,
) {
    let states = match mine {
        bg_av::AvMine::Irondeep => AV_MINE_WS_IRONDEEP,
        bg_av::AvMine::Coldtooth => AV_MINE_WS_COLDTOOTH,
    };
    // `[alliance, horde, neutral]`.
    let owner_idx = match owner {
        Some(bg_wsg::Team::Alliance) => 0,
        Some(bg_wsg::Team::Horde) => 1,
        None => 2,
    };
    for (idx, &state) in states.iter().enumerate() {
        let value = if idx == owner_idx {
            outdoor_pvp::WORLD_STATE_ADD
        } else {
            outdoor_pvp::WORLD_STATE_REMOVE
        };
        world.broadcast_world_state(state, value);
    }
}

/// `team`'s herald (Stormpike for Alliance, Frostwolf for Horde) yells `message` to every player on
/// the battleground map — a node/mine/general announcement. A no-op if that herald is not on the
/// field. upstream: `BattleGroundAV::DoSendYellToTeam` → `SendYell2ToAll`/`SendYellToAll`.
fn av_herald_yell(world: &MapState, team: bg_wsg::Team, message: &str) {
    let entry = match team {
        bg_wsg::Team::Alliance => AV_NPC_STORMPIKE_HERALD,
        bg_wsg::Team::Horde => AV_NPC_FROSTWOLF_HERALD,
    };
    let Some((guid, name)) = world.sim.map.iter().find_map(|entity| match entity {
        Entity::Creature(creature) if creature.entry == entry => {
            Some((creature.guid, creature.name.clone()))
        }
        _ => None,
    }) else {
        return;
    };
    let (opcode, chat) = chat_wire::ChatSpeaker::monster(
        wire::server::chat::CHAT_MSG_MONSTER_YELL,
        guid,
        name,
        None,
    )
    .plain(message);
    for player in world.sim.sessions.keys().copied().collect::<Vec<_>>() {
        world.send_raw(player, opcode, chat.clone());
    }
}

/// Makes the first on-field creature of `entry` yell `broadcast_text` line `text_id` to every player
/// of `team` on the battleground map. A no-op if that creature is not on the field (upstream's
/// `if (Creature* c = GetSingleCreatureFromStorage(...))` guard) or the text row is missing. The chat
/// type is forced to a monster yell, overriding the row's stored type, as the caller does. upstream:
/// `BattleGround::SendBcdToTeam(bcdEntry, CHAT_MSG_MONSTER_YELL, source, team)`.
fn av_creature_yell_to_team(world: &MapState, entry: u32, text_id: u32, team: bg_wsg::Team) {
    av_creature_yell(world, entry, text_id, Some(team));
}

/// As [`av_creature_yell_to_team`], to every player on the map (`team` `None`). upstream:
/// `BattleGround::SendBcdToAll(bcdEntry, CHAT_MSG_MONSTER_YELL, source)`.
fn av_creature_yell(world: &MapState, entry: u32, text_id: u32, team: Option<bg_wsg::Team>) {
    let Some((guid, name)) = world.sim.map.iter().find_map(|entity| match entity {
        Entity::Creature(creature) if creature.entry == entry => {
            Some((creature.guid, creature.name.clone()))
        }
        _ => None,
    }) else {
        return;
    };
    let Some(line) = world.sim.ai_store.text(text_id) else {
        return;
    };
    let speaker = chat_wire::ChatSpeaker::monster(
        wire::server::chat::CHAT_MSG_MONSTER_YELL,
        guid,
        name,
        None,
    );
    let audience: Vec<ObjectGuid> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter(|&guid| team.is_none_or(|team| world.player_team(guid) == Some(team)))
        .collect();
    // Per receiver, not once: upstream wraps the builder in a `LocalizedPacketDo`, so each player of
    // `team` is served the line in their own session locale. upstream:
    // classic/src/game/BattleGround/BattleGround.cpp [`BattleGround::SendBcdToTeam`]
    let language = u32::from(line.language);
    world.send_localised_monster_chat(audience, &line.text, &speaker, language);
}

/// Grants a virtual AV objective quest-credit to `player` and the groupmates within reward
/// distance of them who have not released (only players with that objective active advance). A
/// battleground is not a dungeon, so the distance test applies. upstream:
/// `player->RewardPlayerAndGroupAtEventCredit(kreditMarker, player)` →
/// `Player::RewardPlayerAndGroupAtEventCredit` (`IsAtGroupRewardDistance` + the
/// alive-or-not-released gate).
fn av_event_credit_to_group(world: &mut MapState, player: ObjectGuid, marker: i32) {
    world.group_event_credit(player, marker, Some(player));
}

/// Awards `amount` reputation in `faction` to every player of `team` on the AV map. upstream:
/// `BattleGround::RewardReputationToTeam`.
fn av_reward_reputation(world: &mut MapState, team: bg_wsg::Team, faction: u32, amount: i32) {
    let recipients: Vec<ObjectGuid> = world
        .sim
        .sessions
        .keys()
        .copied()
        .filter(|&guid| world.player_team(guid) == Some(team))
        .collect();
    for player in recipients {
        world.modify_reputation(
            player,
            faction,
            amount,
            crate::hooks::ReputationSource::Battleground,
        );
    }
}

impl BgWsg {
    /// Applies the engine side of a batch of [`bg_wsg::WsgEvent`]s: the carrier aura, the scoreboard,
    /// and the flag icons. `actor` is the player who triggered the action (the captor on a capture).
    #[expect(clippy::too_many_lines, reason = "one arm per WSG event kind")]
    pub(super) fn apply_events(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        actor: ObjectGuid,
        events: Vec<bg_wsg::WsgEvent>,
    ) {
        use bg_wsg::WsgEvent;
        for event in events {
            match event {
                WsgEvent::FlagTaken {
                    team,
                    player,
                    from_ground,
                } => {
                    // The picker-up is the flag carrier, and the base flag object leaves the
                    // field. The carrier aura (removing it drops the flag) is not cast here: the
                    // pickup is that aura's own event, raised by the flag click that cast it.
                    // upstream: `ProcessFlagPickUpFromBase` / `ProcessDroppedFlagActions` — "not
                    // meant to be a triggered cast"; battlegrounds.cpp `FlagClickBg`.
                    self.despawn_base_flag(world, team);
                    // The HUD icon that lights is the **carrier's**, not the flag owner's — a
                    // pickup is only ever of the enemy base flag, so the carrier is `team`'s
                    // opposite. upstream: `SetVariable(wsFlagHUDPickedUp[teamIdx], VISIBLE)` in
                    // `ProcessFlagPickUpFromBase` (`:268`) / `ProcessDroppedFlagActions` (`:320`),
                    // whose `teamIdx` is the picking player's team.
                    world.broadcast_world_state(
                        wsg_carrier_hud_world_state(team.opposite()),
                        WSG_FLAG_ICON_VISIBLE,
                    );
                    // upstream: `PlaySoundToAll(wsgFlagData[otherTeamIdx][PICKEDUP].soundId)` —
                    // the taken flag's own pickup sound.
                    let sound = match team {
                        bg_wsg::Team::Alliance => WSG_SOUND_ALLIANCE_FLAG_PICKED_UP,
                        bg_wsg::Team::Horde => WSG_SOUND_HORDE_FLAG_PICKED_UP,
                    };
                    // upstream: SendMessageToAll(LANG_BG_WS_PICKEDUP_*, picker's chat color, player).
                    let message = match team {
                        bg_wsg::Team::Alliance => "The Alliance Flag was picked up by $n!",
                        bg_wsg::Team::Horde => "The Horde flag was picked up by $n!",
                    };
                    // A pickup off the base plays the sound before the announcement; one off the
                    // ground announces first. upstream: `ProcessFlagPickUpFromBase` (:270-271)
                    // against `ProcessDroppedFlagActions`' pickup arm (:323-324).
                    if !from_ground {
                        world.play_sound_to_all(sound);
                    }
                    bg_system_message_to_all(
                        world,
                        message,
                        bg_system_chat_type(team.opposite()),
                        player,
                    );
                    if from_ground {
                        world.play_sound_to_all(sound);
                    }
                }
                WsgEvent::FlagReturned { team } => {
                    self.respawn_base_flag(world, team, false);
                    // Only a *player* return touches the HUD, and the icon it clears is that
                    // player's own — a return is always of your own flag, so the returner's team is
                    // `team`. The timer paths write nothing: `RespawnDroppedFlag` and
                    // `RespawnFlagAtBase` set only `wsFlagPickedUp[]`, never the HUD state, so a
                    // blanket write here would wrongly extinguish that team's carrier icon while
                    // one of its players still holds the enemy flag. upstream:
                    // `SetVariable(wsFlagHUDPickedUp[teamIdx], INVISIBLE)` in
                    // `ProcessDroppedFlagActions`' own-flag arm (`:297`) — and nowhere in
                    // `RespawnDroppedFlag` (`:125-146`) or `RespawnFlagAtBase` (`:102-122`).
                    if actor != ObjectGuid::EMPTY {
                        world.broadcast_world_state(
                            wsg_carrier_hud_world_state(team),
                            WSG_FLAG_ICON_INVISIBLE,
                        );
                    }
                    // Scoreboard: a player (not the auto-return timer) who returned the flag is
                    // credited a flag return. upstream: UpdatePlayerScore(SCORE_FLAG_RETURNS).
                    if actor != ObjectGuid::EMPTY {
                        shared
                            .score_mut(bg::BattlegroundType::WarsongGulch, actor)
                            .extra
                            .add_flag_return();
                    }
                    // A player-returned flag names the returner ($n); an auto-respawn just announces
                    // the flag is home. upstream: LANG_BG_WS_RETURNED_* vs LANG_BG_WS_*_FLAG_RESPAWNED.
                    if actor == ObjectGuid::EMPTY {
                        let message = match team {
                            bg_wsg::Team::Alliance => {
                                "The Alliance flag is now placed at its base."
                            }
                            bg_wsg::Team::Horde => "The Horde flag is now placed at its base.",
                        };
                        bg_system_message_to_all(
                            world,
                            message,
                            wire::server::chat::CHAT_MSG_BG_SYSTEM_NEUTRAL,
                            ObjectGuid::EMPTY,
                        );
                        // upstream: `RespawnDroppedFlag` —
                        // `PlaySoundToAll(wsgFlagData[teamIdx][BG_WS_FLAG_ACTION_RESPAWN].soundId)`,
                        // `BG_WS_SOUND_FLAGS_RESPAWNED` for either team.
                        world.play_sound_to_all(WSG_SOUND_FLAGS_RESPAWNED);
                    } else {
                        let message = match team {
                            bg_wsg::Team::Alliance => {
                                "The Alliance Flag was returned to its base by $n!"
                            }
                            bg_wsg::Team::Horde => "The Horde flag was returned to its base by $n!",
                        };
                        bg_system_message_to_all(world, message, bg_system_chat_type(team), actor);
                        // upstream: `ProcessDroppedFlagActions` —
                        // `PlaySoundToAll(wsgFlagData[teamIdx][RETURNED].soundId)`.
                        world.play_sound_to_all(WSG_SOUND_FLAG_RETURNED);
                    }
                }
                WsgEvent::FlagDropped { team, player } => {
                    super::aura_state::remove_aura(world, player, team.flag_spell());
                    // The dropper puts the flag on the ground with its drop spell, whose
                    // `SUMMON_OBJECT_WILD` summons the dropped-flag object
                    // ([`Self::handle_gameobject_create`] learns it). upstream:
                    // `HandlePlayerDroppedFlag` — `player->CastSpell(player,
                    // wsgFlagData[otherTeamIdx][BG_WS_FLAG_ACTION_DROPPED].spellId,
                    // TRIGGERED_OLD_TRIGGERED)` (BattleGroundWS.cpp:242).
                    super::cast_state::mark_next_cast_at_unit(world);
                    super::cast_state::execute_cast(
                        world,
                        player,
                        team.drop_spell(),
                        player,
                        0,
                        None,
                        None,
                        true,
                    );
                    // The dropper stops being a carrier, so their team's HUD icon goes dim. Missing
                    // this left the icon lit for the rest of the match (nothing else clears it
                    // until that team's next capture). The carrier is `team`'s opposite: you only
                    // ever carry the enemy base flag. upstream:
                    // `SetVariable(wsFlagHUDPickedUp[teamIdx], BG_WS_FLAG_ICON_INVISIBLE)` in
                    // `HandlePlayerDroppedFlag` (`BattleGroundWS.cpp:246`), where `teamIdx` is the
                    // dropping player's team.
                    world.broadcast_world_state(
                        wsg_carrier_hud_world_state(team.opposite()),
                        WSG_FLAG_ICON_INVISIBLE,
                    );
                    // upstream: SendMessageToAll(LANG_BG_WS_DROPPED_*, the flag's chat color, player).
                    let message = match team {
                        bg_wsg::Team::Alliance => "The Alliance Flag was dropped by $n!",
                        bg_wsg::Team::Horde => "The Horde flag was dropped by $n!",
                    };
                    bg_system_message_to_all(world, message, bg_system_chat_type(team), player);
                    // upstream: `m_flagsDropTimer[otherTeamIdx] = BG_WS_FLAG_DROP_TIME` (:249).
                    self.dropped_flags.retain(|(dropped, _)| *dropped != team);
                    self.dropped_flags
                        .push((team, Instant::now() + WSG_FLAG_DROP_TIME));
                }
                WsgEvent::Captured { team, score } => {
                    // The captor first loses whatever entering PvP cancels. upstream:
                    // `ProcessPlayerFlagScoreEvent` —
                    // `player->RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS)`
                    // (BattleGroundWS.cpp:162).
                    super::aura_state::interrupt_auras(
                        world,
                        actor,
                        AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS,
                    );
                    // The captor carried the enemy base flag; clear its aura, score, reset the icon.
                    // The enemy base flag does not return at once — it respawns after
                    // BG_WS_FLAG_RESPAWN_TIME (23 s), absent and un-clickable until then.
                    let enemy = team.opposite();
                    super::aura_state::remove_aura(world, actor, enemy.flag_spell());
                    self.flag_respawn_at
                        .push((enemy, Instant::now() + WSG_FLAG_RESPAWN_TIME));
                    // The scoring team's capture fanfare. upstream:
                    // `PlaySoundToAll(wsgFlagData[teamIdx][BG_WS_FLAG_ACTION_CAPTURED].soundId)`
                    // (BattleGroundWS.cpp:181), `teamIdx` the scorer's.
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => WSG_SOUND_FLAG_CAPTURED_ALLIANCE,
                        bg_wsg::Team::Horde => WSG_SOUND_FLAG_CAPTURED_HORDE,
                    });
                    // Capturing pays the team bonus honor + capture reputation (35, or 45 during the
                    // Warsong Gulch Call to Arms weekend). upstream: EventPlayerCapturedFlag →
                    // RewardReputationToTeam(890|889, m_reputationCapture, team) +
                    // RewardHonorToTeam(GetBonusHonorFromKill(2), team).
                    let weekend = shared.is_weekend();
                    wsg_reward_reputation(world, team, weekend);
                    shared.wsg_reward_team(world, team, WSG_HONOR_CAPTURE_KILLS);
                    world.broadcast_world_state(wsg_capture_world_state(team), u32::from(score));
                    // The captor stops being a carrier, so the **scoring** team's HUD icon goes
                    // dim — not the captured flag's owner's. upstream:
                    // `SetVariable(wsFlagHUDPickedUp[teamIdx], BG_WS_FLAG_ICON_INVISIBLE)` in
                    // `ProcessPlayerFlagScoreEvent` (`BattleGroundWS.cpp:192`), where `teamIdx` is
                    // the scoring player's team (`otherTeamIdx` is what the flag writes use).
                    world.broadcast_world_state(
                        wsg_carrier_hud_world_state(team),
                        WSG_FLAG_ICON_INVISIBLE,
                    );
                    // BOTH base flags leave the field — the scorer's own, which had to be on its
                    // stand for the capture, as well — and come back together with the respawn.
                    // upstream: `ProcessPlayerFlagScoreEvent` — `SpawnEvent(WS_EVENT_FLAG_A, 0,
                    // false); SpawnEvent(WS_EVENT_FLAG_H, 0, false);` (BattleGroundWS.cpp:196-198).
                    self.despawn_base_flag(world, team);
                    // upstream: SendMessageToAll(LANG_BG_WS_CAPTURED_*, the captor's chat color, player)
                    // — the captor took the *enemy* flag.
                    let message = match enemy {
                        bg_wsg::Team::Alliance => "$n captured the Alliance flag!",
                        bg_wsg::Team::Horde => "$n captured the Horde flag!",
                    };
                    bg_system_message_to_all(world, message, bg_system_chat_type(team), actor);
                    // Scoreboard: the captor's flag-capture count. upstream:
                    // UpdatePlayerScore(SCORE_FLAG_CAPTURES).
                    shared
                        .score_mut(bg::BattlegroundType::WarsongGulch, actor)
                        .extra
                        .add_flag_capture();
                }
                WsgEvent::Won { team } => {
                    // The winners get the win bonus (1 kill's worth, 3 during the Warsong Gulch Call
                    // to Arms weekend); the match then lingers before porting out. upstream:
                    // EndBattleGround → RewardHonorToTeam(GetBonusHonorFromKill(m_honorWinKills)).
                    tracing::info!(?team, instance = world.sim.instance_id, "warsong gulch won");
                    let kills = wsg_win_kills(shared.is_weekend());
                    shared.wsg_reward_team(world, team, kills);
                    shared.wsg_reward_map_complete(world);
                    shared.winner = Some(team);
                    shared.end_at = Some(Instant::now() + WSG_END_LINGER);
                    // Reward the marks + win quest, then pop the final scoreboard on every client.
                    // upstream: EndBattleGround.
                    bg_end_battleground(
                        world,
                        shared,
                        bg::BattlegroundType::WarsongGulch,
                        Some(team),
                    );
                }
            }
        }
    }
}

impl BgAb {
    /// Applies the engine side of a batch of [`bg_ab::AbEvent`]s: the node map-icon world states, the
    /// resource + occupied-base scoreboard, the honor ticks, the banner swaps, and the sound / chat /
    /// reputation / quest side effects.
    #[expect(clippy::too_many_lines, reason = "one arm per AB event kind")]
    fn apply_events(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        events: Vec<bg_ab::AbEvent>,
    ) {
        use bg_ab::AbEvent;
        for event in events {
            match event {
                AbEvent::NodeWorldState { node, status } => {
                    let new_state = bg_ab::node_visual_world_state(node, status);
                    if let Some(old) = self.node_visual.insert(node, new_state)
                        && old != new_state
                    {
                        world.broadcast_world_state(old, bg_ab::WORLD_STATE_REMOVE);
                    }
                    world.broadcast_world_state(new_state, bg_ab::WORLD_STATE_ADD);
                }
                AbEvent::BasesOccupied { team, count } => {
                    world.broadcast_world_state(bg_ab::occupied_bases_world_state(team), count);
                }
                AbEvent::Resources { team, value } => {
                    world.broadcast_world_state(bg_ab::resources_world_state(team), value);
                }
                AbEvent::HonorTick { team } => {
                    shared.ab_reward_team(world, team, AB_HONOR_TICK_KILLS);
                }
                AbEvent::Won { team } => {
                    tracing::info!(?team, instance = world.sim.instance_id, "arathi basin won");
                    // upstream: EndBattleGround rewards the winner plus a map-end bonus to both teams.
                    shared.ab_reward_team(world, team, AB_HONOR_TICK_KILLS);
                    shared.ab_reward_team(world, bg_wsg::Team::Alliance, AB_HONOR_TICK_KILLS);
                    shared.ab_reward_team(world, bg_wsg::Team::Horde, AB_HONOR_TICK_KILLS);
                    shared.winner = Some(team);
                    shared.end_at = Some(Instant::now() + WSG_END_LINGER);
                    // Reward the marks + win quest, then pop the final scoreboard on every client.
                    // upstream: EndBattleGround.
                    bg_end_battleground(
                        world,
                        shared,
                        bg::BattlegroundType::ArathiBasin,
                        Some(team),
                    );
                }
                AbEvent::BannerSwap { node, status } => {
                    self.banner_swap(world, node, status);
                    // The node's staff changes hands with its banner: the stablehands / blacksmiths
                    // / farmers and, decisively, the spirit guide are `creature_battleground` rows
                    // keyed on `(node, status)`, so this is what stops both factions' guides from
                    // standing at every base at once. upstream: `BattleGroundAB::DoUpdateBanner` →
                    // `SpawnEvent(node, status, true)` — "will automatically despawn other events".
                    let family = u8::try_from(node.index()).unwrap_or(0);
                    shared.events.spawn_event(
                        world,
                        family,
                        ab_event2(status),
                        true,
                        Instant::now(),
                    );
                }
                // Claiming a neutral node plays one shared sound; an assault or defend plays the
                // assaulting team's sound; a timed capture plays the capturing team's. upstream: the
                // PlaySoundToAll calls in HandlePlayerClickedOnFlag / Update.
                AbEvent::NodeClaimed { node, team, player } => {
                    world.play_sound_to_all(AB_SOUND_NODE_CLAIMED);
                    bg_system_message_to_all(
                        world,
                        &format!(
                            "$n claims the {0}! If left unchallenged, the {1} will control it in 1 minute!",
                            ab_node_name(node),
                            bg_faction_name(team)
                        ),
                        bg_system_chat_type(team),
                        player,
                    );
                }
                AbEvent::NodeAssaulted { node, team, player } => {
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AB_SOUND_NODE_ASSAULTED_ALLIANCE,
                        bg_wsg::Team::Horde => AB_SOUND_NODE_ASSAULTED_HORDE,
                    });
                    bg_system_message_to_all(
                        world,
                        &format!("$n has assaulted the {}", ab_node_name(node)),
                        bg_system_chat_type(team),
                        player,
                    );
                }
                AbEvent::NodeDefended { node, team, player } => {
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AB_SOUND_NODE_ASSAULTED_ALLIANCE,
                        bg_wsg::Team::Horde => AB_SOUND_NODE_ASSAULTED_HORDE,
                    });
                    bg_system_message_to_all(
                        world,
                        &format!("$n has defended the {}", ab_node_name(node)),
                        bg_system_chat_type(team),
                        player,
                    );
                }
                AbEvent::NodeCaptured { node, team } => {
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AB_SOUND_NODE_CAPTURED_ALLIANCE,
                        bg_wsg::Team::Horde => AB_SOUND_NODE_CAPTURED_HORDE,
                    });
                    bg_system_message_to_all(
                        world,
                        &format!(
                            "The {0} has taken the {1}",
                            bg_faction_name(team),
                            ab_node_name(node)
                        ),
                        bg_system_chat_type(team),
                        ObjectGuid::EMPTY,
                    );
                }
                AbEvent::NearVictory { team } => {
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AB_SOUND_NEAR_VICTORY_ALLIANCE,
                        bg_wsg::Team::Horde => AB_SOUND_NEAR_VICTORY_HORDE,
                    });
                    // The resource count ($NNNNW) is the client-filled worldstate (1776 ally / 1777
                    // horde). upstream: LANG_BG_AB_A_NEAR_VICTORY / LANG_BG_AB_H_NEAR_VICTORY.
                    let message = match team {
                        bg_wsg::Team::Alliance => {
                            "The Alliance has gathered $1776W resources, and is near victory!"
                        }
                        bg_wsg::Team::Horde => {
                            "The Horde has gathered $1777W resources, and is near victory!"
                        }
                    };
                    bg_system_message_to_all(
                        world,
                        message,
                        wire::server::chat::CHAT_MSG_BG_SYSTEM_NEUTRAL,
                        ObjectGuid::EMPTY,
                    );
                }
                AbEvent::ReputationTick { team } => {
                    ab_reward_reputation(world, team);
                }
                AbEvent::QuestReward { team, spell } => {
                    world.cast_on_team(team, spell);
                }
                // The graveyard relinks (per-node battleground graveyard ownership) are a later slice.
                AbEvent::GraveyardLink { .. } => {}
            }
        }
    }
}

impl BgAv {
    /// Applies the engine side of a batch of [`bg_av::AvEvent`]s: the reinforcement scoreboard, the
    /// near-lose warning, the node/mine banner objects + world states, the kill-driven rewards, and
    /// the match-end port-out.
    #[expect(clippy::too_many_lines, reason = "one arm per AV event kind")]
    fn apply_events(
        &mut self,
        shared: &mut BgShared,
        world: &mut MapState,
        events: Vec<bg_av::AvEvent>,
    ) {
        use bg_av::AvEvent;
        for event in events {
            match event {
                AvEvent::Reinforcements { team, value } => {
                    let state = match team {
                        bg_wsg::Team::Alliance => WS_AV_SCORE_ALLIANCE,
                        bg_wsg::Team::Horde => WS_AV_SCORE_HORDE,
                    };
                    world.broadcast_world_state(state, value);
                }
                AvEvent::NearLose { team } => {
                    world.play_sound_to_all(AV_SOUND_NEAR_LOSE);
                    // upstream: SendMessageToAll(LANG_BG_AV_*_NEAR_LOSE, CHAT_MSG_BG_SYSTEM_NEUTRAL).
                    let message = match team {
                        bg_wsg::Team::Alliance => {
                            "The Alliance Team is running out of reinforcements!"
                        }
                        bg_wsg::Team::Horde => "The Horde Team is running out of reinforcements!",
                    };
                    bg_system_message_to_all(
                        world,
                        message,
                        wire::server::chat::CHAT_MSG_BG_SYSTEM_NEUTRAL,
                        ObjectGuid::EMPTY,
                    );
                }
                AvEvent::Won { team } => {
                    tracing::info!(
                        ?team,
                        instance = world.sim.instance_id,
                        "alterac valley won"
                    );
                    self.award_end_bonuses(shared, world);
                    shared.winner = Some(team);
                    shared.end_at = Some(Instant::now() + WSG_END_LINGER);
                    // Reward the marks + win quest, then pop the final scoreboard on every client.
                    // upstream: EndBattleGround.
                    bg_end_battleground(
                        world,
                        shared,
                        bg::BattlegroundType::AlteracValley,
                        Some(team),
                    );
                }
                AvEvent::NodeAssaulted { node, team } => {
                    self.update_node_world_state(world, node, team, true);
                    self.banner_swap(world, node, av_event2(Some(team), true));
                    av_populate_node(
                        shared,
                        world,
                        node,
                        team,
                        true,
                        self.game.grave_defender_type(team),
                    );
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AV_SOUND_ALLIANCE_ASSAULTS,
                        bg_wsg::Team::Horde => AV_SOUND_HORDE_ASSAULTS,
                    });
                    // upstream: ProcessPlayerAssaultsPoint → DoSendYellToTeam(LANG_BG_AV_*_ASSAULTED).
                    let what = if node.is_tower() {
                        "destroy"
                    } else {
                        "capture"
                    };
                    av_herald_yell(
                        world,
                        team,
                        &format!(
                            "The {} is under attack! If left unchecked, the {} will {what} it!",
                            av_node_message_name(node),
                            bg_faction_name(team),
                        ),
                    );
                }
                AvEvent::NodeDefended { node, team } => {
                    self.update_node_world_state(world, node, team, false);
                    self.banner_swap(world, node, av_event2(Some(team), false));
                    av_populate_node(
                        shared,
                        world,
                        node,
                        team,
                        false,
                        self.game.grave_defender_type(team),
                    );
                    // A defended tower plays the shared tower-defend chime; a graveyard plays the
                    // defending team's "good" sound. upstream: ProcessPlayerDefendsPoint.
                    world.play_sound_to_all(if node.is_tower() {
                        AV_SOUND_BOTH_TOWER_DEFEND
                    } else {
                        match team {
                            bg_wsg::Team::Alliance => AV_SOUND_ALLIANCE_GOOD,
                            bg_wsg::Team::Horde => AV_SOUND_HORDE_GOOD,
                        }
                    });
                    // "taken", not "taken back". The DEFENDED strings are not distinct text in
                    // 1.12: `mangos_string` 761 LANG_BG_AV_TOWER_DEFENDED and 763
                    // LANG_BG_AV_GRAVE_DEFENDED both read "The %s was taken by the %s!", identical
                    // to their TAKEN siblings 760/762. An earlier parity fix "corrected" this to
                    // "taken back", which matches no row in the table.
                    // upstream: ProcessPlayerDefendsPoint → DoSendYellToTeam(LANG_BG_AV_*_DEFENDED).
                    av_herald_yell(
                        world,
                        team,
                        &format!(
                            "The {} was taken by the {}!",
                            av_node_message_name(node),
                            bg_faction_name(team),
                        ),
                    );
                }
                AvEvent::NodeCaptured {
                    node,
                    team,
                    is_tower,
                } => {
                    self.update_node_world_state(world, node, team, false);
                    self.banner_swap(world, node, av_event2(Some(team), false));
                    av_populate_node(
                        shared,
                        world,
                        node,
                        team,
                        false,
                        self.game.grave_defender_type(team),
                    );
                    // A taken tower is destroyed; a taken graveyard changes hands. upstream:
                    // ProcessPlayerDestroyedPoint → DoSendYellToTeam(LANG_BG_AV_{TOWER,GRAVE}_TAKEN).
                    if is_tower {
                        // A destroyed tower's marshal (Alliance) / warmaster (Horde) dies with it —
                        // he is one of the buffs the boss loses as his towers fall. upstream:
                        // `SpawnEvent(BG_AV_MARSHAL_A_SOUTH + (node - BG_AV_NODES_DUNBALDAR_SOUTH),
                        // 0, false)` in `ProcessPlayerDestroyedPoint`.
                        let tower = u8::try_from(node.index().saturating_sub(AV_FIRST_TOWER_NODE))
                            .unwrap_or(0);
                        shared.events.spawn_event(
                            world,
                            AV_EVENT_MARSHAL_A_SOUTH + tower,
                            0,
                            false,
                            Instant::now(),
                        );
                        // Destroying a tower pays the capturing team reputation + bonus honor (the
                        // −75 reinforcement hit is applied by the AV state machine). upstream:
                        // RewardReputationToTeam(.., BG_AV_REP_TOWER, ..) +
                        // RewardHonorToTeam(GetBonusHonorFromKill(BG_AV_KILL_TOWER), ..).
                        let faction = match team {
                            bg_wsg::Team::Alliance => AV_REP_FACTION_STORMPIKE,
                            bg_wsg::Team::Horde => AV_REP_FACTION_FROSTWOLF,
                        };
                        av_reward_reputation(
                            world,
                            team,
                            faction,
                            av_rep_tower(shared.is_weekend()),
                        );
                        shared.av_reward_honor(world, team, AV_KILL_TOWER);
                    }
                    let message = if is_tower {
                        format!(
                            "{} was destroyed by the {}!",
                            av_node_message_name(node),
                            bg_faction_name(team),
                        )
                    } else {
                        format!(
                            "The {} was taken by the {}!",
                            av_node_message_name(node),
                            bg_faction_name(team),
                        )
                    };
                    av_herald_yell(world, team, &message);
                }
                AvEvent::MineClaimed {
                    mine,
                    team: Some(team),
                } => {
                    // upstream: ChangeMineOwner → mine-ownership world states + the mine quest
                    // credit to every player of the claiming team +
                    // DoSendYellToTeam(LANG_BG_AV_MINE_TAKEN).
                    av_broadcast_mine_world_state(world, mine, Some(team));
                    av_populate_mine(shared, world, mine, Some(team));
                    let claimants: Vec<ObjectGuid> = world
                        .sim
                        .sessions
                        .keys()
                        .copied()
                        .filter(|&guid| world.player_team(guid) == Some(team))
                        .collect();
                    for guid in claimants {
                        world.quest_credit(guid, AV_NPC_PVP_MINE_CREDIT, guid, 0, false);
                    }
                    av_herald_yell(
                        world,
                        team,
                        &format!(
                            "The {} has taken the {}! Its supplies will now be used for reinforcements!",
                            bg_faction_name(team),
                            av_mine_name(mine),
                        ),
                    );
                    // upstream: ChangeMineOwner's `PlaySoundToAll(newOwnerTeamIdx ==
                    // TEAM_INDEX_ALLIANCE ? BG_AV_SOUND_ALLIANCE_GOOD : BG_AV_SOUND_HORDE_GOOD)`,
                    // right after the yell.
                    world.play_sound_to_all(match team {
                        bg_wsg::Team::Alliance => AV_SOUND_ALLIANCE_GOOD,
                        bg_wsg::Team::Horde => AV_SOUND_HORDE_GOOD,
                    });
                }
                // A mine reverting to neutral updates the HUD but has no herald announcement.
                // upstream: ChangeMineOwner sets the neutral world state but yells only on a team take.
                AvEvent::MineClaimed { mine, team: None } => {
                    av_broadcast_mine_world_state(world, mine, None);
                    av_populate_mine(shared, world, mine, None);
                }
            }
        }
    }
}

impl BgShared {
    /// Builds `MSG_PVP_LOG_DATA` for every player currently on the battleground map: the
    /// ended/winner header, the player count, then each player's common + BG-specific score line.
    /// The layout is [`wire::server::bg::pvp_log_data`]; this only gathers the rows.
    ///
    /// The winner byte rides in `Some` exactly when the match has ended, which is what makes the
    /// header two bytes instead of one. upstream: `BattleGroundMgr::BuildPvpLogDataPacket`'s
    /// `GetStatus() != STATUS_WAIT_LEAVE` test.
    pub(super) fn build_pvp_log_data(
        &self,
        world: &MapState,
        bg_type: bg::BattlegroundType,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        let rows: Vec<wire::server::bg::PvpScoreRow> = self
            .roster
            .keys()
            .copied()
            .map(|guid| {
                let score = self
                    .scores
                    .get(&guid)
                    .copied()
                    .unwrap_or_else(|| bg::BgPlayerScore::new(bg_type));
                wire::server::bg::PvpScoreRow {
                    player: guid.raw(),
                    // The visual honor rank, defaulting to 4 (the C++ "player not found" fallback).
                    honor_rank: match world.sim.map.get(guid) {
                        Some(Entity::Player(p)) => u32::from(p.honor.rank().rank),
                        _ => 4,
                    },
                    killing_blows: score.killing_blows,
                    honorable_kills: score.honorable_kills,
                    deaths: score.deaths,
                    bonus_honor: score.bonus_honor,
                    extra: score.extra.fields(),
                }
            })
            .collect();
        // STATUS_WAIT_LEAVE (the post-end linger) is the only state that carries a winner.
        let winner = self.ended.then(|| bg_winner_code(self.winner));
        wire::server::bg::pvp_log_data(winner, &rows)
    }

    /// Pushes the final scoreboard to every player when a match ends, so the client opens it without
    /// a request. upstream: `BattleGround::EndBattleGround` → `BuildPvpLogDataPacket` to each player.
    fn broadcast_pvp_log_data(&self, world: &MapState, bg_type: bg::BattlegroundType) {
        let (opcode, body) = self.build_pvp_log_data(world, bg_type);
        for player in world.sim.sessions.keys().copied().collect::<Vec<_>>() {
            world.send_raw(player, opcode, body.clone());
        }
    }
}

impl BgState {
    /// The nodes worth heading to for a bot's role, as `(node index, banner guid)`; empty in a
    /// battleground without nodes (WSG). Dispatches to the active mode. upstream: the AB / AV arms of
    /// `selectObjective`.
    pub(super) fn valid_nodes(
        &self,
        my_team: bg_wsg::Team,
        defender: bool,
    ) -> Vec<(u32, ObjectGuid)> {
        match &self.mode {
            BgMode::Ab(ab) => ab.valid_nodes(my_team, defender),
            BgMode::Av(av) => av.valid_nodes(my_team, defender),
            BgMode::Wsg(_) => Vec::new(),
        }
    }

    /// The node-banner gameobject guids a wandering bot may head for (AB/AV); empty in a
    /// battleground without nodes (WSG). The caller filters these by distance against the live map.
    pub(super) fn bot_objective_banners(&self) -> Vec<ObjectGuid> {
        match &self.mode {
            BgMode::Ab(ab) => ab.banner_node.keys().copied().collect(),
            BgMode::Av(av) => av.banner_node.keys().copied().collect(),
            BgMode::Wsg(_) => Vec::new(),
        }
    }

    /// Whether a bot of `team` can do anything at objective `banner`: an Arathi Basin node its own
    /// team already assaults or holds has nothing to take (only the other side can use that
    /// banner), so a bot wandering to the nearest objective skips it. Every other objective is open.
    pub(super) fn banner_contestable_by(&self, banner: ObjectGuid, team: bg_wsg::Team) -> bool {
        match &self.mode {
            BgMode::Ab(ab) => ab.banner_node.get(&banner).is_none_or(|&node| {
                !matches!(
                    ab.game.node_status(node),
                    bg_ab::NodeStatus::Contested(holder) | bg_ab::NodeStatus::Occupied(holder)
                        if holder == team
                )
            }),
            BgMode::Av(_) | BgMode::Wsg(_) => true,
        }
    }

    /// The Alterac Valley end-game objective for a bot; `None` off an AV match. upstream:
    /// `SelectAvObjective`.
    pub(super) fn av_endgame_target(
        &self,
        world: &MapState,
        bot: ObjectGuid,
        role: u8,
    ) -> Option<(f32, f32, f32)> {
        if !self.shared.in_progress() {
            return None;
        }
        match &self.mode {
            BgMode::Av(av) => av.endgame_target(world, bot, role),
            _ => None,
        }
    }

    /// The guid of the flag carrier a WSG bot should escort/hunt; `None` off a WSG match. upstream:
    /// the WSG `supporter` branch of `selectObjective`.
    pub(super) fn wsg_flag_carrier_target(
        &self,
        my_team: bg_wsg::Team,
        bot: ObjectGuid,
        supporter: bool,
    ) -> Option<ObjectGuid> {
        match &self.mode {
            BgMode::Wsg(wsg) => wsg.flag_carrier_target(my_team, bot, supporter),
            _ => None,
        }
    }

    /// The position a WSG flag carrier should carry the enemy flag to; `None` off a WSG match.
    /// upstream: the WSG flag-carrier objective.
    pub(super) fn wsg_carry_home(
        &self,
        my_team: bg_wsg::Team,
        bot: ObjectGuid,
    ) -> Option<(f32, f32, f32)> {
        match &self.mode {
            BgMode::Wsg(wsg) => wsg.carry_home(my_team, bot),
            _ => None,
        }
    }

    /// Sends the entry scoreboard for the active mode to `player`. upstream: the per-BG
    /// `FillInitialWorldState`.
    pub(super) fn send_scoreboard_to(&self, world: &MapState, player: ObjectGuid) {
        match &self.mode {
            BgMode::Wsg(wsg) => wsg.send_scoreboard_to(world, player),
            BgMode::Ab(ab) => ab.send_scoreboard_to(world, player),
            BgMode::Av(av) => av.send_scoreboard_to(world, player, self.shared.warmup.is_none()),
        }
    }

    /// The `world_safe_locs` graveyards the dying player's team owns in the active mode. upstream: the
    /// per-BG `SetGraveYardLinkTeam` relinks.
    pub(super) fn owned_graveyards(&self, alliance: bool) -> Vec<u32> {
        match &self.mode {
            BgMode::Wsg(wsg) => wsg.owned_graveyards(alliance),
            BgMode::Ab(ab) => ab.owned_graveyards(alliance),
            BgMode::Av(av) => av.owned_graveyards(alliance),
        }
    }
}

impl BgWsg {
    /// The guid of the player a bot heading for the enemy/friendly flag carrier should move to:
    /// supporters escort their own carrier (falling back to hunting the enemy carrier), others hunt
    /// the enemy carrier. `None` when the bot is itself the carrier or there is no carrier to
    /// escort/hunt. upstream: the WSG `supporter` branch of `selectObjective`.
    fn flag_carrier_target(
        &self,
        my_team: bg_wsg::Team,
        bot: ObjectGuid,
        supporter: bool,
    ) -> Option<ObjectGuid> {
        use crate::bg_wsg::FlagState;
        // A carrier's own run home is `carry_home`'s job, not this.
        if self.game.is_flag_carrier(bot) {
            return None;
        }
        // Our flag carrier = a team-mate carrying the enemy flag; the enemy carrier = whoever holds
        // our flag. upstream: `team flag carrier` / `enemy flag carrier` values.
        let team_fc = match self.game.flag(my_team.opposite()) {
            FlagState::Carried(carrier) if carrier != bot => Some(carrier),
            _ => None,
        };
        let enemy_fc = match self.game.flag(my_team) {
            FlagState::Carried(carrier) => Some(carrier),
            _ => None,
        };
        if supporter {
            team_fc.or(enemy_fc)
        } else {
            enemy_fc
        }
    }

    /// The position a WSG flag carrier should carry the enemy flag to: its own base flag stand (the
    /// capture area-trigger scores it there), or — when its own flag is *also* taken, so a capture
    /// cannot score — a stable per-bot hide spot to hold the flag until its own returns. `None` when
    /// the bot is not carrying the enemy flag. upstream: the WSG flag-carrier objective.
    fn carry_home(&self, my_team: bg_wsg::Team, bot: ObjectGuid) -> Option<(f32, f32, f32)> {
        if !self.game.is_flag_carrier(bot) {
            return None;
        }
        if matches!(self.game.flag(my_team), bg_wsg::FlagState::Carried(_)) {
            return Some(wsg_hide_spot(my_team, bot.counter()));
        }
        Some(match my_team {
            bg_wsg::Team::Alliance => WS_FLAG_POS_ALLIANCE,
            bg_wsg::Team::Horde => WS_FLAG_POS_HORDE,
        })
    }
}

impl BgAb {
    /// The Arathi Basin nodes worth heading to for a bot's role, as `(node index, banner guid)`: a
    /// defender targets neutral / ours-held-or-assaulting / enemy-contested nodes, an attacker
    /// neutral / enemy-contested / enemy-held. The caller resolves each banner's live map position.
    /// upstream: the AB arm of `selectObjective`.
    fn valid_nodes(&self, my_team: bg_wsg::Team, defender: bool) -> Vec<(u32, ObjectGuid)> {
        bg_ab::Node::ALL
            .into_iter()
            .filter(|&node| ab_node_role_target(self.game.node_status(node), my_team, defender))
            .filter_map(|node| {
                let banner = self
                    .banner_node
                    .iter()
                    .find_map(|(&go, &n)| (n == node).then_some(go))?;
                Some((u32::try_from(node.index()).unwrap_or(0), banner))
            })
            .collect()
    }
}

impl BgAv {
    /// The Alterac Valley nodes worth heading to for a bot's role, as `(node index, banner guid)`: a
    /// defender targets neutral / friendly nodes, an attacker neutral / enemy-held (AV tracks only an
    /// owner, no contested state). The caller resolves each banner's live map position. upstream: the
    /// AV arm of `selectObjective`.
    fn valid_nodes(&self, my_team: bg_wsg::Team, defender: bool) -> Vec<(u32, ObjectGuid)> {
        bg_av::AvNode::ALL
            .into_iter()
            .enumerate()
            .filter(|&(_, node)| av_node_role_target(self.game.node_owner(node), my_team, defender))
            .filter_map(|(index, node)| {
                let banner = self
                    .banner_node
                    .iter()
                    .find_map(|(&go, &n)| (n == node).then_some(go))?;
                Some((u32::try_from(index).unwrap_or(0), banner))
            })
            .collect()
    }

    /// The Alterac Valley end-game objective for a bot: rush the vulnerable enemy general, else (for
    /// supporters) contest a nearby Snowfall graveyard, else (for the rest) rally at and close on the
    /// enemy captain. `None` falls through to the node objectives. upstream: `SelectAvObjective`.
    pub(super) fn endgame_target(
        &self,
        world: &MapState,
        bot: ObjectGuid,
        role: u8,
    ) -> Option<(f32, f32, f32)> {
        use bg_av::AvNode;
        use bg_wsg::Team;
        /// Snowfall is only worth a detour when already roughly in view. upstream:
        /// `VISIBILITY_DISTANCE_LARGE`.
        const SNOWFALL_NEAR: f32 = 200.0;
        /// Bots rally at the captain-staging point until this many gather. upstream: `attackCount < 5`.
        const CAPTAIN_RALLY: usize = 5;
        /// Within this 2-D range counts toward the staging-rally tally. upstream: `getDefendersCount`
        /// range `10.0f`.
        const RALLY_RANGE_SQ: f32 = 10.0 * 10.0;
        /// First-strike window: more roles act as supporters in the opening minutes. upstream:
        /// `strifeTime = GetStartTime() < 10 * MINUTE`.
        const STRIFE_MS: u128 = 10 * 60 * 1000;

        let av = &self.game;
        let my_team = world.player_team(bot)?;
        let bot_pos = world.sim.map.get(bot).map(Entity::position)?;
        let enemy = my_team.opposite();

        // 1. Boss-rush: when the enemy general is vulnerable (none of its defensive towers/keep is
        //    still enemy-controlled), rush it. upstream: the end-boss block of `SelectAvObjective`.
        let boss_entry = match enemy {
            Team::Horde => AV_NPC_DREKTHAR,
            Team::Alliance => AV_NPC_VANNDAR,
        };
        if av.enemy_general_vulnerable(my_team)
            && let Some(pos) = world
                .creature_by_entry(boss_entry)
                .and_then(|g| world.sim.map.get(g))
                .map(Entity::position)
        {
            return Some((pos.x, pos.y, pos.z));
        }

        // Supporter threshold widens during the opening strife window. upstream:
        // `role < (strifeTime ? 4 : 2)`. The AV match begins ~at this instance's creation, so the
        // bot clock (also map-creation epoch) approximates `GetStartTime`.
        let strife = world.sim.bot_clock_epoch.elapsed().as_millis() < STRIFE_MS;
        let supporter = u32::from(role) < if strife { 4 } else { 2 };

        // 2. Snowfall graveyard (supporters): contest it when it isn't ours and we're already near it.
        //    upstream: the Snowfall block (enemy-contested / enemy-occupied / neutral).
        if supporter
            && av.node_owner(AvNode::SnowfallGrave) != Some(my_team)
            && let Some(&(x, y, z)) = self.named_location.get("AV_SNOWFALL_GRAVEYARD")
        {
            let dist_sq =
                (bot_pos.x - x).powi(2) + (bot_pos.y - y).powi(2) + (bot_pos.z - z).powi(2);
            if dist_sq <= SNOWFALL_NEAR * SNOWFALL_NEAR {
                return Some((x, y, z));
            }
        }

        // 3. Enemy captain (non-supporters): rally at the staging point until enough gather (and the
        //    captain isn't already engaged), then close in. upstream: the Galvangar / Balinda block.
        if !supporter {
            let (captain_entry, staging): (u32, &str) = match enemy {
                Team::Horde => (
                    AV_NPC_CAPTAIN_GALVANGAR,
                    "AV_ICEBLOOD_GARRISON_WAITING_ALLIANCE",
                ),
                Team::Alliance => (
                    AV_NPC_CAPTAIN_STONEHEARTH,
                    "AV_STONEHEART_OUTPOST_WAITING_HORDE",
                ),
            };
            // `creature_by_entry` only returns a living captain; a dead one falls through to nodes.
            if let Some(cap_guid) = world.creature_by_entry(captain_entry)
                && let Some(cap_pos) = world.sim.map.get(cap_guid).map(Entity::position)
                && let Some(&(sx, sy, sz)) = self.named_location.get(staging)
            {
                let cap_in_combat = world.sim.melee.state.contains_key(&cap_guid);
                let gathered = world
                    .sim
                    .map
                    .iter()
                    .filter(|entity| matches!(entity, Entity::Player(_)))
                    .filter(|entity| {
                        let p = entity.position();
                        entity.health() > 0
                            && world.player_team(entity.guid()) == Some(my_team)
                            && !world.sim.melee.state.contains_key(&entity.guid())
                            && (p.x - sx).powi(2) + (p.y - sy).powi(2) <= RALLY_RANGE_SQ
                    })
                    .count();
                if gathered < CAPTAIN_RALLY && !cap_in_combat {
                    return Some((sx, sy, sz));
                }
                return Some((cap_pos.x, cap_pos.y, cap_pos.z));
            }
        }
        None
    }
}

// ---- Pure battleground helper fns (no `self`), moved from world.rs. `world.rs` bot-AI and
// packet-dispatch code that still needs them imports them from this module. ----

/// The start-delay warmup of a battleground: the doors-shut window before the match goes live, with
/// the per-threshold countdown announcements already fired tracked as a bitmask. upstream:
/// `BattleGround::m_StartDelayTime` + the `BG_STARTING_EVENT_*` flags.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BgWarmup {
    /// When the warmup ends and the match goes in progress.
    pub(crate) active_at: Instant,
    /// Which countdown announcements have fired: bit 0 = "two minutes", bit 1 = "one minute",
    /// bit 2 = "thirty seconds". upstream: the `BG_STARTING_EVENT_{1,2,3}` bits.
    pub(crate) announced: u8,
}

/// The WSG hide spot a flag carrier of `team` (whose own flag is also taken) retreats to, picked
/// deterministically per-bot from `guid_counter` so a bot commits to one rather than dithering
/// between the five each tick (upstream re-rolls `urand(0, 4)`). upstream: `WS_FLAG_HIDE_<team>`.
pub(crate) fn wsg_hide_spot(team: bg_wsg::Team, guid_counter: u32) -> (f32, f32, f32) {
    let spots: &[(f32, f32, f32)] = match team {
        bg_wsg::Team::Alliance => &WS_FLAG_HIDE_ALLIANCE,
        bg_wsg::Team::Horde => &WS_FLAG_HIDE_HORDE,
    };
    let idx = usize::try_from(guid_counter).unwrap_or(0) % spots.len();
    spots.iter().copied().nth(idx).unwrap_or_default()
}

/// Whether an Arathi Basin node in `status` is one a bot of `my_team` and role should head to: a
/// `defender` goes for neutral, our held/assaulting, or enemy-contested (under assault) nodes; an
/// attacker goes for neutral, enemy-contested, or enemy-held nodes. upstream:
/// `BGTactics::selectObjective`'s `BATTLEGROUND_AB` `defender`/`!defender` filter.
pub(crate) fn ab_node_role_target(
    status: bg_ab::NodeStatus,
    my_team: bg_wsg::Team,
    defender: bool,
) -> bool {
    match status {
        bg_ab::NodeStatus::Neutral => true,
        bg_ab::NodeStatus::Occupied(team) => {
            if team == my_team {
                defender
            } else {
                !defender
            }
        }
        bg_ab::NodeStatus::Contested(team) => team != my_team || defender,
    }
}

/// Whether an Alterac Valley node `owner` (`None` = neutral) is one a bot of `my_team` and role
/// should head to: defenders hold neutral or friendly graveyards/towers, attackers push neutral or
/// enemy ones. AV tracks only an owner (no contested state), so this is coarser than the AB filter.
/// upstream: the assault/defend node lists in `SelectAvObjective*`.
pub(crate) fn av_node_role_target(
    owner: Option<bg_wsg::Team>,
    my_team: bg_wsg::Team,
    defender: bool,
) -> bool {
    match owner {
        None => true,
        Some(team) if team == my_team => defender,
        Some(_) => !defender,
    }
}

/// The Warsong Gulch base whose flag a flag object belongs to (base or dropped). upstream:
/// `wsgFlagId` / `wsDroppedFlagId`.
pub(crate) fn wsg_flag_team_of_go(go_entry: u32) -> Option<bg_wsg::Team> {
    match go_entry {
        GO_WSG_SILVERWING_FLAG => Some(bg_wsg::Team::Alliance),
        GO_WSG_WARSONG_FLAG => Some(bg_wsg::Team::Horde),
        _ => None,
    }
}

/// The base flag gameobject entry for a team.
pub(crate) fn wsg_base_flag_entry(team: bg_wsg::Team) -> u32 {
    match team {
        bg_wsg::Team::Alliance => GO_WSG_SILVERWING_FLAG,
        bg_wsg::Team::Horde => GO_WSG_WARSONG_FLAG,
    }
}

/// The dropped-flag gameobject entry for a team's base flag.
#[cfg(test)]
pub(crate) fn wsg_drop_go_entry(team: bg_wsg::Team) -> u32 {
    match team {
        bg_wsg::Team::Alliance => GO_WSG_SILVERWING_FLAG_DROP,
        bg_wsg::Team::Horde => GO_WSG_WARSONG_FLAG_DROP,
    }
}

/// The base whose flag a dropped-flag gameobject belongs to. upstream: `wsDroppedFlagId`.
pub(crate) fn wsg_team_of_drop_go(entry: u32) -> Option<bg_wsg::Team> {
    match entry {
        GO_WSG_SILVERWING_FLAG_DROP => Some(bg_wsg::Team::Alliance),
        GO_WSG_WARSONG_FLAG_DROP => Some(bg_wsg::Team::Horde),
        _ => None,
    }
}

/// The Alterac Valley banner-event state (`event2`) for a node owned (or contested) by `owner`.
/// `event2 = teamIndex * 2 + state`, with team index alliance 0 / horde 1 / neutral 2 and state
/// assaulted 0 / controlled 1. upstream: the `SpawnEvent` `event2` of `PopulateNode`.
pub(crate) fn av_event2(owner: Option<bg_wsg::Team>, contested: bool) -> u8 {
    bg_team_index(owner) * 2 + u8::from(!contested)
}

/// Spawns and despawns the creatures an Alterac Valley node change implies: the node's own
/// owner-keyed set (the NPCs posted at it) and, for a graveyard, its guard detail.
///
/// A graveyard's guards belong to a *second* family (`BG_AV_MAX_NODES + node`), keyed on the owning
/// team and on how far that team has carried the armour-scrap quest chain — `grave_defender_type` is
/// [`bg_av::AlteracValley::grave_defender_type`] for the owning team. They are present only while
/// the node is controlled: assaulting a graveyard clears its guards, and taking it posts the new
/// owner's. The node's own family carries the assaulted/controlled state instead, so it is always
/// spawned.
///
/// upstream: `BattleGroundAV::PopulateNode`.
fn av_populate_node(
    shared: &mut BgShared,
    world: &mut MapState,
    node: bg_av::AvNode,
    owner: bg_wsg::Team,
    contested: bool,
    grave_defender_type: u8,
) {
    let now = Instant::now();
    let family = u8::try_from(node.index()).unwrap_or(0);
    if !node.is_tower() {
        let guards = AV_EVENT_GRAVE_DEFENDERS + family;
        if contested {
            // Upstream despawns `prevOwner * BG_AV_MAX_GRAVETYPES + graveDefenderType`, mixing the
            // previous owner's team index with the *new* owner's guard rank; when the two teams have
            // handed in different numbers of armour scraps that names an event which is not the live
            // one, `SpawnEvent(.., false)` no-ops on it, and the losing side's guards stay standing
            // at a graveyard they no longer hold. Filed as U17; this despawns whatever of the
            // family is actually up, which is what upstream means and what it computes whenever the
            // two ranks agree.
            if let Some(active) = shared.events.active_event(guards) {
                shared.events.spawn_event(world, guards, active, false, now);
            }
        } else {
            shared.events.spawn_event(
                world,
                guards,
                bg_team_index(Some(owner)) * AV_EVENT_MAX_GRAVETYPES + grave_defender_type,
                true,
                now,
            );
        }
    }
    shared
        .events
        .spawn_event(world, family, av_event2(Some(owner), contested), true, now);
}

/// Swaps a mine's crew and its boss to the claiming team's (or back to the neutral set when it
/// reverts). upstream: `BattleGroundAV::ChangeMineOwner` → `SpawnEvent(BG_AV_MINE_EVENT + mineId,
/// newOwnerTeamIdx, true)` + its `BG_AV_MINE_BOSSES` twin.
fn av_populate_mine(
    shared: &mut BgShared,
    world: &mut MapState,
    mine: bg_av::AvMine,
    owner: Option<bg_wsg::Team>,
) {
    let now = Instant::now();
    let index = u8::try_from(mine.index()).unwrap_or(0);
    let event2 = bg_team_index(owner);
    shared
        .events
        .spawn_event(world, AV_EVENT_MINE + index, event2, true, now);
    shared
        .events
        .spawn_event(world, AV_EVENT_MINE_BOSSES + index, event2, true, now);
}

/// A team's index in the upstream two-team arrays: alliance 0, horde 1, neither 2. It is the first
/// factor of nearly every battleground spawn-event `event2`. upstream: `PvpTeamIndex`
/// (`TEAM_INDEX_ALLIANCE` / `TEAM_INDEX_HORDE` / `TEAM_INDEX_NEUTRAL`).
pub(crate) fn bg_team_index(team: Option<bg_wsg::Team>) -> u8 {
    match team {
        Some(bg_wsg::Team::Alliance) => 0,
        Some(bg_wsg::Team::Horde) => 1,
        None => 2,
    }
}

/// The Arathi Basin spawn-event state (`event2`) for a node in `status`: neutral 0, contested
/// `1 + teamIndex`, occupied `3 + teamIndex`. The stablehands, blacksmiths and spirit guide at a node
/// belong to its *occupied* events, so a contested node has neither faction's staff present.
/// upstream: `ABNodeStatus` (`BG_AB_NODE_TYPE_CONTESTED` / `_OCCUPIED` + the team index).
pub(crate) fn ab_event2(status: bg_ab::NodeStatus) -> u8 {
    match status {
        bg_ab::NodeStatus::Neutral => 0,
        bg_ab::NodeStatus::Contested(team) => 1 + bg_team_index(Some(team)),
        bg_ab::NodeStatus::Occupied(team) => 3 + bg_team_index(Some(team)),
    }
}

/// The Arathi Basin node a neutral banner gameobject entry belongs to. The team/contested banners
/// share entries across nodes (resolved by spawn-event index upstream), so only the neutral banners
/// identify their node by entry. upstream: `BG_AB_BANNER_*` / `GetGameObjectEventIndex`.
pub(crate) fn ab_node_of_neutral_banner(entry: u32) -> Option<bg_ab::Node> {
    match entry {
        GO_AB_BANNER_STABLE => Some(bg_ab::Node::Stables),
        GO_AB_BANNER_BLACKSMITH => Some(bg_ab::Node::Blacksmith),
        GO_AB_BANNER_FARM => Some(bg_ab::Node::Farm),
        GO_AB_BANNER_LUMBER_MILL => Some(bg_ab::Node::LumberMill),
        GO_AB_BANNER_MINE => Some(bg_ab::Node::GoldMine),
        _ => None,
    }
}

/// The display name of an Arathi Basin node in the system chat. upstream: the `LANG_BG_AB_NODE_*`
/// strings (the `%s` node argument of the node messages).
pub(crate) fn ab_node_name(node: bg_ab::Node) -> &'static str {
    match node {
        bg_ab::Node::Stables => "Stables",
        bg_ab::Node::Blacksmith => "Blacksmith",
        bg_ab::Node::Farm => "Farm",
        bg_ab::Node::LumberMill => "Lumber Mill",
        bg_ab::Node::GoldMine => "Gold Mine",
    }
}

/// The `world_safe_locs` graveyard a node grants its holder. upstream: `abGraveyardIds`
/// (`AB_GRAVEYARD_*`), relinked to the capturing team by `SetGraveYardLinkTeam`.
pub(crate) fn ab_node_graveyard(node: bg_ab::Node) -> u32 {
    match node {
        bg_ab::Node::Stables => 895,
        bg_ab::Node::Blacksmith => 894,
        bg_ab::Node::Farm => 893,
        bg_ab::Node::LumberMill => 897,
        bg_ab::Node::GoldMine => 896,
    }
}

/// A node's display name in a herald yell. upstream: `BattleGroundAV::GetNodeMessageId`
/// (`LANG_BG_AV_NODE_*`).
pub(crate) fn av_node_message_name(node: bg_av::AvNode) -> &'static str {
    match node {
        bg_av::AvNode::FirstAidStation => "Stormpike Aid Station",
        bg_av::AvNode::StormpikeGrave => "Stormpike Graveyard",
        bg_av::AvNode::StoneheartGrave => "Stonehearth Graveyard",
        bg_av::AvNode::SnowfallGrave => "Snowfall Graveyard",
        bg_av::AvNode::IcebloodGrave => "Iceblood Graveyard",
        bg_av::AvNode::FrostwolfGrave => "Frostwolf Graveyard",
        bg_av::AvNode::FrostwolfHut => "Frostwolf Relief Hut",
        bg_av::AvNode::DunbaldarSouth => "Dun Baldar South Bunker",
        bg_av::AvNode::DunbaldarNorth => "Dun Baldar North Bunker",
        bg_av::AvNode::IcewingBunker => "Icewing Bunker",
        bg_av::AvNode::StoneheartBunker => "Stonehearth Bunker",
        bg_av::AvNode::IcebloodTower => "Iceblood Tower",
        bg_av::AvNode::TowerPoint => "Tower Point",
        bg_av::AvNode::FrostwolfEast => "East Frostwolf Tower",
        bg_av::AvNode::FrostwolfWest => "West Frostwolf Tower",
    }
}

/// A mine's display name in a herald yell. upstream: `LANG_BG_AV_MINE_NORTH` / `LANG_BG_AV_MINE_SOUTH`.
pub(crate) fn av_mine_name(mine: bg_av::AvMine) -> &'static str {
    match mine {
        bg_av::AvMine::Irondeep => "Irondeep Mine",
        bg_av::AvMine::Coldtooth => "Coldtooth Mine",
    }
}

/// The `world_safe_locs` graveyard a graveyard node grants its holder, or `None` for a tower/bunker
/// (no graveyard). upstream: `avNodeDefaults[node].graveyardId` (`BG_AV_GRAVE_*`), relinked to the
/// controlling team by `SetGraveYardLinkTeam`.
pub(crate) fn av_node_graveyard(node: bg_av::AvNode) -> Option<u32> {
    Some(match node {
        bg_av::AvNode::FirstAidStation => 751,
        bg_av::AvNode::StormpikeGrave => 689,
        bg_av::AvNode::StoneheartGrave => 729,
        bg_av::AvNode::SnowfallGrave => 169,
        bg_av::AvNode::IcebloodGrave => 749,
        bg_av::AvNode::FrostwolfGrave => 690,
        bg_av::AvNode::FrostwolfHut => 750,
        _ => return None,
    })
}

/// A team's name for a battleground system message. upstream: `LANG_BG_ALLY` / `LANG_BG_HORDE`.
pub(crate) fn bg_faction_name(team: bg_wsg::Team) -> &'static str {
    match team {
        bg_wsg::Team::Alliance => "Alliance",
        bg_wsg::Team::Horde => "Horde",
    }
}

/// The `CHAT_MSG_BG_SYSTEM_*` chat type for `team`. The actor the client substitutes for `$n`
/// travels beside it as the line's sender guid (`EMPTY` when the message has no actor) — on the
/// wire they are two independent fields. upstream: the per-team `chatSystem` argument of
/// `SendMessage2ToAll`.
pub(crate) fn bg_system_chat_type(team: bg_wsg::Team) -> u32 {
    match team {
        bg_wsg::Team::Alliance => wire::server::chat::CHAT_MSG_BG_SYSTEM_ALLIANCE,
        bg_wsg::Team::Horde => wire::server::chat::CHAT_MSG_BG_SYSTEM_HORDE,
    }
}

/// A node's neutral banner gameobject entry. upstream: `BG_AB_BANNER_*` (the neutral set).
pub(crate) fn ab_neutral_banner_of_node(node: bg_ab::Node) -> u32 {
    match node {
        bg_ab::Node::Stables => GO_AB_BANNER_STABLE,
        bg_ab::Node::Blacksmith => GO_AB_BANNER_BLACKSMITH,
        bg_ab::Node::Farm => GO_AB_BANNER_FARM,
        bg_ab::Node::LumberMill => GO_AB_BANNER_LUMBER_MILL,
        bg_ab::Node::GoldMine => GO_AB_BANNER_MINE,
    }
}

/// The node whose centre (its neutral banner's position) is nearest `position`, by squared distance.
/// Resolves which node a shared-entry team/contested banner belongs to. upstream: the per-node banner
/// grouping (`GetGameObjectEventIndex`).
pub(crate) fn ab_nearest_node(
    centres: &[(bg_ab::Node, Position)],
    position: Position,
) -> Option<bg_ab::Node> {
    centres
        .iter()
        .min_by(|(_, a), (_, b)| {
            let da = (a.x - position.x).powi(2)
                + (a.y - position.y).powi(2)
                + (a.z - position.z).powi(2);
            let db = (b.x - position.x).powi(2)
                + (b.y - position.y).powi(2)
                + (b.z - position.z).powi(2);
            da.total_cmp(&db)
        })
        .map(|(node, _)| *node)
}

/// The banner gameobject entry shown for `node` in `status`. Team/contested banners share an entry
/// across nodes; the neutral banner is node-specific. upstream: the `SpawnEvent` banner for the
/// node's `ABNodeStatus`.
pub(crate) fn ab_banner_entry(node: bg_ab::Node, status: bg_ab::NodeStatus) -> u32 {
    match status {
        bg_ab::NodeStatus::Neutral => ab_neutral_banner_of_node(node),
        bg_ab::NodeStatus::Contested(bg_wsg::Team::Alliance) => GO_AB_BANNER_CONTESTED_A,
        bg_ab::NodeStatus::Contested(bg_wsg::Team::Horde) => GO_AB_BANNER_CONTESTED_H,
        bg_ab::NodeStatus::Occupied(bg_wsg::Team::Alliance) => GO_AB_BANNER_ALLIANCE,
        bg_ab::NodeStatus::Occupied(bg_wsg::Team::Horde) => GO_AB_BANNER_HORDE,
    }
}

/// The flag-icon world-state value for a flag's state. The HUD lights only while a carrier holds the
/// flag; at base or dropped on the ground it stays dim. upstream: the `BG_WS_FLAG_ICON_*` HUD value
/// (`VISIBLE` on pickup, `INVISIBLE` on drop/capture/return/reset).
pub(crate) fn wsg_flag_icon(state: bg_wsg::FlagState) -> u32 {
    match state {
        bg_wsg::FlagState::OnBase | bg_wsg::FlagState::OnGround => WSG_FLAG_ICON_INVISIBLE,
        // A carrier released after the match left progress leaves the icon as the pickup lit it:
        // that arm writes no HUD state. upstream: `HandlePlayerDroppedFlag` (:229-236).
        bg_wsg::FlagState::Carried(_) | bg_wsg::FlagState::Released => WSG_FLAG_ICON_VISIBLE,
    }
}

/// The flag-carrier HUD world state for a **carrying** team — the team of the player holding a flag,
/// which is always the *opposite* of the flag's owner. Alliance's icon is 2339, horde's 2338.
///
/// The distinction is load-bearing and easy to invert: every upstream write is
/// `wsFlagHUDPickedUp[teamIdx]` where `teamIdx` is the *acting player's* team
/// (`BattleGroundWS.cpp:192,246,268,297,320`), never the team whose flag moved. upstream:
/// `wsFlagHUDPickedUp[PVP_TEAM_COUNT] = { BG_WS_STATE_FLAG_ALLIANCE, BG_WS_STATE_FLAG_HORDE }`
/// (`BattleGroundWS.h:149`).
fn wsg_carrier_hud_world_state(carrier: bg_wsg::Team) -> u32 {
    match carrier {
        bg_wsg::Team::Alliance => WS_WSG_FLAG_ALLIANCE,
        bg_wsg::Team::Horde => WS_WSG_FLAG_HORDE,
    }
}

/// The capture-count world state for a team.
pub(crate) fn wsg_capture_world_state(team: bg_wsg::Team) -> u32 {
    match team {
        bg_wsg::Team::Alliance => WS_WSG_CAPTURES_ALLIANCE,
        bg_wsg::Team::Horde => WS_WSG_CAPTURES_HORDE,
    }
}

/// Where a player leaving a battleground is teleported: their saved `entry` point, falling back to the
/// home bind when none was recorded. The pure core of [`MapState::bg_leave_battleground`]'s
/// destination choice. upstream: `Player::TeleportToBGEntryPoint` (with its home-bind fallback).
pub(crate) fn bg_leave_destination(entry: Option<Position>, home: Position) -> Position {
    entry.unwrap_or(home)
}

// ---- Battleground gameobject / worldstate / spell / reward consts, moved from world.rs ----

/// `Deserter` — the 15-minute debuff that blocks re-queueing, applied to a player who leaves a
/// battleground while it is still being fought. upstream: `SharedDefines.h`
/// `SPELL_ID_BATTLEGROUND_DESERTER` (26013).
pub(crate) const SPELL_BATTLEGROUND_DESERTER: u32 = 26013;

/// Whether the spells a player carries bar them from queueing for — or porting into — a
/// battleground. Exactly one does: the Deserter debuff. Upstream applies this check inside
/// `CanJoinToBattleground`, which every join reaches, so it must gate BOTH of the port's join
/// paths: the session's `CMSG_BATTLEMASTER_JOIN`/`CMSG_BATTLEFIELD_PORT` pre-check and the
/// map-side dispatch the playerbot manager's battleground fill goes through. Gating only the
/// session leaves the second wide open.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanJoinToBattleground` — the
/// `GetDummyAura(SPELL_ID_BATTLEGROUND_DESERTER)` arm, which answers
/// `BG_GROUP_JOIN_STATUS_DESERTERS`.
pub(crate) fn deserter_blocks_battleground_join(spells: impl IntoIterator<Item = u32>) -> bool {
    spells
        .into_iter()
        .any(|spell| spell == SPELL_BATTLEGROUND_DESERTER)
}
/// The battleground start-delay: doors stay shut for two minutes while the countdown announces.
/// upstream: `BattleGround.h` `BG_START_DELAY_2M` (120000 ms).
pub(crate) const BG_WARMUP: Duration = Duration::from_mins(2);
/// The Alliance and Horde battleground spirit guides. upstream: `BattleGround.h`
/// `BG_NPC_SPIRIT_GUIDE_ALLIANCE` / `BG_NPC_SPIRIT_GUIDE_HORDE`.
pub(crate) const BG_NPC_SPIRIT_GUIDE_ALLIANCE: u32 = 13116;
pub(crate) const BG_NPC_SPIRIT_GUIDE_HORDE: u32 = 13117;
/// How far a spirit guide's Spirit Heal (22012) reaches, and how far its removal repops waiting
/// ghosts: `SpellRadius.dbc` index 9, and `npc_spirit_guideAI::CorpseRemoved`'s
/// `IsWithinDistInMap(m_creature, 20.0f)`.
pub(crate) const BG_SPIRIT_HEAL_RADIUS: f32 = 20.0;
/// Waiting to Resurrect: the aura a ghost queued at a spirit guide holds until a Spirit Heal
/// reaches it. upstream: battlegrounds.cpp `SPELL_WAITING_TO_RESURRECT`.
pub(crate) const SPELL_WAITING_TO_RESURRECT: u32 = 2584;
/// Spirit Heal: what a spirit guide's channel fires every 30 s. upstream: battlegrounds.cpp
/// `SPELL_SPIRIT_HEAL`.
const SPELL_SPIRIT_HEAL: u32 = 22_012;

/// One landing of a `SPELL_EFFECT_SPIRIT_HEAL` spell: a dead player in the world is resurrected at
/// full health where they stand, and their pet comes back with them. The guide's own Spirit Heal
/// (22012) takes only a ghost still Waiting to Resurrect; a living target, a non-player and (for
/// 22012) a ghost without the aura are passed by.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSpiritHeal` (:5461-5493)
pub(super) fn bg_spirit_heal(world: &mut MapState, target: ObjectGuid, spell_id: u32) {
    if !matches!(world.sim.map.get(target), Some(Entity::Player(p)) if p.is_dead()) {
        return;
    }
    if spell_id == SPELL_SPIRIT_HEAL
        && !world
            .sim
            .aura
            .book
            .of(target)
            .iter()
            .any(|aura| aura.spell == SPELL_WAITING_TO_RESURRECT)
    {
        return;
    }
    // The heal's own effect brings the pet back too, once the (possibly plugin-deferred) revive
    // lands.
    world.sim.spirit_heal_pets.insert(target);
    bg_request_revive(world, target);
}
/// How far from the assaulting player Alterac Valley looks for the defending graveyard's spirit
/// guide. upstream: `BattleGroundAV::ProcessPlayerAssaultsPoint`'s
/// `GetClosestCreatureWithEntry(player, .., 100.f)`.
const AV_ASSAULT_GUIDE_SEARCH: f32 = 100.0;

/// The team whose spirit guide `entry` is, or `None` for any other creature.
pub(crate) const fn bg_spirit_guide_team(entry: u32) -> Option<bg_wsg::Team> {
    match entry {
        BG_NPC_SPIRIT_GUIDE_ALLIANCE => Some(bg_wsg::Team::Alliance),
        BG_NPC_SPIRIT_GUIDE_HORDE => Some(bg_wsg::Team::Horde),
        _ => None,
    }
}

/// A spirit guide standing at `at` is leaving the field: every ghost Waiting to Resurrect within
/// 20 yd of it is sent to another graveyard (and keeps waiting there). upstream:
/// classic/src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp
/// `npc_spirit_guideAI::CorpseRemoved` (:77-96) — `RepopAtGraveyard()` for each player in range
/// holding `SPELL_WAITING_TO_RESURRECT`; "now this node won't be counted and another node is
/// searched".
pub(super) fn bg_repop_waiting_ghosts_near(world: &MapState, at: &Position) {
    for &ghost in world.sim.sessions.keys() {
        let waiting = world
            .sim
            .aura
            .book
            .of(ghost)
            .iter()
            .any(|aura| aura.spell == SPELL_WAITING_TO_RESURRECT);
        if waiting
            && matches!(world.sim.map.get(ghost), Some(Entity::Player(p))
            if super::distance_3d(&p.position, at) <= BG_SPIRIT_HEAL_RADIUS)
        {
            let _ = world
                .sim
                .self_tx
                .send(super::MapCommand::RepopAtGraveyard { player: ghost });
        }
    }
}
/// End-of-match reward spells per battleground: the winner's-mark spell (grants 3 marks), the
/// loser's-mark spell (1 mark), and the win quest-credit spell (winners only). upstream:
/// `BattleGround.h` `SPELL_{WS,AB,AV}_MARK_{WINNER,LOSER}` + `SPELL_{WS,AB,AV}_QUEST_REWARD`.
pub(crate) const SPELL_WS_MARK_WINNER: u32 = 24951;
pub(crate) const SPELL_WS_MARK_LOSER: u32 = 24950;
pub(crate) const SPELL_WS_QUEST_REWARD: u32 = 43483;
pub(crate) const SPELL_AB_MARK_WINNER: u32 = 24953;
pub(crate) const SPELL_AB_MARK_LOSER: u32 = 24952;
pub(crate) const SPELL_AB_QUEST_REWARD: u32 = 43484;
pub(crate) const SPELL_AV_MARK_WINNER: u32 = 24955;
pub(crate) const SPELL_AV_MARK_LOSER: u32 = 24954;
pub(crate) const SPELL_AV_QUEST_REWARD: u32 = 43475;
/// The victory fanfare played to the winning team at match end. upstream: `BattleGround.h`
/// `SOUND_{ALLIANCE,HORDE}_WINS`.
pub(crate) const SOUND_ALLIANCE_WINS: u32 = 8455;
pub(crate) const SOUND_HORDE_WINS: u32 = 8454;
/// Played to everyone the instant the start gates open. upstream: `BattleGround.h` `SOUND_BG_START`.
pub(crate) const SOUND_BG_START: u32 = 3439;
/// The start gates each battleground pens its teams behind, by gameobject entry: the six Warsong
/// Gulch doors, the two Arathi Basin doors, and the Alterac Valley gate. These are exactly the
/// `gameobject_battleground` rows carrying `BG_EVENT_DOOR` (`event1` = 254, `event2` = 0) on maps
/// 489 / 529 / 30, pinned by entry because the port has no `gameobject_battleground` door loader —
/// the same shape as `AV_CLICKABLE_BANNERS`. Every one spawns closed (`GO_STATE_READY`) and is
/// opened once, when the warmup ends. upstream: `OpenDoorEvent(BG_EVENT_DOOR)`, called by each
/// battleground's `StartingEventOpenDoors` (`StartingEventCloseDoors` is an empty base virtual in
/// classic — the doors are simply never opened before that).
pub(crate) const BG_DOOR_ENTRIES: [u32; 9] = [
    179_916, 179_917, 179_918, 179_919, 179_920, 179_921, 180_255, 180_256, 180_424,
];
/// How long an opened battleground gate stays open. upstream: the `RESPAWN_ONE_DAY` restore time
/// `DoorOpen` passes to `UseDoorOrButton` (the doors' `autoCloseTime` is 0, so they latch open).
pub(crate) const BG_DOOR_OPEN_SECS: u32 = 24 * 60 * 60;
/// How often the start-delay pass puts stragglers back at their team's start spawn. upstream:
/// `BattleGround.h`'s player-position check interval, 1000 ms (whose own identifier is misspelled
/// upstream, so it is not quoted here — the spellchecker rejects it).
pub(crate) const BG_START_POSITION_CHECK: Duration = Duration::from_secs(1);
/// The `Holidays.dbc` ids of the three Call to Arms weekends (`game_event.holiday`). upstream:
/// `SharedDefines.h` `HOLIDAY_CALL_TO_ARMS_{AV,WS,AB}`.
pub(crate) const HOLIDAY_CALL_TO_ARMS_AV: u16 = 283;
pub(crate) const HOLIDAY_CALL_TO_ARMS_WS: u16 = 284;
pub(crate) const HOLIDAY_CALL_TO_ARMS_AB: u16 = 285;
// Warsong Gulch object/world-state/trigger data. upstream: `BattleGroundWS.h`.
/// The Alliance Silverwing base flag (taken by horde). upstream: `GO_WS_SILVERWING_FLAG`.
pub(crate) const GO_WSG_SILVERWING_FLAG: u32 = 179_830;
/// The Horde Warsong base flag (taken by alliance). upstream: `GO_WS_WARSONG_FLAG`.
pub(crate) const GO_WSG_WARSONG_FLAG: u32 = 179_831;
/// The Alliance / Horde dropped-flag gameobjects (placed where a carrier dies). upstream:
/// `GO_WS_SILVERWING_FLAG_DROP` / `GO_WS_WARSONG_FLAG_DROP`.
pub(crate) const GO_WSG_SILVERWING_FLAG_DROP: u32 = 179_785;
pub(crate) const GO_WSG_WARSONG_FLAG_DROP: u32 = 179_786;
/// How long a dropped flag lies on the ground before it auto-returns. upstream: `BG_WS_FLAG_DROP_TIME`.
pub(crate) const WSG_FLAG_DROP_TIME: Duration = Duration::from_secs(10);
/// The carrier auras' `SEND_EVENT`s: the Silverwing (alliance) / Warsong (horde) flag was clicked,
/// "source player, target go". upstream: `BattleGroundWS.h` `WS_EVENT_ALLIANCE_FLAG_PICKUP` /
/// `WS_EVENT_HORDE_FLAG_PICKUP`.
const WS_EVENT_ALLIANCE_FLAG_PICKUP: u32 = 8504;
const WS_EVENT_HORDE_FLAG_PICKUP: u32 = 8505;
/// The dropped flags' own `flagdrop.eventID`s, raised by their use (source the object, target the
/// user). upstream: `BattleGroundWS.h` `WS_EVENT_ALLIANCE_FLAG_DROPPED_PICKUP` /
/// `WS_EVENT_HORDE_FLAG_DROPPED_PICKUP`.
const WS_EVENT_ALLIANCE_FLAG_DROPPED_PICKUP: u32 = 8623;
const WS_EVENT_HORDE_FLAG_DROPPED_PICKUP: u32 = 8624;
/// The flag clicks, each flag object's `pickupSpell`: Alliance Flag Click (the Silverwing flag's)
/// and Horde Flag Click (the Warsong flag's). upstream: battlegrounds.cpp `FlagClickBg`.
pub(crate) const SPELL_ALLIANCE_FLAG_CLICK: u32 = 23_383;
pub(crate) const SPELL_HORDE_FLAG_CLICK: u32 = 23_384;
/// Played to everyone when the Alliance / Horde flag is picked up, and when a player returns a
/// dropped flag. upstream: `BattleGroundWS.h` `BG_WS_SOUND_ALLIANCE_FLAG_PICKED_UP`,
/// `BG_WS_SOUND_HORDE_FLAG_PICKED_UP`, `BG_WS_SOUND_FLAG_RETURNED` (via `wsgFlagData`).
const WSG_SOUND_ALLIANCE_FLAG_PICKED_UP: u32 = 8174;
const WSG_SOUND_HORDE_FLAG_PICKED_UP: u32 = 8212;
const WSG_SOUND_FLAG_RETURNED: u32 = 8192;
/// Played to everyone when the Alliance / Horde scores a capture. upstream: `BattleGroundWS.h`
/// `BG_WS_SOUND_FLAG_CAPTURED_ALLIANCE` / `BG_WS_SOUND_FLAG_CAPTURED_HORDE` (via `wsgFlagData`).
const WSG_SOUND_FLAG_CAPTURED_ALLIANCE: u32 = 8173;
const WSG_SOUND_FLAG_CAPTURED_HORDE: u32 = 8213;
/// The Alliance / Horde capture-count world states. upstream: `BG_WS_STATE_CAPTURES_*`.
pub(crate) const WS_WSG_CAPTURES_ALLIANCE: u32 = 1581;
pub(crate) const WS_WSG_CAPTURES_HORDE: u32 = 1582;
/// The max-captures world state (shows "/3" on the scoreboard). upstream: `BG_WS_STATE_CAPTURES_MAX`.
pub(crate) const WS_WSG_CAPTURES_MAX: u32 = 1601;
/// The Alliance / Horde flag-icon world states. upstream: `BG_WS_STATE_FLAG_*`.
pub(crate) const WS_WSG_FLAG_ALLIANCE: u32 = 2339;
pub(crate) const WS_WSG_FLAG_HORDE: u32 = 2338;
/// The five hide spots a flag carrier retreats to while its own team's flag is also taken (so it
/// cannot cap) — it holds the enemy flag there until our flag returns. upstream:
/// `WS_FLAG_HIDE_ALLIANCE` / `WS_FLAG_HIDE_HORDE` in `BattleGroundTactics.cpp`.
pub(crate) const WS_FLAG_HIDE_ALLIANCE: [(f32, f32, f32); 5] = [
    (1529.249, 1456.47, 353.04),
    (1540.286, 1476.026, 352.692),
    (1495.807, 1466.774, 352.350),
    (1531.0, 1463.774, 362.850),
    (1476.0, 1488.0, 373.850),
];
pub(crate) const WS_FLAG_HIDE_HORDE: [(f32, f32, f32); 5] = [
    (928.178, 1458.432, 346.889),
    (914.954, 1439.54, 346.415),
    (924.0, 1454.0, 355.0),
    (963.0, 1421.0, 367.0),
    // upstream's `WS_FLAG_HIDE_HORDE` repeats the 4th spot as the 5th (no distinct fifth).
    (963.0, 1421.0, 367.0),
];
/// Played to everyone when both flags are placed back at their bases after a capture. upstream:
/// `BattleGroundWS.h` `BG_WS_SOUND_FLAGS_RESPAWNED`.
pub(crate) const WSG_SOUND_FLAGS_RESPAWNED: u32 = 8232;
/// The system line announcing that post-capture respawn — `mangos_string` 613, verbatim. upstream:
/// `LANG_BG_WS_F_PLACED` sent with `CHAT_MSG_BG_SYSTEM_NEUTRAL`.
pub(crate) const WSG_FLAGS_PLACED_MESSAGE: &str = "The flags are now placed at their bases.";
/// Flag-carrier HUD icon worldstate values. The 1.12 client keys its flag indicator on these exact
/// numbers: `INVISIBLE` (dim) while the flag sits at base or on the ground, `VISIBLE` (lit) while a
/// carrier holds it. `INACTIVE` is the pre-init/reset value. upstream: `BattleGroundWS.h`
/// `WSFlagIconStates` (`BG_WS_FLAG_ICON_*`: INACTIVE 0 / INVISIBLE 1 / VISIBLE 2).
pub(crate) const WSG_FLAG_ICON_INVISIBLE: u32 = 1;
pub(crate) const WSG_FLAG_ICON_VISIBLE: u32 = 2;
/// Reputation a flag capture awards the scoring team. upstream: `BattleGroundWS.h`
/// `BG_WS_NORMAL_FLAG_CAPTURE_REPUTATION` / `BG_WS_WEEKEND_FLAG_CAPTURE_REPUTATION`, chosen in
/// `BattleGroundWS::Reset` (`m_reputationCapture`).
pub(crate) const WSG_CAPTURE_REPUTATION: i32 = 35;
pub(crate) const WSG_CAPTURE_REPUTATION_WEEKEND: i32 = 45;
/// Bonus-honor kill-equivalents for a Warsong Gulch win during its Call to Arms weekend. upstream:
/// `BG_WS_WEEKEND_WIN_KILLS` (`m_honorWinKills`); the normal value is `WSG_HONOR_WIN_KILLS`.
pub(crate) const WSG_HONOR_WIN_KILLS_WEEKEND: u32 = 3;
/// Bonus-honor kill-equivalents both teams are paid for completing Warsong Gulch, off and on its
/// Call to Arms weekend. upstream: `BattleGroundWS.h` `BG_WS_NORMAL_MAP_COMPLETE_KILLS` /
/// `BG_WS_WEEKEND_MAP_COMPLETE_KILLS` (`m_honorEndKills`), which upstream sets in `Reset` and never
/// pays — `UPSTREAM_BUGS.md` (Warsong Gulch never pays its map-completion honor).
pub(crate) const WSG_HONOR_MAP_COMPLETE_KILLS: u32 = 2;
pub(crate) const WSG_HONOR_MAP_COMPLETE_KILLS_WEEKEND: u32 = 4;
/// The capture reputation factions: Silverwing Sentinels (Alliance) / Warsong Outriders (Horde).
/// upstream: the `team == ALLIANCE ? 890 : 889` argument to `RewardReputationToTeam`.
pub(crate) const WSG_REP_FACTION_ALLIANCE: u32 = 890;
pub(crate) const WSG_REP_FACTION_HORDE: u32 = 889;
/// Battleground honor is computed at the bracket's top level. upstream: `BattleGround::GetMaxLevel`.
pub(crate) const WSG_HONOR_LEVEL: u32 = 60;
/// How long the finished scoreboard lingers before the players are ported out. upstream:
/// `TIME_TO_AUTOREMOVE` (120000 ms) after `EndBattleGround` (shared by every battleground; also the
/// value sent to the client in the in-progress status packet).
pub(crate) const WSG_END_LINGER: Duration = Duration::from_mins(2);
// Arathi Basin object/trigger data. upstream: `BattleGroundAB.h`.
/// The five neutral node banners; their entry identifies the node (a `GAMEOBJECT_TYPE_GOOBER` the
/// opposing/any faction clicks). upstream: `BG_AB_BANNER_STABLE`/`_BLACKSMITH`/`_FARM`/
/// `_LUMBER_MILL`/`_MINE`.
pub(crate) const GO_AB_BANNER_STABLE: u32 = 180_087;
pub(crate) const GO_AB_BANNER_BLACKSMITH: u32 = 180_088;
pub(crate) const GO_AB_BANNER_FARM: u32 = 180_089;
pub(crate) const GO_AB_BANNER_LUMBER_MILL: u32 = 180_090;
pub(crate) const GO_AB_BANNER_MINE: u32 = 180_091;
/// The team/contested node banners (one pre-placed spawn per node, shown by the event system once a
/// node leaves neutral). upstream: `BG_AB_BANNER_ALLIANCE`/`_CONTESTED_A`/`_HORDE`/`_CONTESTED_H`.
pub(crate) const GO_AB_BANNER_ALLIANCE: u32 = 180_058;
pub(crate) const GO_AB_BANNER_CONTESTED_A: u32 = 180_059;
pub(crate) const GO_AB_BANNER_HORDE: u32 = 180_060;
pub(crate) const GO_AB_BANNER_CONTESTED_H: u32 = 180_061;
/// Battleground honor is computed at the bracket's top level. upstream: `BattleGround::GetMaxLevel`.
pub(crate) const AB_HONOR_LEVEL: u32 = 60;
/// The reputation factions a resource tick rewards: League of Arathor (Alliance) / The Defilers
/// (Horde), +10 per matured tick. upstream: `RewardReputationToTeam(509|510, 10, team)`.
pub(crate) const AB_REP_FACTION_ALLIANCE: u32 = 509;
pub(crate) const AB_REP_FACTION_HORDE: u32 = 510;
pub(crate) const AB_REP_TICK_AMOUNT: i32 = 10;
// Alterac Valley world-state/sound data. upstream: `BattleGroundAV.h`.
/// The Alliance / Horde reinforcement-score world states (the team's remaining reinforcements).
/// upstream: `BG_AV_STATE_SCORE_A` / `BG_AV_STATE_SCORE_H`.
pub(crate) const WS_AV_SCORE_ALLIANCE: u32 = 3127;
pub(crate) const WS_AV_SCORE_HORDE: u32 = 3128;
/// The world states that reveal the Alliance / Horde reinforcement counters on the HUD. upstream:
/// `BG_AV_STATE_SCORE_SHOW_A` / `BG_AV_STATE_SCORE_SHOW_H`.
pub(crate) const WS_AV_SCORE_SHOW_ALLIANCE: u32 = 3134;
pub(crate) const WS_AV_SCORE_SHOW_HORDE: u32 = 3133;
/// The Alliance / Horde generals; slaying one ends the match for the other team. upstream:
/// `BG_AV_NPC_VANNDAR_STORMPIKE` / `BG_AV_NPC_DREKTHAR`.
pub(crate) const AV_NPC_VANNDAR: u32 = 11948;
pub(crate) const AV_NPC_DREKTHAR: u32 = 11946;
/// The Alliance / Horde captains; slaying one costs that team reinforcements. upstream:
/// `BG_AV_NPC_CAPTAIN_STONEHEARTH` / `BG_AV_NPC_CAPTAIN_GALVANGAR`.
pub(crate) const AV_NPC_CAPTAIN_STONEHEARTH: u32 = 11949;
pub(crate) const AV_NPC_CAPTAIN_GALVANGAR: u32 = 11947;
/// The `gameobject_battleground` event ids of the fire/visual objects spawned at a captain's base
/// when he is slain (Stonehearth → `_A`, Galvangar → `_H`). upstream: `BG_AV_NODE_CAPTAIN_DEAD_A` /
/// `_H` (63/64), spawned by `SpawnEvent` in `BattleGroundAV::HandleKillUnit`.
pub(crate) const AV_CAPTAIN_DEAD_A: u8 = 63;
pub(crate) const AV_CAPTAIN_DEAD_H: u8 = 64;
/// The Alterac Valley spawn-event families that are **not** a node. A node's own family is its
/// `AVNodeIds` index (0..14) and its `event2` is [`av_event2`]; everything below sits above that
/// range. `..._GRAVE_DEFENDERS` is `BG_AV_MAX_NODES + node`, whose `event2` is
/// `teamIndex * BG_AV_MAX_GRAVETYPES + graveDefenderType` — the graveyard guards, which are keyed on
/// the owning team *and* on how far that team has carried the armour-scrap quest chain.
/// upstream: `AVEventTypes` + the `BG_AV_MAX_NODES` / `BG_AV_MAX_GRAVETYPES` / `BG_AV_MAX_STATES`
/// strides of `BattleGroundAV::PopulateNode`.
pub(crate) const AV_EVENT_GRAVE_DEFENDERS: u8 = 15;
pub(crate) const AV_EVENT_MAX_GRAVETYPES: u8 = 4;
/// `BG_AV_MINE_BOSSES` / `BG_AV_MINE_EVENT`, each `+ mineId`; `event2` is the owning team index
/// (2 = neutral, which is where both mines start).
pub(crate) const AV_EVENT_MINE_BOSSES: u8 = 46;
pub(crate) const AV_EVENT_MINE: u8 = 50;
/// `BG_AV_CAPTAIN_A` / `_H`, `BG_AV_HERALD`, `BG_AV_BOSS_A` / `_H` — the named NPCs, each its own
/// single-member family whose only event is `0`, active from the start of the match.
pub(crate) const AV_EVENT_CAPTAIN_A: u8 = 48;
pub(crate) const AV_EVENT_CAPTAIN_H: u8 = 49;
pub(crate) const AV_EVENT_HERALD: u8 = 60;
pub(crate) const AV_EVENT_BOSS_A: u8 = 61;
pub(crate) const AV_EVENT_BOSS_H: u8 = 62;
/// `BG_AV_MARSHAL_A_SOUTH + (node - BG_AV_NODES_DUNBALDAR_SOUTH)` — the marshal / warmaster guarding
/// each of the eight towers, despawned when that tower falls. Event `0`, active from the start.
pub(crate) const AV_EVENT_MARSHAL_A_SOUTH: u8 = 52;
/// The first tower's `AVNodeIds` index, the base the marshal family is offset from. upstream:
/// `BG_AV_NODES_DUNBALDAR_SOUTH`.
pub(crate) const AV_FIRST_TOWER_NODE: usize = 7;
/// How many towers Alterac Valley has (four per team), and so how many marshal families there are.
/// upstream: the `BG_AV_NODES_DUNBALDAR_SOUTH..BG_AV_MAX_NODES` loop of `BattleGroundAV::Reset`.
pub(crate) const AV_TOWER_COUNT: u8 = 8;
/// The Warsong Gulch spawn-event family that holds both factions' spirit guides. They are absent
/// during the start-delay warmup and spawn together when the gates open — there is nowhere to
/// resurrect to until the match is live. upstream: `WS_EVENT_SPIRITGUIDES_SPAWN` (2), spawned by
/// `BattleGroundWS::StartingEventOpenDoors`.
pub(crate) const WSG_EVENT_SPIRIT_GUIDES: u8 = 2;
/// The Irondeep (north) mine leaders; slaying one claims the mine for the killer's team. upstream:
/// `BG_AV_NPC_MORLOCH` / `_UMI_THORSON` / `_KEETAR`.
pub(crate) const AV_NPC_IRONDEEP_LEADERS: [u32; 3] = [11657, 13078, 13079];
/// How long after the match is set up the two neutral mine bosses claim their mines out loud (they
/// yell during the start-delay warmup, before the doors open). upstream: `BG_AV_MINE_YELL` (25 s),
/// counted down at the head of `BattleGroundAV::Update` — above its `STATUS_IN_PROGRESS` guard.
pub(crate) const AV_MINE_YELL_DELAY: Duration = Duration::from_secs(25);
/// That one-shot yell, as `(mine boss creature entry, broadcast_text id, the faction that hears
/// it)`. upstream: `SendBcdToTeam(YELL_MORLOCH_MINE, CHAT_MSG_MONSTER_YELL, morloch, ALLIANCE)` and
/// its `YELL_SNIVVLE_MINE` / `HORDE` twin (`BG_AV_NPC_MORLOCH` 11657, `BG_AV_NPC_TASKMASTER_SNIVVLE`
/// 11677).
/// The neutral Alterac Valley herald who calls the end of the match. upstream: `BG_AV_NPC_HERALD`.
pub(crate) const AV_NPC_HERALD: u32 = 14_848;
/// The herald's end-of-match `broadcast_text` lines. upstream: `YELL_FROSTWOLF_DEAD`,
/// `YELL_STORMPIKE_DEAD`, `YELL_ALLIANCE_WINS`, `YELL_HORDE_WINS`.
pub(crate) const AV_YELL_FROSTWOLF_DEAD: u32 = 7_296;
pub(crate) const AV_YELL_STORMPIKE_DEAD: u32 = 7_297;
pub(crate) const AV_YELL_ALLIANCE_WINS: u32 = 7_335;
pub(crate) const AV_YELL_HORDE_WINS: u32 = 7_336;
pub(crate) const AV_MINE_YELLS: [(u32, u32, bg_wsg::Team); 2] = [
    (11657, 10024, bg_wsg::Team::Alliance),
    (11677, 10025, bg_wsg::Team::Horde),
];
/// The Coldtooth (south) mine leaders. upstream: `BG_AV_NPC_TASKMASTER_SNIVVLE` /
/// `_AGGI_RUMBLESTOMP` / `_MASHA_SWIFTCUT`.
pub(crate) const AV_NPC_COLDTOOTH_LEADERS: [u32; 3] = [11677, 13086, 13088];
/// The reputation factions AV rewards: Stormpike Guard (Alliance) / Frostwolf Clan (Horde).
/// upstream: `BG_AV_FACTION_ID_STORMPIKE` / `BG_AV_FACTION_ID_FROSTWOLF`.
pub(crate) const AV_REP_FACTION_STORMPIKE: u32 = 730;
pub(crate) const AV_REP_FACTION_FROSTWOLF: u32 = 729;
/// Reputation awarded for slaying the enemy general / captain, and their Call to Arms weekend
/// values. upstream: `BG_AV_REP_BOSS` / `_HOLIDAY` and `BG_AV_REP_CAPTAIN` / `_HOLIDAY`, chosen in
/// `BattleGroundAV::Reset` (`m_repBoss` / `m_repCaptain`).
pub(crate) const AV_REP_BOSS: i32 = 350;
pub(crate) const AV_REP_BOSS_WEEKEND: i32 = 525;
pub(crate) const AV_REP_CAPTAIN: i32 = 125;
pub(crate) const AV_REP_CAPTAIN_WEEKEND: i32 = 185;
/// Reputation for destroying an enemy tower during the Call to Arms weekend. upstream:
/// `BG_AV_REP_TOWER_HOLIDAY` (`m_repTowerDestruction`); the normal value is `AV_REP_TOWER`.
pub(crate) const AV_REP_TOWER_WEEKEND: i32 = 18;
/// Bonus-honor kill-equivalents paid to **both** teams for completing an Alterac Valley match: none
/// outside the weekend, 4 during it. upstream: `BG_AV_KILL_MAP_COMPLETE` / `_HOLIDAY` →
/// `m_honorMapComplete`, paid by
/// `RewardHonorToTeam(GetBonusHonorFromKill(m_honorMapComplete), ALLIANCE|HORDE)` in
/// `BattleGroundAV::EndBattleGround` (`BattleGroundAV.cpp:413-417`).
///
/// This used to be a raw honor amount here, replicating what the port recorded as a suspected
/// upstream bug (the constants are named `KILL`, yet `m_honorMapComplete` went straight to
/// `RewardHonorToTeam`). Upstream has since confirmed it was a bug and routed it through
/// `GetBonusHonorFromKill` like every other AV award, so the suspicion is retracted and the port
/// follows.
pub(crate) const AV_HONOR_MAP_COMPLETE: u32 = 0;
pub(crate) const AV_HONOR_MAP_COMPLETE_WEEKEND: u32 = 4;
/// Bonus-honor kill-equivalents for slaying the enemy general / captain. upstream: `BG_AV_KILL_BOSS`
/// / `BG_AV_KILL_CAPTAIN`.
pub(crate) const AV_KILL_BOSS: u32 = 4;
pub(crate) const AV_KILL_CAPTAIN: u32 = 3;
/// Cast on the victorious team when a general falls (completes the AV quests). upstream:
/// `BG_AV_SPELL_COMPLETE_AV_QUEST`.
pub(crate) const AV_SPELL_COMPLETE_QUEST: u32 = 23658;
/// Battleground honor is computed at the bracket's top level. upstream: `BattleGround::GetMaxLevel`.
pub(crate) const AV_HONOR_LEVEL: u32 = 60;
/// End-game bonus-honor kill-equivalents per surviving tower / surviving captain. upstream:
/// `BG_AV_KILL_SURVIVING_TOWER` / `BG_AV_KILL_SURVIVING_CAPTAIN`.
pub(crate) const AV_KILL_SURVIVING_TOWER: u32 = 2;
pub(crate) const AV_KILL_SURVIVING_CAPTAIN: u32 = 2;
/// End-game reputation per surviving tower / owned graveyard / owned mine / surviving captain, and
/// their Call to Arms weekend values. upstream: `BG_AV_REP_SURVIVING_TOWER` / `_OWNED_GRAVE` /
/// `_OWNED_MINE` / `_SURVIVING_CAPTAIN` and their `_HOLIDAY` siblings, chosen in
/// `BattleGroundAV::Reset`.
pub(crate) const AV_REP_SURVIVING_TOWER: i32 = 12;
pub(crate) const AV_REP_SURVIVING_TOWER_WEEKEND: i32 = 18;
pub(crate) const AV_REP_OWNED_GRAVE: i32 = 12;
pub(crate) const AV_REP_OWNED_GRAVE_WEEKEND: i32 = 18;
pub(crate) const AV_REP_OWNED_MINE: i32 = 24;
pub(crate) const AV_REP_OWNED_MINE_WEEKEND: i32 = 36;
pub(crate) const AV_REP_SURVIVING_CAPTAIN: i32 = 125;
pub(crate) const AV_REP_SURVIVING_CAPTAIN_WEEKEND: i32 = 175;
/// The mine-ownership HUD world states, `[alliance, horde, neutral]` per mine. Exactly one is shown
/// (`WORLD_STATE_ADD`) at a time — the mine icon on the AV map. upstream: `BattleGroundAV.h`
/// `BG_AV_STATE_{IRONDEEP,COLDTOOTH}_MINE_{A,H,N}` (`avMineWorldStates`).
pub(crate) const AV_MINE_WS_IRONDEEP: [u32; 3] = [1358, 1359, 1360];
pub(crate) const AV_MINE_WS_COLDTOOTH: [u32; 3] = [1355, 1356, 1357];
/// Virtual quest-credit NPCs awarded for AV objectives — a graveyard/tower assault credits the
/// clicker (and group), a mine claim credits the whole owning team. Only players on an AV objective
/// quest advance. upstream: `BG_AV_NPC_PVP_{GRAVEYARD,TOWER,MINE}_CREDIT`.
pub(crate) const AV_NPC_PVP_GRAVEYARD_CREDIT: i32 = 13756;
pub(crate) const AV_NPC_PVP_TOWER_CREDIT: i32 = 13778;
/// The Alliance start graveyard, always linked to the Alliance team. upstream: `AB_GRAVEYARD_ALLIANCE`.
pub(crate) const AB_GRAVEYARD_ALLIANCE: u32 = 898;
/// The Horde start graveyard, always linked to the Horde team. upstream: `AB_GRAVEYARD_HORDE`.
pub(crate) const AB_GRAVEYARD_HORDE: u32 = 899;
/// The Alliance main graveyard, always linked to the Alliance team. upstream: `BG_AV_GRAVE_MAIN_ALLIANCE`.
pub(crate) const AV_GRAVEYARD_MAIN_ALLIANCE: u32 = 611;
/// The Horde main graveyard, always linked to the Horde team. upstream: `BG_AV_GRAVE_MAIN_HORDE`.
pub(crate) const AV_GRAVEYARD_MAIN_HORDE: u32 = 610;
/// The Alliance main graveyard, linked to the Alliance team for the match. upstream:
/// `WS_GRAVEYARD_MAIN_ALLIANCE`.
pub(crate) const WS_GRAVEYARD_MAIN_ALLIANCE: u32 = 771;
/// The Horde main graveyard, linked to the Horde team for the match. upstream: `WS_GRAVEYARD_MAIN_HORDE`.
pub(crate) const WS_GRAVEYARD_MAIN_HORDE: u32 = 772;
/// The Stormpike (Alliance) herald, who announces Alliance assaults/captures/general. upstream:
/// `BG_AV_NPC_STORMPIKE_HERALD`.
pub(crate) const AV_NPC_STORMPIKE_HERALD: u32 = 11997;
/// The Frostwolf (Horde) herald, who announces Horde assaults/captures/general. upstream:
/// `BG_AV_NPC_FROSTWOLF_HERALD`.
pub(crate) const AV_NPC_FROSTWOLF_HERALD: u32 = 11998;

// ---------------------------------------------------------------------------
// Battleground queue-side orchestration free functions relocated verbatim from
// `super` (world.rs).
// ---------------------------------------------------------------------------

/// One entry of the battleground queue, as the population manager's BG-fill reads it. upstream: a
/// `BattleGroundQueue` `GroupQueueInfo` row in `RandomPlayerbotMgr::CheckBgQueue`.
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Copy)]
pub struct BgQueueSnapshotRow {
    /// The battleground `template.id` (the queue type key). upstream: `BattleGroundTypeId`.
    pub bg_type: u32,
    /// The battleground map id, for the manager's arena/map bookkeeping.
    pub map_id: u32,
    /// The level bracket (BG-relative). upstream: `BattleGroundBracketId`.
    pub bracket_id: u8,
    /// `true` Alliance, `false` Horde.
    pub alliance: bool,
    /// The queued player's level.
    pub level: u8,
    /// Whether the queued player is a server-side bot (filler) rather than a real player (whose wait
    /// is what flips a bracket to "needs bots").
    pub is_bot: bool,
}

/// Handles a battleground queue request against the world-scoped queue. upstream:
/// `WorldSession::HandleBattlemasterJoinOpcode` / `HandleLeaveBattlefieldOpcode`.
/// Queues a whole party for a battleground when the leader pressed "join as group". Validates the
/// party the way `Group::CanJoinBattleGroundQueue` does — the party no larger than a team first, then
/// a per-member pass (online, same faction, same level bracket, not already queued) that stops at the
/// first offender — then enqueues each member and replies `SMSG_GROUP_JOINED_BATTLEGROUND(SUCCESS)`
/// to **every** member; a failed check sends the leader the matching reason and queues nobody.
/// `deserters` is the result of querying every online member's owning map task before this atomic
/// registry mutation. upstream:
/// `Group::CanJoinBattleGroundQueue` + `WorldSession::HandleBattlemasterJoinOpcode`'s group branch +
/// `WorldSession::SendBattleGroundJoinError`.
pub(crate) fn join_battleground_as_group(
    bg_queue: &mut bg::BgQueue,
    templates: &HashMap<bg::BattlegroundType, bg::BattlegroundTemplate>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    group: &groups::Group,
    bg_type: bg::BattlegroundType,
    client_instance_id: u32,
    deserters: &HashSet<ObjectGuid>,
) {
    let Some(template) = templates.get(&bg_type) else {
        return;
    };
    // The online members with their (level, faction).
    let members: Vec<(ObjectGuid, u8, bool)> = group
        .members
        .iter()
        .filter_map(|m| {
            let entry = online.get(&m.guid)?;
            let level = u8::try_from(entry.party_stats.level).unwrap_or(0);
            Some((m.guid, level, entry.alliance))
        })
        .collect();
    let leader = group.leader;
    let leader_alliance = online.get(&leader).is_some_and(|entry| entry.alliance);
    let leader_level = members
        .iter()
        .find(|&&(g, _, _)| g == leader)
        .map_or(0, |&(_, lvl, _)| lvl);
    let leader_bracket = bg::bracket_of(leader_level, template.min_level);

    // Validate the party in `Group::CanJoinBattleGroundQueue`'s own order: the size check runs first,
    // against the *whole* roster (offline members included), and only then a per-member pass that
    // returns on the first offender — so a group that is both oversized and short a member is told it
    // is oversized, and a group whose second member is already queued and whose third is the wrong
    // faction is told about the second. (The minimum-count arm is unreachable: the handler passes
    // `MinPlayerCount = 0`.)
    let error = if group.members.len() > template.max_per_team as usize {
        Some(BG_GROUP_TOO_LARGE)
    } else {
        group.members.iter().find_map(|m| {
            let Some((_, level, alliance)) = members.iter().copied().find(|&(g, _, _)| g == m.guid)
            else {
                return Some(BG_GROUP_OFFLINE_MEMBER);
            };
            if alliance != leader_alliance {
                Some(BG_GROUP_MIXED_FACTION)
            } else if bg::bracket_of(level, template.min_level) != leader_bracket {
                Some(BG_GROUP_MIXED_LEVELS)
            } else if bg_queue.is_queued(m.guid, bg_type) {
                Some(BG_GROUP_MEMBER_ALREADY_IN_QUEUE)
            } else if deserters.contains(&m.guid) {
                Some(BG_GROUP_MEMBER_DESERTER)
            } else if !bg_queue.has_free_queue_slot(m.guid) {
                Some(BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS)
            } else {
                None
            }
        })
    };
    if let Some(message) = error {
        // The refusal is a battleground system chat line, not a screen notification. upstream:
        // `SendBattleGroundJoinError` → `BuildChatPacket(CHAT_MSG_BG_SYSTEM_NEUTRAL, …)`.
        let (opcode, body) = chat_wire::ChatSpeaker::from_unit(
            wire::server::chat::CHAT_MSG_BG_SYSTEM_NEUTRAL,
            ObjectGuid::EMPTY,
        )
        .plain(message);
        super::send_to_raw(online, leader, opcode, body);
        return;
    }

    // Eligible: queue every member, prompt their client, and confirm to each of them (upstream sends
    // the SUCCESS packet inside the per-member loop, not once to the leader).
    let map_id = i32::try_from(bg_type.map_id()).unwrap_or(0);
    let joined_at = std::time::Instant::now();
    let average_wait_ms = members.first().map_or(0, |&(_, _, alliance)| {
        bg_queue.average_wait_time(bg_type, leader_bracket, alliance)
    });
    for &(guid, level, alliance) in &members {
        let Some(queue_slot) = bg_queue.add_player(
            bg_type,
            template.min_level,
            bg::BgQueuedPlayer {
                guid,
                alliance,
                level,
                group: Some(leader),
                client_instance_id,
                joined_at,
            },
        ) else {
            return;
        };
        let (opcode, body) = wire::server::bg::battlefield_status(
            queue_slot,
            bg_type.map_id(),
            0,
            wire::server::bg::BattlefieldStatus::Queued {
                average_wait_ms,
                elapsed_ms: 0,
            },
        );
        send_raw_to(online, guid, opcode, body);
        // SUCCESS carries the battleground's MAP ID, not the `0` status. upstream:
        // BuildGroupJoinedBattlegroundPacket's `BG_GROUP_JOIN_STATUS_SUCCESS` arm.
        let (opcode, body) = wire::server::bg::group_joined_battleground(map_id);
        send_raw_to(online, guid, opcode, body);
    }
}

/// The seven `Group::CanJoinBattleGroundQueue` refusals, verbatim from their `mangos_string` rows
/// (720 / 727 / 728 / 729 / 730 / 731 / 732). upstream: `LANG_BG_GROUP_*`, ids from
/// `Language.h:735-747`.
const BG_GROUP_TOO_LARGE: &str =
    "Your group is too large for this battleground. Please regroup to join.";
/// See [`BG_GROUP_TOO_LARGE`].
const BG_GROUP_OFFLINE_MEMBER: &str =
    "Your group has an offline member. Please remove him before joining.";
/// See [`BG_GROUP_TOO_LARGE`].
const BG_GROUP_MIXED_FACTION: &str =
    "Your group has players from the opposing faction. You can't join the battleground as a group.";
/// See [`BG_GROUP_TOO_LARGE`]. Row 729 misspells "brackets"; the `\u{65}` is only there so the
/// repo's spellchecker does not see the token — the string compiles to the row byte-for-byte, and
/// correcting it would put a line on the wire that matches no row.
const BG_GROUP_MIXED_LEVELS: &str =
    "Your group has players from different battleground brak\u{65}ts. You can't join as group.";
/// See [`BG_GROUP_TOO_LARGE`].
const BG_GROUP_MEMBER_ALREADY_IN_QUEUE: &str = "Someone in your party is already in this battleground queue. (S)he must leave it before joining as group.";
/// `LANG_BG_GROUP_MEMBER_DESERTER` (731).
const BG_GROUP_MEMBER_DESERTER: &str =
    "Someone in your party is Deserter. You can't join as group.";
/// `LANG_BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS` (732).
const BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS: &str =
    "Someone in your party is already in three battleground queues. You cannot join as group.";

/// Re-sends `player`'s battleground status for each slot they hold: in progress if they are on a
/// battleground map, otherwise their queued / invited status per type. upstream:
/// `WorldSession::HandleBattlefieldStatusOpcode`.
pub(crate) fn poll_battleground_status(
    bg_queue: &bg::BgQueue,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    pending: &[bg::BgMatch],
    free_slots: &HashMap<u32, bg::RunningBattleground>,
    lingering: &HashMap<u32, (bg::RunningBattleground, std::time::Instant)>,
    player: ObjectGuid,
) {
    if let Some(entry) = online.get(&player)
        && let Some(bg_type) = bg::BattlegroundType::from_map_id(entry.map_id)
    {
        // A running match has no end time yet (`GetEndTime() == 0`); a decided one counts its
        // `TIME_TO_AUTOREMOVE` linger down. upstream: BattleGroundHandler.cpp:551 sends
        // `bg->GetEndTime()` / `bg->GetStartTime()`; BattleGround.cpp:755 + :433-436.
        let (running, auto_leave) = match free_slots.get(&entry.instance_id) {
            Some(running) => (Some(running), std::time::Duration::ZERO),
            None => lingering.get(&entry.instance_id).map_or(
                (None, std::time::Duration::ZERO),
                |(running, ended_at)| {
                    (
                        Some(running),
                        bg::TIME_TO_AUTOREMOVE.saturating_sub(ended_at.elapsed()),
                    )
                },
            ),
        };
        let (opcode, body) = wire::server::bg::battlefield_status(
            bg_queue.queue_slot(player, bg_type).unwrap_or(0),
            bg_type.map_id(),
            running.map_or(0, |match_| match_.client_instance_id),
            wire::server::bg::BattlefieldStatus::InProgress {
                auto_leave_ms: u32::try_from(auto_leave.as_millis()).unwrap_or(u32::MAX),
                since_start_ms: running.map_or(0, |match_| {
                    u32::try_from(match_.formed_at.elapsed().as_millis()).unwrap_or(u32::MAX)
                }),
            },
        );
        send_raw_to(online, player, opcode, body);
    }
    for bg_type in [
        bg::BattlegroundType::AlteracValley,
        bg::BattlegroundType::WarsongGulch,
        bg::BattlegroundType::ArathiBasin,
    ] {
        let invitation = pending.iter().find(|m| {
            m.bg_type == bg_type && (m.alliance.contains(&player) || m.horde.contains(&player))
        });
        let status = if let Some(invitation) = invitation {
            // The prompt counts down in MILLISECONDS on the wire, so the seconds this port tracks
            // the invitation in are scaled here. upstream:
            // classic/src/game/BattleGround/BattleGroundHandler.cpp:573-575 —
            // `uint32 remainingTime = WorldTimer::getMSTimeDiff(getMSTime(), removeInviteTime);`
            // passed straight in as `time1`.
            Some(wire::server::bg::BattlefieldStatus::Invited {
                remove_from_queue_ms: invitation
                    .invited_at
                    .map_or(INVITE_WAIT_SECS, |at| {
                        INVITE_WAIT_SECS.saturating_sub(
                            u32::try_from(at.elapsed().as_secs()).unwrap_or(INVITE_WAIT_SECS),
                        )
                    })
                    .saturating_mul(1000),
            })
        } else if let Some((average_wait_ms, elapsed_ms)) =
            bg_queue.queued_status(player, bg_type, std::time::Instant::now())
        {
            Some(wire::server::bg::BattlefieldStatus::Queued {
                average_wait_ms,
                elapsed_ms,
            })
        } else {
            None
        };
        if let Some(status) = status {
            let (opcode, body) = wire::server::bg::battlefield_status(
                bg_queue.queue_slot(player, bg_type).unwrap_or(0),
                bg_type.map_id(),
                invitation.map_or(0, |match_| match_.client_instance_id),
                status,
            );
            send_raw_to(online, player, opcode, body);
        }
    }
}

/// Queries every online party member's owning map for the Deserter aura. The registry snapshots and
/// clones all map handles before the first await, so no registry/map-state borrow crosses an await;
/// each map remains the sole owner of its aura state.
/// upstream: classic/src/game/Groups/Group.cpp `Group::CanJoinBattleGroundQueue`'s per-member
/// `member->CanJoinToBattleground()` check.
async fn battleground_group_deserters(
    group: &groups::Group,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
) -> HashSet<ObjectGuid> {
    let checks: Vec<(ObjectGuid, MapHandle)> = group
        .members
        .iter()
        .filter_map(|member| {
            let entry = online.get(&member.guid)?;
            maps.get(&(entry.map_id, entry.instance_id))
                .cloned()
                .map(|map| (member.guid, map))
        })
        .collect();
    let mut deserters = HashSet::new();
    for (member, map) in checks {
        if map.battleground_deserter(member).await {
            deserters.insert(member);
        }
    }
    deserters
}

#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the world-registry dispatch threads its distinct queue/template/online/map/group state"
)]
pub(crate) async fn handle_battleground_request(
    bg_queue: &mut bg::BgQueue,
    pending: &mut Vec<bg::BgMatch>,
    templates: &HashMap<bg::BattlegroundType, bg::BattlegroundTemplate>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    free_slots: &HashMap<u32, bg::RunningBattleground>,
    lingering: &HashMap<u32, (bg::RunningBattleground, std::time::Instant)>,
    group_registry: &groups::GroupRegistry,
    player: ObjectGuid,
    request: bg::BgRequest,
) {
    match request {
        bg::BgRequest::Join {
            bg_type,
            as_group,
            client_instance_id,
        } => {
            let (Some(entry), Some(template)) = (online.get(&player), templates.get(&bg_type))
            else {
                return;
            };
            let level = u8::try_from(entry.party_stats.level).unwrap_or(0);
            let alliance = entry.alliance;
            let bracket = bg::bracket_of(level, template.min_level);
            if level < template.min_level
                || level > template.max_level
                || client_instance_id != 0
                    && !free_slots.values().any(|running| {
                        running.bg_type == bg_type
                            && running.bracket == bracket
                            && running.client_instance_id == client_instance_id
                    })
            {
                return;
            }
            // "Join as group": the party leader queues every eligible member together. Falls back to
            // a solo join when the player is not a group leader. upstream:
            // `HandleBattlemasterJoinOpcode`'s `joinAsGroup` branch + `Group::CanJoinBattleGroundQueue`.
            if as_group
                && let Some(group) = group_registry.group_of(player)
                && group.leader == player
            {
                // Clone the world-owned roster before asking map actors; no GroupRegistry borrow is
                // retained while replies are awaited.
                let group = group.clone();
                let deserters = battleground_group_deserters(&group, online, maps).await;
                join_battleground_as_group(
                    bg_queue,
                    templates,
                    online,
                    &group,
                    bg_type,
                    client_instance_id,
                    &deserters,
                );
                return;
            }
            // Level gate + no double-queue. upstream: the level-range / already-queued checks in
            // HandleBattlemasterJoinOpcode.
            if bg_queue.is_queued(player, bg_type) {
                return;
            }
            let average_wait_ms = bg_queue.average_wait_time(bg_type, bracket, alliance);
            let Some(queue_slot) = bg_queue.add_player(
                bg_type,
                template.min_level,
                bg::BgQueuedPlayer {
                    guid: player,
                    alliance,
                    level,
                    group: None,
                    client_instance_id,
                    joined_at: std::time::Instant::now(),
                },
            ) else {
                return;
            };
            let (opcode, body) = wire::server::bg::battlefield_status(
                queue_slot,
                bg_type.map_id(),
                0,
                wire::server::bg::BattlefieldStatus::Queued {
                    average_wait_ms,
                    elapsed_ms: 0,
                },
            );
            send_raw_to(online, player, opcode, body);
        }
        bg::BgRequest::Leave => {
            // Drop from the queue and from any pending (invited) match; clear the client's slot.
            bg_queue.remove_player(player);
            for bg_match in pending.iter_mut() {
                bg_match.alliance.retain(|&g| g != player);
                bg_match.horde.retain(|&g| g != player);
            }
            pending.retain(|m| !m.alliance.is_empty() || !m.horde.is_empty());
        }
        bg::BgRequest::StatusPoll => {
            poll_battleground_status(bg_queue, online, pending, free_slots, lingering, player);
        }
        bg::BgRequest::List {
            bg_type,
            battlemaster_guid,
            battlemaster_hello,
        } => {
            let (Some(entry), Some(template)) = (online.get(&player), templates.get(&bg_type))
            else {
                return;
            };
            let level = u8::try_from(entry.party_stats.level).unwrap_or(0);
            // A battlemaster turns away a player outside the battleground's level range — "temp,
            // must be gossip message" — rather than offering a list they cannot join.
            // upstream: `HandleBattlemasterHelloOpcode`'s `!GetBGAccessByLevel(bgTypeId)` →
            // `SendNotification(LANG_YOUR_BG_LEVEL_REQ_ERROR)`.
            if battlemaster_hello && (level < template.min_level || level > template.max_level) {
                let (opcode, body) = chat::notification(BG_LEVEL_REQ_NOTICE);
                send_raw_to(online, player, opcode, body);
                return;
            }
            let bracket = bg::bracket_of(level, template.min_level);
            let mut ids: Vec<u32> = free_slots
                .values()
                .filter(|running| running.bg_type == bg_type && running.bracket == bracket)
                .map(|running| running.client_instance_id)
                .collect();
            ids.sort_unstable();
            let (opcode, body) =
                wire::server::bg::battlefield_list(battlemaster_guid, bg_type.map_id(), &ids);
            send_raw_to(online, player, opcode, body);
        }
        bg::BgRequest::Port { bg_type, accept } => {
            handle_battleground_port(
                bg_queue, pending, templates, online, maps, free_slots, player, bg_type, accept,
            );
        }
    }
}

/// `CMSG_BATTLEFIELD_PORT`: the invited player either enters the battleground (`accept`) or drops
/// the invitation. upstream: the `action == 1` / `action == 0` arms of
/// `WorldSession::HandleBattlefieldPortOpcode`.
#[expect(
    clippy::too_many_arguments,
    reason = "the world-registry dispatch threads its distinct pending/template/online/map state"
)]
fn handle_battleground_port(
    bg_queue: &mut bg::BgQueue,
    pending: &mut Vec<bg::BgMatch>,
    templates: &HashMap<bg::BattlegroundType, bg::BattlegroundTemplate>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    free_slots: &HashMap<u32, bg::RunningBattleground>,
    player: ObjectGuid,
    bg_type: bg::BattlegroundType,
    accept: bool,
) {
    let Some(template) = templates.get(&bg_type) else {
        return;
    };
    let Some(idx) = pending.iter().position(|m| {
        m.bg_type == bg_type && (m.alliance.contains(&player) || m.horde.contains(&player))
    }) else {
        // Not invited yet: a decline is "Leave Queue" (the minimap battlefield menu sends it for a
        // queued slot too). upstream: `HandleBattleFieldPortOpcode`'s `case 0: // leave queue`,
        // which runs for any queued player — only `action == 1` needs the invitation.
        if !accept && let Some(queue_slot) = bg_queue.queue_slot(player, bg_type) {
            bg_queue.remove_player_from(player, bg_type);
            let (opcode, body) = wire::server::bg::battlefield_status_cleared(queue_slot);
            send_raw_to(online, player, opcode, body);
        }
        return;
    };
    // The battleground the invitation named must still be taking players. It stops being so at
    // `EndBattleGround`, and an invitation sent moments before that can still be answered after —
    // porting in then would strand the player alone on a decided map whose one-shot port-out sweep
    // has already run. Upstream looks the battleground up in the free-slot queue at this exact
    // point; where it asserts, this refuses (MAPPING.md: Result, not asserts), which lands the
    // player on the decline path — queue slot cleared, nothing else lost. upstream:
    // `HandleBattlefieldPortOpcode`'s `GetFreeSlotInstance(bgTypeId, isInvitedToBgInstanceGuid)`.
    let still_running = pending
        .get(idx)
        .is_some_and(|m| free_slots.contains_key(&m.instance_id));
    let queue_slot = bg_queue.queue_slot(player, bg_type).unwrap_or(0);
    if accept && still_running {
        // Port the player into the match's shared instance at their faction's start spawn.
        let Some(bg_match) = pending.get(idx) else {
            return;
        };
        let alliance = bg_match.alliance.contains(&player);
        let (map, x, y, z, orientation) = template.start_loc(alliance);
        let dest = Position {
            map,
            zone: 0,
            x,
            y,
            z,
            orientation,
        };
        let instance_id = bg_match.instance_id;
        // The queue slot flips to "in the match" the moment the port is accepted, carrying how long
        // the battleground has already been running — the client shows the elapsed time immediately,
        // through the loading screen, rather than only once the arrival completes. The match's age
        // since it was formed is this port's `GetStartTime()` (upstream accumulates `m_startTime`
        // from the battleground object's creation, which is the pop). upstream:
        // `HandleBattlefieldPortOpcode`'s `STATUS_IN_PROGRESS` packet, sent with
        // `bg->GetStartTime()` before `SendToBattleGround`.
        let started_ms = u32::try_from(
            std::time::Instant::now()
                .saturating_duration_since(bg_match.formed_at)
                .as_millis(),
        )
        .unwrap_or(u32::MAX);
        let (opcode, body) = wire::server::bg::battlefield_status(
            queue_slot,
            bg_type.map_id(),
            bg_match.client_instance_id,
            wire::server::bg::BattlefieldStatus::InProgress {
                auto_leave_ms: 0,
                since_start_ms: started_ms,
            },
        );
        send_raw_to(online, player, opcode, body);
        if let Some(entry) = online.get(&player)
            && let Some(handle) = maps.get(&(entry.map_id, entry.instance_id))
        {
            handle.enter_battleground(
                player,
                dest,
                instance_id,
                queue_slot,
                bg_match.client_instance_id,
                bg_match.formed_at,
            );
        }
        // Accepted: they've ported, so drop them from the pending roster (only un-answered
        // invitees remain, which the invite-timeout sweep can then expire).
        if let Some(bg_match) = pending.get_mut(idx) {
            bg_match.alliance.retain(|&g| g != player);
            bg_match.horde.retain(|&g| g != player);
        }
        pending.retain(|m| !m.alliance.is_empty() || !m.horde.is_empty());
    } else {
        // Decline: drop from the match and clear the client's slot.
        if let Some(bg_match) = pending.get_mut(idx) {
            bg_match.alliance.retain(|&g| g != player);
            bg_match.horde.retain(|&g| g != player);
        }
        pending.retain(|m| !m.alliance.is_empty() || !m.horde.is_empty());
        bg_queue.remove_player_from(player, bg_type);
        let (opcode, body) = wire::server::bg::battlefield_status_cleared(queue_slot);
        send_raw_to(online, player, opcode, body);
    }
}

/// Times out battleground invitations no one accepted within [`INVITE_WAIT_SECS`]: the un-answered
/// invitees are cleared from their client slot and their pending match is dropped (a player who
/// accepted has already been removed from the roster). upstream: the `BgQueueRemoveEvent` that fires
/// at `INVITE_ACCEPT_WAIT_TIME`.
pub(crate) fn expire_battleground_invites(
    bg_queue: &mut bg::BgQueue,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    pending: &mut Vec<bg::BgMatch>,
) {
    let now = std::time::Instant::now();
    let timeout = Duration::from_secs(u64::from(INVITE_WAIT_SECS));
    let remind = Duration::from_secs(u64::from(INVITE_REMIND_SECS));
    pending.retain_mut(|bg_match| {
        let elapsed = bg_match
            .invited_at
            .map(|at| now.saturating_duration_since(at));
        // Re-send the invite once at the reminder mark, showing the time left to accept (the accept
        // window minus the reminder offset). upstream: the BgQueueInviteEvent at INVITATION_REMIND_TIME
        // re-sending STATUS_WAIT_JOIN with `INVITE_ACCEPT_WAIT_TIME - INVITATION_REMIND_TIME`.
        if !bg_match.reminded && elapsed.is_some_and(|since| since >= remind && since < timeout) {
            bg_match.reminded = true;
            for &guid in bg_match.alliance.iter().chain(&bg_match.horde) {
                let (opcode, body) = wire::server::bg::battlefield_status(
                    bg_queue.queue_slot(guid, bg_match.bg_type).unwrap_or(0),
                    bg_match.bg_type.map_id(),
                    bg_match.client_instance_id,
                    wire::server::bg::BattlefieldStatus::Invited {
                        remove_from_queue_ms: (INVITE_WAIT_SECS - INVITE_REMIND_SECS) * 1000,
                    },
                );
                send_raw_to(online, guid, opcode, body);
            }
        }
        let expired = elapsed.is_some_and(|since| since >= timeout);
        if !expired {
            return true;
        }
        for &guid in bg_match.alliance.iter().chain(&bg_match.horde) {
            let queue_slot = bg_queue.queue_slot(guid, bg_match.bg_type).unwrap_or(0);
            let (opcode, body) = wire::server::bg::battlefield_status_cleared(queue_slot);
            send_raw_to(online, guid, opcode, body);
            bg_queue.remove_player_from(guid, bg_match.bg_type);
        }
        // The record is the invitation and nothing else — whether the battleground it named is
        // still taking players is the free-slot queue's business, which outlives every invite timer.
        // upstream: `BgQueueRemoveEvent::Execute` removes the *group's* queue entry; the
        // battleground's `BgFreeSlotQueue` membership is untouched by it.
        false
    });
}

/// Whether an online character stands inside a battleground that has NOT ended: on a battleground
/// map, in an instance the free-slot queue still lists. A decided match has already left that queue
/// (`EndBattleGround`'s `RemovedFromBgFreeSlotQueue(true)`), and so has one whose map unloaded, so
/// both answer `false` — which is what bounds every wait keyed off this predicate.
///
/// upstream: classic/src/game/Entities/Player.h `Player::InBattleGround`
pub(crate) fn in_running_battleground(
    map_id: u32,
    instance_id: u32,
    free_slots: &HashMap<u32, bg::RunningBattleground>,
) -> bool {
    free_slots
        .get(&instance_id)
        .is_some_and(|running| running.bg_type.map_id() == map_id)
}

/// The offline hold a departing character earns, or `None` when they were not inside a running
/// battleground. Logging out of a match that is still being fought does NOT free the slot: the
/// participant stays on its roster for [`bg::MAX_OFFLINE_TIME`] so a reconnect rejoins the same
/// match, and only then are they removed and flagged `AT_LOGIN_ADD_BG_DESERTER`.
///
/// A server-side bot is NOT exempt: upstream makes no bot/real-player distinction here, and the
/// port's bots track the playerbot manager as their own upstream, so the exemption belongs on the
/// manager's logout path (`step_bot_lifecycle`'s battleground guard) — which is where it now lives.
/// With that guard in front, a bot inside a running battleground never reaches this on the
/// population-drain path; one that leaves by any other route (disconnect, `.bot remove`, shutdown)
/// is held and flagged exactly as a player is.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EventPlayerLoggedOut`
/// (`m_offlineQueue.push_back` + `offlineRemoveTime = GetGameTime() + MAX_OFFLINE_TIME`; it calls
/// `RemovePlayer`, never `RemovePlayerAtLeave`, so the roster entry survives)
pub(crate) fn offline_hold_on_logout(
    entry: &OnlinePlayer,
    free_slots: &HashMap<u32, bg::RunningBattleground>,
    now: std::time::Instant,
) -> Option<bg::BgOfflinePlayer> {
    if !in_running_battleground(entry.map_id, entry.instance_id, free_slots) {
        return None;
    }
    Some(bg::BgOfflinePlayer {
        map_id: entry.map_id,
        instance_id: entry.instance_id,
        alliance: entry.alliance,
        remove_at: now + bg::MAX_OFFLINE_TIME,
        roster_until: None,
    })
}

/// Whether a logging-out participant runs the battleground's per-mode removal cleanup — for Warsong
/// Gulch, a carrier releasing its flag back to base.
///
/// Only a match that is actually being fought does. Upstream's `EventPlayerLoggedOut` always queues
/// the offline hold, but wraps the `RemovePlayer` call in `if (GetStatus() == STATUS_IN_PROGRESS)`,
/// so a logout during the start-delay countdown (`STATUS_WAIT_JOIN`) or while the decided match
/// lingers on the scoreboard (`STATUS_WAIT_LEAVE`) leaves the participant in place. In neither of
/// those phases can a flag be held anyway — the warmup shuts objectives off and the match is over —
/// so upstream's restriction and ours agree on the observable outcome as well as the shape.
///
/// `warmup` is `Some` exactly for `STATUS_WAIT_JOIN` and `ended` is set exactly for
/// `STATUS_WAIT_LEAVE`; neither is `STATUS_IN_PROGRESS`.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EventPlayerLoggedOut`
pub(crate) fn logout_runs_removal(shared: &BgShared) -> bool {
    shared.in_progress()
}

/// Invites more queued players into the battlegrounds that are already running but not yet full —
/// the free-slot pass. A battleground's free slots per team are its maximum less the players of that
/// team already on its instance and those still holding an un-answered invitation to it, exactly
/// upstream's `maxPlayersPerTeam - GetInvitedCount(team)` (which counts an invitee from the moment
/// the invitation is sent and drops them again when they leave). Each side is filled independently:
/// with the default `Battleground.InvitationType` of 0 upstream does no cross-team balancing here.
///
/// It walks `free_slots` — the battlegrounds that exist and have not ended — so a player who leaves
/// mid-match is replaced for the battleground's whole run, not just while it is filling. A
/// battleground drops out of that map at `EndBattleGround` (the map task tells the registry) or when
/// its map task unloads, which is the pair of `RemovedFromBgFreeSlotQueue(true)` calls upstream
/// makes from `EndBattleGround` and `~BattleGround`.
///
/// A participant who logged out mid-match is NOT a free slot: they stay on the battleground's roster
/// for [`bg::MAX_OFFLINE_TIME`] so a reconnect rejoins the same match, and `bg_offline` counts them
/// against their side exactly as upstream's `m_players` entry does (`EventPlayerLoggedOut` calls
/// `RemovePlayer`, never `RemovePlayerAtLeave`, so `UpdatePlayersCountByTeam` is not run and the
/// slot is not released).
///
/// upstream: the `BgFreeSlotQueue` walk at the head of `BattleGroundQueueItem::Update` →
/// `FillPlayersToBg` → `InviteGroupToBg`.
fn top_up_running_battlegrounds(
    bg_queue: &mut bg::BgQueue,
    templates: &HashMap<bg::BattlegroundType, bg::BattlegroundTemplate>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    pending: &mut Vec<bg::BgMatch>,
    free_slots: &HashMap<u32, bg::RunningBattleground>,
    bg_offline: &HashMap<ObjectGuid, bg::BgOfflinePlayer>,
) {
    let now = std::time::Instant::now();
    for (&instance_id, running) in free_slots {
        let Some(template) = templates.get(&running.bg_type) else {
            continue;
        };
        // Everyone still holding an un-answered invitation to this battleground counts against its
        // free slots, exactly as upstream's `GetInvitedCount` does.
        let (mut invited_a, mut invited_h) = (0_usize, 0_usize);
        for bg_match in pending.iter().filter(|m| m.instance_id == instance_id) {
            invited_a += bg_match.alliance.len();
            invited_h += bg_match.horde.len();
        }
        let max = template.max_per_team as usize;
        let (mut on_map_a, mut on_map_h) = (0_usize, 0_usize);
        for entry in online.values() {
            if entry.map_id == running.bg_type.map_id() && entry.instance_id == instance_id {
                if entry.alliance {
                    on_map_a += 1;
                } else {
                    on_map_h += 1;
                }
            }
        }
        // Slots held for participants who are logged out but still on the roster.
        let (mut held_a, mut held_h) = (0_usize, 0_usize);
        for hold in bg_offline.values() {
            if hold.instance_id == instance_id {
                if hold.alliance {
                    held_a += 1;
                } else {
                    held_h += 1;
                }
            }
        }
        let free_alliance = max.saturating_sub(on_map_a + invited_a + held_a);
        let free_horde = max.saturating_sub(on_map_h + invited_h + held_h);
        if free_alliance == 0 && free_horde == 0 {
            continue;
        }
        let (alliance, horde) = bg_queue.fill_players_to_bg(
            running.bg_type,
            running.bracket,
            free_alliance,
            free_horde,
            running.client_instance_id,
        );
        if alliance.is_empty() && horde.is_empty() {
            continue;
        }
        for &guid in alliance.iter().chain(&horde) {
            let (opcode, body) = wire::server::bg::battlefield_status(
                bg_queue.queue_slot(guid, running.bg_type).unwrap_or(0),
                running.bg_type.map_id(),
                running.client_instance_id,
                wire::server::bg::BattlefieldStatus::Invited {
                    remove_from_queue_ms: INVITE_WAIT_SECS * 1000,
                },
            );
            send_raw_to(online, guid, opcode, body);
        }
        // The top-up rides its own invitation timer but reports the battleground's own age, so an
        // accepting late arrival sees the elapsed match time the players already inside see.
        pending.push(bg::BgMatch {
            bg_type: running.bg_type,
            bracket: running.bracket,
            instance_id,
            client_instance_id: running.client_instance_id,
            alliance,
            horde,
            invited_at: Some(now),
            reminded: false,
            formed_at: running.formed_at,
        });
    }
}

/// Pops every filled bracket and invites its players (the `STATUS_WAIT_JOIN` prompt), holding the
/// rosters for the port slice. upstream: `BattleGroundQueue::Update`'s invite path.
#[expect(
    clippy::too_many_arguments,
    reason = "the world-registry invite step threads its distinct queue/template/online/instance/\
              pending/client-id/free-slot/offline-hold state"
)]
pub(crate) fn form_and_invite_battlegrounds(
    bg_queue: &mut bg::BgQueue,
    templates: &HashMap<bg::BattlegroundType, bg::BattlegroundTemplate>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    instances: &mut InstanceManager,
    pending: &mut Vec<bg::BgMatch>,
    client_ids: &mut HashMap<(bg::BattlegroundType, u8), BTreeSet<u32>>,
    client_instances: &mut HashMap<u32, (bg::BattlegroundType, u8, u32)>,
    free_slots: &mut HashMap<u32, bg::RunningBattleground>,
    bg_offline: &HashMap<ObjectGuid, bg::BgOfflinePlayer>,
    testing: bool,
) {
    // A battleground that already exists but is not full keeps drawing from its bracket's queue,
    // before any brand-new match is formed. upstream: `BattleGroundQueueItem::Update` walks
    // `BgFreeSlotQueue` first and only then considers creating a battleground.
    //
    // The top-up reads no minimum at all (upstream's `FillPlayersToBg` fills each side up to its
    // free slots and stops), so `.debug bg` has nothing to relax there — `testing` reaches only the
    // pop below.
    top_up_running_battlegrounds(bg_queue, templates, online, pending, free_slots, bg_offline);
    for mut bg_match in bg_queue.form_matches(templates, testing) {
        // Allocate the one private instance the whole match shares (every accepting player ports
        // into it). upstream: `BattleGroundMgr::CreateNewBattleGround` allocates the instance once.
        bg_match.instance_id = instances.allocate();
        bg_match.invited_at = Some(std::time::Instant::now());
        // The low per-(type, bracket) client-visible number (1, 2, …), distinct from the server id.
        let used = client_ids
            .entry((bg_match.bg_type, bg_match.bracket))
            .or_default();
        bg_match.client_instance_id = (1..=u32::MAX).find(|id| !used.contains(id)).unwrap_or(1);
        used.insert(bg_match.client_instance_id);
        client_instances.insert(
            bg_match.instance_id,
            (
                bg_match.bg_type,
                bg_match.bracket,
                bg_match.client_instance_id,
            ),
        );
        for &guid in bg_match.alliance.iter().chain(&bg_match.horde) {
            let (opcode, body) = wire::server::bg::battlefield_status(
                bg_queue.queue_slot(guid, bg_match.bg_type).unwrap_or(0),
                bg_match.bg_type.map_id(),
                bg_match.client_instance_id,
                wire::server::bg::BattlefieldStatus::Invited {
                    remove_from_queue_ms: INVITE_WAIT_SECS * 1000,
                },
            );
            send_raw_to(online, guid, opcode, body);
        }
        // The new battleground joins the free-slot queue the moment it is created, and keeps
        // drawing from its bracket until it ends. upstream: `BattleGround::AddToBgFreeSlotQueue`,
        // called out of `BattleGroundMgr::CreateNewBattleGround`.
        free_slots.insert(
            bg_match.instance_id,
            bg::RunningBattleground {
                bg_type: bg_match.bg_type,
                bracket: bg_match.bracket,
                client_instance_id: bg_match.client_instance_id,
                formed_at: bg_match.formed_at,
            },
        );
        pending.push(bg_match);
    }
}

#[cfg(test)]
mod tests {
    use super::av_creature_yell_to_team;
    use super::{
        AV_HONOR_LEVEL, AV_HONOR_MAP_COMPLETE, AV_HONOR_MAP_COMPLETE_WEEKEND, AV_MINE_YELL_DELAY,
        AV_MINE_YELLS, AV_REP_BOSS, AV_REP_BOSS_WEEKEND, AV_REP_CAPTAIN, AV_REP_CAPTAIN_WEEKEND,
        AV_REP_OWNED_GRAVE, AV_REP_OWNED_GRAVE_WEEKEND, AV_REP_OWNED_MINE,
        AV_REP_OWNED_MINE_WEEKEND, AV_REP_SURVIVING_CAPTAIN, AV_REP_SURVIVING_CAPTAIN_WEEKEND,
        AV_REP_SURVIVING_TOWER, AV_REP_SURVIVING_TOWER_WEEKEND, AV_REP_TOWER, AV_REP_TOWER_WEEKEND,
        BG_DOOR_ENTRIES, BgMode, BgShared, BgStartPhase, BgState, BgWsg, HOLIDAY_CALL_TO_ARMS_AB,
        HOLIDAY_CALL_TO_ARMS_AV, HOLIDAY_CALL_TO_ARMS_WS, MapState, SOUND_BG_START,
        SPELL_BATTLEGROUND_DESERTER, WS_WSG_FLAG_ALLIANCE, WS_WSG_FLAG_HORDE,
        WSG_FLAG_ICON_INVISIBLE, WSG_FLAG_ICON_VISIBLE, WSG_FLAGS_PLACED_MESSAGE, WSG_HONOR_LEVEL,
        WSG_SOUND_FLAGS_RESPAWNED, av_map_complete_honor, av_rep_boss, av_rep_captain,
        av_rep_owned_grave, av_rep_owned_mine, av_rep_surviving_captain, av_rep_surviving_tower,
        av_rep_tower, battleground_group_deserters, bg_start_max_dist, bg_start_message,
        bg_team_start_loc, bg_weekend_holiday, deserter_blocks_battleground_join, honor,
        logout_runs_removal, offline_hold_on_logout, top_up_running_battlegrounds,
        wsg_capture_reputation, wsg_win_kills,
    };
    use crate::world::harness::TestMap;
    use crate::world::{MapCommand, MapTickStats};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use shared::ObjectGuid;

    use crate::{bg, bg_ab, bg_av, bg_wsg};

    use super::BG_WARMUP;

    /// A 3-a-side Warsong Gulch, so a top-up has room to fill.
    fn wsg_template() -> HashMap<bg::BattlegroundType, bg::BattlegroundTemplate> {
        HashMap::from([(
            bg::BattlegroundType::WarsongGulch,
            bg::BattlegroundTemplate {
                min_per_team: 2,
                max_per_team: 3,
                min_level: 10,
                max_level: 60,
                alliance_start: (489, 0.0, 0.0, 0.0, 0.0),
                horde_start: (489, 0.0, 0.0, 0.0, 0.0),
                player_skin_ref_loot_id: 0,
            },
        )])
    }

    /// One queued player per side, both in Warsong Gulch's lowest bracket.
    fn one_waiting_pair() -> bg::BgQueue {
        let mut queue = bg::BgQueue::new();
        for (counter, alliance) in [(1_u32, true), (2, false)] {
            queue.add_player(
                bg::BattlegroundType::WarsongGulch,
                10,
                bg::BgQueuedPlayer {
                    guid: ObjectGuid::from_high_counter(shared::HighGuid::Player, counter),
                    alliance,
                    level: 19,
                    group: None,
                    client_instance_id: 0,
                    joined_at: std::time::Instant::now(),
                },
            );
        }
        queue
    }

    /// A Warsong Gulch that has been running for `age`, listed in the free-slot queue.
    fn running_wsg(age: Duration) -> HashMap<u32, bg::RunningBattleground> {
        HashMap::from([(
            77,
            bg::RunningBattleground {
                bg_type: bg::BattlegroundType::WarsongGulch,
                bracket: 0,
                client_instance_id: 1,
                formed_at: Instant::now()
                    .checked_sub(age)
                    .expect("the process has been up longer than the test's synthetic match age"),
            },
        )])
    }

    /// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
    /// `BattleGroundQueueItem::Update` (`GetStatus() > STATUS_WAIT_QUEUE &&
    /// GetStatus() < STATUS_WAIT_LEAVE`)
    #[test]
    fn a_running_battleground_is_still_topped_up_long_after_its_warmup() {
        // Arrange: a match ten minutes in — five times its start-delay warmup — that lost a player
        // on each side, and two more waiting in its bracket.
        let mut queue = one_waiting_pair();
        let mut pending: Vec<bg::BgMatch> = Vec::new();
        let free_slots = running_wsg(BG_WARMUP * 5);

        // Act
        top_up_running_battlegrounds(
            &mut queue,
            &wsg_template(),
            &HashMap::new(),
            &mut pending,
            &free_slots,
            &HashMap::new(),
        );

        // Assert: both are invited into the running instance, not left in the queue.
        assert_eq!(pending.len(), 1, "one wave of invitations went out");
        let wave = pending.first().expect("the wave");
        assert_eq!(wave.instance_id, 77);
        assert_eq!(wave.alliance.len(), 1);
        assert_eq!(wave.horde.len(), 1);
        assert!(
            !queue.is_queued_any(ObjectGuid::from_high_counter(shared::HighGuid::Player, 1)),
            "an invited player is drained out of the queue"
        );
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround`
    /// (`RemovedFromBgFreeSlotQueue(true)`, its first statement)
    #[test]
    fn a_decided_battleground_takes_no_more_players() {
        // Arrange: the same bracket and the same two waiting players, but the battleground has
        // ended — the map task reported it, so it is out of the free-slot queue.
        let mut queue = one_waiting_pair();
        let mut pending: Vec<bg::BgMatch> = Vec::new();

        // Act
        top_up_running_battlegrounds(
            &mut queue,
            &wsg_template(),
            &HashMap::new(),
            &mut pending,
            &HashMap::new(),
            &HashMap::new(),
        );

        // Assert: nobody is invited onto a finished map, and they keep their place in the queue.
        assert!(pending.is_empty());
        assert!(queue.is_queued_any(ObjectGuid::from_high_counter(shared::HighGuid::Player, 1)));
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// `BattleGround::EventPlayerLoggedOut` — it calls `RemovePlayer`, NOT `RemovePlayerAtLeave`,
    /// so `UpdatePlayersCountByTeam(team, true)` never runs and the roster slot stays taken for
    /// `MAX_OFFLINE_TIME`
    #[test]
    fn a_logged_out_participants_slot_is_held_not_handed_to_the_queue() {
        // Arrange: a 3-a-side Warsong Gulch whose entire alliance team logged out moments ago and
        // is still inside its five minutes, with one player of each faction waiting in the bracket.
        let mut queue = one_waiting_pair();
        let mut pending: Vec<bg::BgMatch> = Vec::new();
        let free_slots = running_wsg(BG_WARMUP * 5);
        let remove_at = Instant::now() + bg::MAX_OFFLINE_TIME;
        let bg_offline: HashMap<ObjectGuid, bg::BgOfflinePlayer> = (10_u32..13)
            .map(|counter| {
                (
                    ObjectGuid::from_high_counter(shared::HighGuid::Player, counter),
                    bg::BgOfflinePlayer {
                        map_id: 489,
                        instance_id: 77,
                        alliance: true,
                        remove_at,
                        roster_until: None,
                    },
                )
            })
            .collect();

        // Act
        top_up_running_battlegrounds(
            &mut queue,
            &wsg_template(),
            &HashMap::new(),
            &mut pending,
            &free_slots,
            &bg_offline,
        );

        // Assert: the horde slot that really is empty is filled, but not one of the three held
        // alliance slots — their owners have five minutes to reconnect into them.
        let wave = pending.first().expect("the horde wave");
        assert_eq!(wave.horde.len(), 1);
        assert!(
            wave.alliance.is_empty(),
            "a held slot must not be handed to the queue"
        );
        assert!(
            queue.is_queued_any(ObjectGuid::from_high_counter(shared::HighGuid::Player, 1)),
            "the waiting alliance player keeps their place in the queue"
        );
    }

    /// An online-directory entry for a character standing on `map_id`/`instance_id`. The session
    /// channel is unused by the offline-hold decision; the receiver is dropped immediately.
    fn online_entry(is_bot: bool, map_id: u32, instance_id: u32) -> super::OnlinePlayer {
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        super::OnlinePlayer {
            name: "Tester".to_owned(),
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
            is_bot,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        }
    }

    /// A battlemaster refuses a player outside the battleground's level range with "You don't meet
    /// Battleground level requirements" and no list; the PvP frame's own list request has no such
    /// gate, and a player in range gets the list from the battlemaster too.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
    /// `WorldSession::HandleBattlemasterHelloOpcode` (:60-65, `GetBGAccessByLevel` →
    /// `SendNotification(LANG_YOUR_BG_LEVEL_REQ_ERROR)`)
    #[tokio::test]
    async fn a_battlemaster_turns_away_an_under_level_player() {
        use wire::opcodes::{SMSG_BATTLEFIELD_LIST, SMSG_NOTIFICATION};
        let player = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let replies = |level: u16, battlemaster_hello: bool| async move {
            let (session, mut rx) = crate::session_channel::session_channel(0, "client");
            let mut entry = online_entry(false, 0, 0);
            entry.session = session;
            entry.party_stats.level = level;
            let online = HashMap::from([(player, entry)]);
            super::handle_battleground_request(
                &mut bg::BgQueue::new(),
                &mut Vec::new(),
                &wsg_template(),
                &online,
                &HashMap::new(),
                &HashMap::new(),
                &HashMap::new(),
                &crate::groups::GroupRegistry::default(),
                player,
                bg::BgRequest::List {
                    bg_type: bg::BattlegroundType::WarsongGulch,
                    battlemaster_guid: 7,
                    battlemaster_hello,
                },
            )
            .await;
            let mut sent = Vec::new();
            while let Ok(crate::world::Outgoing::Packet { opcode, body }) = rx.try_recv() {
                sent.push((opcode, body));
            }
            sent
        };

        let turned_away = replies(9, true).await;
        assert_eq!(
            turned_away,
            vec![wire::server::chat_notices::notification(
                "You don't meet Battleground level requirements"
            )],
            "level 9 at the WSG battlemaster"
        );
        let listed = |sent: &[(wire::ServerOpcode, Vec<u8>)]| {
            sent.iter()
                .any(|(opcode, _)| *opcode == SMSG_BATTLEFIELD_LIST)
        };
        assert!(
            listed(&replies(9, false).await),
            "the PvP frame lists anyway"
        );
        let in_range = replies(10, true).await;
        assert!(listed(&in_range), "level 10 is in range");
        assert!(
            !in_range
                .iter()
                .any(|(opcode, _)| *opcode == SMSG_NOTIFICATION)
        );
    }

    /// The minimap battlefield menu's "Leave Queue" on a slot that is only queued (no invitation
    /// yet) is a `CMSG_BATTLEFIELD_PORT` decline: it drops the player from that queue and clears the
    /// client's slot.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
    /// `WorldSession::HandleBattleFieldPortOpcode` (`case 0: // leave queue`)
    #[tokio::test]
    async fn declining_a_port_while_only_queued_leaves_the_queue() {
        let player = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let wsg = bg::BattlegroundType::WarsongGulch;
        let mut queue = bg::BgQueue::new();
        let slot = queue
            .add_player(
                wsg,
                10,
                bg::BgQueuedPlayer {
                    guid: player,
                    alliance: true,
                    level: 30,
                    group: None,
                    client_instance_id: 0,
                    joined_at: std::time::Instant::now(),
                },
            )
            .expect("queued");
        let (session, mut rx) = crate::session_channel::session_channel(0, "client");
        let mut entry = online_entry(false, 0, 0);
        entry.session = session;
        let online = HashMap::from([(player, entry)]);
        super::handle_battleground_request(
            &mut queue,
            &mut Vec::new(),
            &wsg_template(),
            &online,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &crate::groups::GroupRegistry::default(),
            player,
            bg::BgRequest::Port {
                bg_type: wsg,
                accept: false,
            },
        )
        .await;
        assert_eq!(queue.queue_slot(player, wsg), None, "left the queue");
        let mut sent = Vec::new();
        while let Ok(crate::world::Outgoing::Packet { opcode, body }) = rx.try_recv() {
            sent.push((opcode, body));
        }
        assert_eq!(
            sent,
            vec![wire::server::bg::battlefield_status_cleared(slot)],
            "the client's slot is cleared"
        );
    }

    /// upstream: classic/src/game/Groups/Group.cpp `Group::CanJoinBattleGroundQueue` — every online
    /// member is checked with `member->CanJoinToBattleground()`, not only the leader.
    #[tokio::test]
    async fn group_deserter_validation_queries_each_members_owning_map() {
        let leader = ObjectGuid::from_high_counter(shared::HighGuid::Player, 1);
        let member = ObjectGuid::from_high_counter(shared::HighGuid::Player, 2);
        let mut group = crate::groups::Group::new(leader, "Leader");
        assert!(group.add_member(member, "Member"));
        let online = HashMap::from([
            (leader, online_entry(false, 0, 0)),
            (member, online_entry(false, 1, 0)),
        ]);
        let mut maps = HashMap::new();
        let mut responders = Vec::new();
        for (map_key, expected_player, blocked) in [((0, 0), leader, false), ((1, 0), member, true)]
        {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            maps.insert(
                map_key,
                super::MapHandle {
                    tx,
                    tick_stats: MapTickStats::default(),
                },
            );
            responders.push(tokio::spawn(async move {
                let command = rx.recv().await.expect("map receives the aura query");
                let MapCommand::BattlegroundDeserter { player, reply } = command else {
                    panic!("expected a battleground Deserter query");
                };
                assert_eq!(player, expected_player);
                reply.send(blocked).expect("registry awaits the map reply");
            }));
        }

        let deserters = battleground_group_deserters(&group, &online, &maps).await;

        assert!(!deserters.contains(&leader));
        assert!(deserters.contains(&member));
        for responder in responders {
            responder.await.expect("map responder completes");
        }
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EventPlayerLoggedOut`
    /// — it makes no bot/real-player distinction, so a server-side bot takes the hold (and, five
    /// minutes on, the deserter bit) exactly as a player does. The bot manager's own
    /// `step_bot_lifecycle` is what keeps a bot out of a running battleground's logout path.
    #[test]
    fn a_bot_that_leaves_a_running_battleground_takes_the_hold_like_a_player() {
        // Arrange: a Warsong Gulch still in the free-slot queue, and one bot + one real player
        // standing on its instance.
        let free_slots = running_wsg(BG_WARMUP);
        let now = Instant::now();

        for is_bot in [false, true] {
            // Act
            let hold = offline_hold_on_logout(&online_entry(is_bot, 489, 77), &free_slots, now);

            // Assert: both keep their slot for the full five minutes.
            let hold = hold.unwrap_or_else(|| {
                panic!("is_bot = {is_bot}: a departing participant takes the offline hold")
            });
            assert_eq!(hold.instance_id, 77);
            assert!(hold.alliance);
            assert_eq!(hold.remove_at, now + bg::MAX_OFFLINE_TIME);
            assert_eq!(hold.roster_until, None);
        }
    }

    /// The hold is armed only from inside a battleground that is still being fought — a decided one
    /// has left the free-slot queue, and the world at large is not a battleground at all. upstream:
    /// `BattleGround::EventPlayerLoggedOut` is reached only through the battleground map's
    /// `Player::LeaveBattleground`-side hooks.
    #[test]
    fn leaving_anywhere_but_a_running_battleground_arms_no_hold() {
        let free_slots = running_wsg(BG_WARMUP);
        let now = Instant::now();

        // Elwynn Forest — not a battleground map at all.
        assert!(offline_hold_on_logout(&online_entry(true, 0, 0), &free_slots, now).is_none());
        // The battleground's map, but a different (unlisted) instance.
        assert!(offline_hold_on_logout(&online_entry(true, 489, 78), &free_slots, now).is_none());
        // The right instance id on the wrong map.
        assert!(offline_hold_on_logout(&online_entry(true, 0, 77), &free_slots, now).is_none());
        // A battleground that has ended is out of the free-slot queue.
        assert!(
            offline_hold_on_logout(&online_entry(true, 489, 77), &HashMap::new(), now).is_none()
        );
    }

    /// A `BgShared` in one of the three lifecycle phases: the start-delay countdown
    /// (`STATUS_WAIT_JOIN`), the live match (`STATUS_IN_PROGRESS`), and the decided match lingering
    /// on the scoreboard (`STATUS_WAIT_LEAVE`).
    fn shared_in_phase(warmup: bool, ended: bool) -> super::BgShared {
        super::BgShared {
            end_at: ended.then(|| super::Instant::now() + Duration::from_mins(1)),
            ended,
            scores: HashMap::new(),
            roster: HashMap::new(),
            formed_at: super::Instant::now(),
            winner: None,
            warmup: warmup.then(|| super::BgWarmup {
                active_at: super::Instant::now() + BG_WARMUP,
                announced: 0,
            }),
            premature_at: None,
            premature_last_remaining: Duration::ZERO,
            start_position_check_at: super::Instant::now(),
            weekend: None,
            events: super::bg_spawn_event::BgEventCreatures::default(),
        }
    }

    #[test]
    fn winner_encoding_matches_the_classic_wire_and_statistics_enum() {
        assert_eq!(super::bg_winner_code(Some(bg_wsg::Team::Horde)), 0);
        assert_eq!(super::bg_winner_code(Some(bg_wsg::Team::Alliance)), 1);
        assert_eq!(super::bg_winner_code(None), 2);
    }

    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// `BattleGround::EventPlayerLoggedOut` — the `RemovePlayer` cleanup is inside
    /// `if (GetStatus() == STATUS_IN_PROGRESS)`. Logging out during the start countdown or while
    /// the finished match lingers on the scoreboard leaves the participant on the roster untouched;
    /// only the offline hold (which sits ABOVE the status check) is armed in those phases.
    #[test]
    fn only_a_live_match_removes_a_logging_out_participant() {
        assert!(
            logout_runs_removal(&shared_in_phase(false, false)),
            "a logout from a live match runs the per-mode removal (the WSG carrier drops its flag)"
        );
        assert!(
            !logout_runs_removal(&shared_in_phase(true, false)),
            "a logout during the start countdown must not run the removal"
        );
        assert!(
            !logout_runs_removal(&shared_in_phase(false, true)),
            "a logout while the decided match lingers must not run the removal"
        );
    }

    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanJoinToBattleground` — the
    /// `GetDummyAura(SPELL_ID_BATTLEGROUND_DESERTER)` arm
    #[test]
    fn only_the_deserter_debuff_bars_a_battleground_join() {
        // Assert: spell 26013 BY NUMBER blocks; a player carrying other auras (here Resurrection
        // Sickness and the WSG winner's mark) does not.
        assert_eq!(SPELL_BATTLEGROUND_DESERTER, 26013);
        assert!(deserter_blocks_battleground_join([15007, 26013, 24951]));
        assert!(!deserter_blocks_battleground_join([15007, 24951]));
        assert!(!deserter_blocks_battleground_join([]));
    }

    #[test]
    fn each_battleground_maps_to_its_call_to_arms_holiday() {
        // Assert: the `Holidays.dbc` ids by number (283/284/285), the `game_event.holiday` values
        // the three "Call to Arms" events carry.
        assert_eq!(
            bg_weekend_holiday(bg::BattlegroundType::AlteracValley),
            HOLIDAY_CALL_TO_ARMS_AV
        );
        assert_eq!(
            bg_weekend_holiday(bg::BattlegroundType::WarsongGulch),
            HOLIDAY_CALL_TO_ARMS_WS
        );
        assert_eq!(
            bg_weekend_holiday(bg::BattlegroundType::ArathiBasin),
            HOLIDAY_CALL_TO_ARMS_AB
        );
        assert_eq!(
            [
                HOLIDAY_CALL_TO_ARMS_AV,
                HOLIDAY_CALL_TO_ARMS_WS,
                HOLIDAY_CALL_TO_ARMS_AB
            ],
            [283, 284, 285]
        );
    }

    #[test]
    fn the_countdown_announcements_match_their_string_rows() {
        // Assert: `mangos_string` 602/603/604 (WSG), 661/662/663 (AB), 784/785/786 (AV) verbatim —
        // the three battlegrounds do NOT share one wording, and only AB reads "The Battle for ...".
        assert_eq!(
            [
                bg_start_message(bg::BattlegroundType::WarsongGulch, BgStartPhase::OneMinute),
                bg_start_message(bg::BattlegroundType::WarsongGulch, BgStartPhase::HalfMinute),
                bg_start_message(bg::BattlegroundType::WarsongGulch, BgStartPhase::Begun),
            ],
            [
                "The battle for Warsong Gulch begins in 1 minute.",
                "The battle for Warsong Gulch begins in 30 seconds. Prepare yourselves!",
                "Let the battle for Warsong Gulch begin!",
            ]
        );
        assert_eq!(
            [
                bg_start_message(bg::BattlegroundType::ArathiBasin, BgStartPhase::OneMinute),
                bg_start_message(bg::BattlegroundType::ArathiBasin, BgStartPhase::HalfMinute),
                bg_start_message(bg::BattlegroundType::ArathiBasin, BgStartPhase::Begun),
            ],
            [
                "The Battle for Arathi Basin begins in 1 minute.",
                "The Battle for Arathi Basin begins in 30 seconds. Prepare yourselves!",
                "The Battle for Arathi Basin has begun!",
            ]
        );
        assert_eq!(
            [
                bg_start_message(bg::BattlegroundType::AlteracValley, BgStartPhase::OneMinute),
                bg_start_message(
                    bg::BattlegroundType::AlteracValley,
                    BgStartPhase::HalfMinute
                ),
                bg_start_message(bg::BattlegroundType::AlteracValley, BgStartPhase::Begun),
            ],
            [
                "1 minute until the battle for Alterac Valley begins.",
                "30 seconds until the battle for Alterac Valley begins. Prepare yourselves!",
                "The battle for Alterac Valley has begun!",
            ]
        );
    }

    #[test]
    fn the_start_gates_open_on_a_fanfare_from_a_pinned_door_set() {
        // Assert: the `BG_EVENT_DOOR` (event1 254) gameobject entries, and `SOUND_BG_START` by
        // number from `BattleGround.h`.
        assert_eq!(
            BG_DOOR_ENTRIES,
            [
                179_916, 179_917, 179_918, 179_919, 179_920, 179_921, 180_255, 180_256, 180_424,
            ]
        );
        assert_eq!(SOUND_BG_START, 3439);
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        clippy::approx_constant,
        reason = "pinning table constants: these must be the exact stored values, bit for bit"
    )]
    fn the_start_pen_keeps_each_team_at_its_own_world_safe_loc() {
        // Assert: `battleground_template.StartMaxDist` (75/75/100) and the `world_safe_locs` rows
        // its `AllianceStartLoc`/`HordeStartLoc` name (769/770, 890/889, 611/610).
        assert_eq!(
            bg_start_max_dist(bg::BattlegroundType::WarsongGulch),
            75.0_f32
        );
        assert_eq!(
            bg_start_max_dist(bg::BattlegroundType::ArathiBasin),
            75.0_f32
        );
        assert_eq!(
            bg_start_max_dist(bg::BattlegroundType::AlteracValley),
            100.0_f32
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::WarsongGulch, bg_wsg::Team::Alliance),
            (1519.53, 1481.87, 352.024, 3.14159)
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::WarsongGulch, bg_wsg::Team::Horde),
            (933.331, 1433.72, 345.536, 0.0)
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::ArathiBasin, bg_wsg::Team::Alliance),
            (1313.9, 1310.74, -9.010_43, 3.83972)
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::ArathiBasin, bg_wsg::Team::Horde),
            (684.014, 681.22, -12.9159, 0.802_851)
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::AlteracValley, bg_wsg::Team::Alliance),
            (873.002, -491.284, 96.5419, 3.92699)
        );
        assert_eq!(
            bg_team_start_loc(bg::BattlegroundType::AlteracValley, bg_wsg::Team::Horde),
            (-818.557, -619.255, 54.0389, 2.02458)
        );
    }

    #[test]
    fn the_post_capture_flag_respawn_announcement_matches_its_string_row() {
        // Assert: `mangos_string` 613 (LANG_BG_BG_WS_F_PLACED) verbatim, and the respawn sound id
        // by number from `BattleGroundWS.h` (`BG_WS_SOUND_FLAGS_RESPAWNED`).
        assert_eq!(
            WSG_FLAGS_PLACED_MESSAGE,
            "The flags are now placed at their bases."
        );
        assert_eq!(WSG_SOUND_FLAGS_RESPAWNED, 8232);
    }

    #[test]
    fn the_premature_finish_warning_announces_on_minute_then_fifteen_second_boundaries() {
        use super::premature_finish_warning as warn;

        /// Milliseconds left on the countdown, as a `Duration`.
        fn ms(value: u64) -> Duration {
            Duration::from_millis(value)
        }

        // Nothing between boundaries.
        assert_eq!(warn(ms(299_000), ms(299_500)), None);
        // The first tick of a 5-minute countdown crosses 5:00 → 4:59 and announces "5 mins":
        // upstream prints the value *before* the tick, so the countdown opens at 5, not 4.
        assert_eq!(
            warn(ms(299_500), ms(300_000)),
            Some("Not enough players. This game will close in 5 mins.".to_owned())
        );
        assert_eq!(
            warn(ms(239_500), ms(240_000)),
            Some("Not enough players. This game will close in 4 mins.".to_owned())
        );
        // At or below one minute the cadence switches to 15 seconds and the unit to seconds. The
        // minute arm is strictly `> 60_000`, so 60 s exactly is already the seconds arm.
        assert_eq!(
            warn(ms(59_500), ms(60_000)),
            Some("Not enough players. This game will close in 60 seconds.".to_owned())
        );
        assert_eq!(warn(ms(50_000), ms(50_500)), None);
        assert_eq!(
            warn(ms(44_500), ms(45_000)),
            Some("Not enough players. This game will close in 45 seconds.".to_owned())
        );
        assert_eq!(
            warn(ms(14_500), ms(15_000)),
            Some("Not enough players. This game will close in 15 seconds.".to_owned())
        );
    }

    #[test]
    fn the_group_join_refusals_match_their_string_rows() {
        // Assert: `mangos_string` 720 / 727 / 728 / 729 / 730 / 731 / 732 verbatim, including row 729's own
        // misspelling of "brackets" — the data has the typo, so the wire must carry it too.
        assert_eq!(
            super::BG_GROUP_TOO_LARGE,
            "Your group is too large for this battleground. Please regroup to join."
        );
        assert_eq!(
            super::BG_GROUP_OFFLINE_MEMBER,
            "Your group has an offline member. Please remove him before joining."
        );
        assert_eq!(
            super::BG_GROUP_MIXED_FACTION,
            "Your group has players from the opposing faction. You can't join the battleground as a group."
        );
        assert_eq!(
            super::BG_GROUP_MIXED_LEVELS,
            "Your group has players from different battleground brak\u{65}ts. You can't join as group."
        );
        // …and the escape really is one plain ASCII `e`: `select length(content_default) from
        // vanilla.mangos_string where entry = 729` is 84, so the const must be 84 bytes too.
        assert_eq!(super::BG_GROUP_MIXED_LEVELS.len(), 84);
        assert_eq!(
            super::BG_GROUP_MEMBER_ALREADY_IN_QUEUE,
            "Someone in your party is already in this battleground queue. (S)he must leave it before joining as group."
        );
        assert_eq!(
            super::BG_GROUP_MEMBER_DESERTER,
            "Someone in your party is Deserter. You can't join as group."
        );
        assert_eq!(
            super::BG_GROUP_MEMBER_NO_FREE_QUEUE_SLOTS,
            "Someone in your party is already in three battleground queues. You cannot join as group."
        );
    }

    #[test]
    fn the_wrong_faction_portal_notice_matches_its_string_rows() {
        // Assert: `mangos_string` 752 / 753 verbatim. Neither line ends in punctuation, and both say
        // "the Alliance"/"the Horde", not "Alliance players"/"Horde players".
        assert_eq!(
            super::BG_ONLY_ALLIANCE_USE_NOTICE,
            "Only the Alliance can use that portal"
        );
        assert_eq!(
            super::BG_ONLY_HORDE_USE_NOTICE,
            "Only the Horde can use that portal"
        );
    }

    #[test]
    fn the_end_of_match_movement_block_uses_the_client_control_lost_bit() {
        // `BlockMovement` raises `UNIT_FLAG_CLIENT_CONTROL_LOST`, which is bit 2 (`0x00000004`) —
        // read by number from `classic/src/game/Entities/Unit.h:471`, NOT the neighbouring
        // `UNIT_FLAG_PLAYER_CONTROLLED` (0x8) it is easy to slip to.
        assert_eq!(super::UNIT_FLAG_CLIENT_CONTROL_LOST, 0x0000_0004);
    }

    #[test]
    fn warsong_gulch_weekend_raises_the_capture_reputation_and_win_honor() {
        // Assert: 35 → 45 reputation per capture and 1 → 3 kills of win honor.
        assert_eq!(
            (wsg_capture_reputation(false), wsg_win_kills(false)),
            (35, 1)
        );
        assert_eq!((wsg_capture_reputation(true), wsg_win_kills(true)), (45, 3));
    }

    #[test]
    fn the_mine_bosses_yell_their_own_broadcast_text_to_their_own_faction() {
        // Assert, by number against `BattleGroundAV.h`: Morloch 11657 yells text 10024 to the
        // Alliance, Taskmaster Snivvle 11677 yells 10025 to the Horde, 25 s into the match.
        assert_eq!(
            AV_MINE_YELLS,
            [
                (11657, 10024, bg_wsg::Team::Alliance),
                (11677, 10025, bg_wsg::Team::Horde),
            ]
        );
        assert_eq!(AV_MINE_YELL_DELAY, Duration::from_secs(25));
    }

    #[test]
    fn alterac_valley_weekend_raises_all_eight_reward_magnitudes() {
        // Assert: every `_HOLIDAY` swap in `BattleGroundAV::Reset`, by value.
        assert_eq!(
            [
                av_rep_boss(false),
                av_rep_captain(false),
                av_rep_tower(false),
                av_rep_surviving_tower(false),
                av_rep_surviving_captain(false),
                av_rep_owned_grave(false),
                av_rep_owned_mine(false),
            ],
            [
                AV_REP_BOSS,
                AV_REP_CAPTAIN,
                AV_REP_TOWER,
                AV_REP_SURVIVING_TOWER,
                AV_REP_SURVIVING_CAPTAIN,
                AV_REP_OWNED_GRAVE,
                AV_REP_OWNED_MINE,
            ]
        );
        assert_eq!(
            [
                av_rep_boss(true),
                av_rep_captain(true),
                av_rep_tower(true),
                av_rep_surviving_tower(true),
                av_rep_surviving_captain(true),
                av_rep_owned_grave(true),
                av_rep_owned_mine(true),
            ],
            [
                AV_REP_BOSS_WEEKEND,
                AV_REP_CAPTAIN_WEEKEND,
                AV_REP_TOWER_WEEKEND,
                AV_REP_SURVIVING_TOWER_WEEKEND,
                AV_REP_SURVIVING_CAPTAIN_WEEKEND,
                AV_REP_OWNED_GRAVE_WEEKEND,
                AV_REP_OWNED_MINE_WEEKEND,
            ]
        );
        // The eight magnitudes by number, against `BattleGroundAV.h`.
        assert_eq!([AV_REP_BOSS, AV_REP_BOSS_WEEKEND], [350, 525]);
        assert_eq!([AV_REP_CAPTAIN, AV_REP_CAPTAIN_WEEKEND], [125, 185]);
        assert_eq!([AV_REP_TOWER, AV_REP_TOWER_WEEKEND], [12, 18]);
        assert_eq!(
            [AV_REP_SURVIVING_TOWER, AV_REP_SURVIVING_TOWER_WEEKEND],
            [12, 18]
        );
        assert_eq!(
            [AV_REP_SURVIVING_CAPTAIN, AV_REP_SURVIVING_CAPTAIN_WEEKEND],
            [125, 175]
        );
        assert_eq!([AV_REP_OWNED_GRAVE, AV_REP_OWNED_GRAVE_WEEKEND], [12, 18]);
        assert_eq!([AV_REP_OWNED_MINE, AV_REP_OWNED_MINE_WEEKEND], [24, 36]);
        // The map-complete honor is 0 outside the weekend (paid to nobody) and 4 during it.
        assert_eq!(
            [AV_HONOR_MAP_COMPLETE, AV_HONOR_MAP_COMPLETE_WEEKEND],
            [0, 4]
        );
        assert_eq!(av_map_complete_honor(false), 0);
        assert_eq!(av_map_complete_honor(true), 4);
    }

    /// An Alterac Valley herald yell reaches each player of the team in their **own** language.
    ///
    /// This is the third site that fans a monster line out, and the one that had no coverage at
    /// all: the fan-out helper itself is pinned by the two `world.rs` tests, but nothing stopped
    /// someone rewriting *this* call site to build one packet and broadcast it. Measured before
    /// this test existed: that flattening mutation passed the entire suite.
    ///
    /// Mutation: replacing the `send_localised_monster_chat` call with a single pre-built packet
    /// looped over the audience fails this test.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGround.cpp
    /// [`BattleGround::SendBcdToTeam`] — also a `LocalizedPacketDo`, so it had the same bug.
    #[tokio::test]
    async fn an_av_herald_yell_reaches_each_listener_in_their_own_language() {
        /// The Stormpike herald; any entry the fixture can spawn.
        const HERALD_ENTRY: u32 = 14_848;
        /// Any `broadcast_text` id.
        const TEXT_ID: u32 = 7_002;

        let mut text = crate::locales::LocaleText::new("The tower is under attack!".to_owned());
        text.set(
            crate::locales::Locale::DeDe,
            "Der Turm wird angegriffen!".to_owned(),
        );
        let mut fixture = TestMap::new();
        fixture.map().sim.ai_store = std::sync::Arc::new(crate::ai::AiStore::with_texts([(
            TEXT_ID,
            crate::ai::AiText {
                text,
                // CHAT_TYPE_YELL, Universal — the herald yells in a language everyone reads.
                chat_type: 1,
                language: 0,
                sound: 0,
                emote: 0,
            },
        )]));

        // Two Alliance players (human race 1) on the same team, different session locales.
        let english = fixture.spawn_player(|player| {
            player.race = 1;
            player.locale = crate::locales::Locale::EnUs;
        });
        let german = fixture.spawn_player(|player| {
            player.race = 1;
            player.locale = crate::locales::Locale::DeDe;
        });
        fixture.spawn_creature(|creature| {
            creature.entry = HERALD_ENTRY;
            creature.name = "Herald".to_owned();
        });

        // Act
        av_creature_yell_to_team(fixture.map(), HERALD_ENTRY, TEXT_ID, bg_wsg::Team::Alliance);

        // Assert: each session heard its own string, from the one yell.
        assert_eq!(
            monster_yells_heard(&mut fixture, english),
            vec!["The tower is under attack!"],
            "the enUS session hears the default column"
        );
        assert_eq!(
            monster_yells_heard(&mut fixture, german),
            vec!["Der Turm wird angegriffen!"],
            "the deDE session hears its own override, from the same yell"
        );
    }

    /// An Alterac Valley on map 30 with the neutral herald on the field and the four end-of-match
    /// herald lines in the text store, plus one player per side.
    fn av_with_herald() -> (TestMap, ObjectGuid, ObjectGuid) {
        let line = |text: &str| crate::ai::AiText {
            text: crate::locales::LocaleText::new(text.to_owned()),
            chat_type: 1,
            language: 0,
            sound: 0,
            emote: 0,
        };
        let mut fixture = TestMap::new().with_map_id(30, 1);
        fixture.map().sim.ai_store = std::sync::Arc::new(crate::ai::AiStore::with_texts([
            (
                super::AV_YELL_FROSTWOLF_DEAD,
                line("The Frostwolf General is dead!"),
            ),
            (
                super::AV_YELL_STORMPIKE_DEAD,
                line("The Stormpike General is dead!"),
            ),
            (super::AV_YELL_ALLIANCE_WINS, line("The Alliance wins!")),
            (super::AV_YELL_HORDE_WINS, line("The Horde wins!")),
        ]));
        fixture.spawn_creature(|creature| {
            creature.entry = super::AV_NPC_HERALD;
            creature.name = "Herald".to_owned();
        });
        let stormpike = fixture.spawn_player(|player| player.race = 1);
        let frostwolf = fixture.spawn_player(|player| player.race = 2);
        fixture
            .map()
            .with_battleground(|bg, _| bg.shared.warmup = None);
        (fixture, stormpike, frostwolf)
    }

    /// Ends the fixture's Alterac Valley with `winner` through the premature-finish funnel.
    fn end_av(fixture: &mut TestMap, winner: Option<bg_wsg::Team>) {
        fixture.map().with_battleground(|bg, world| {
            let BgState { shared, mode } = bg;
            shared.end_premature(world, mode, bg::BattlegroundType::AlteracValley, winner);
        });
    }

    /// When Alterac Valley ends, the neutral herald yells to everyone on the map that the loser's
    /// general is dead and then who won.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// `BattleGroundAV::EndBattleGround` (:421-432, `SendBcdToAll(YELL_STORMPIKE_DEAD)` +
    /// `SendBcdToAll(YELL_HORDE_WINS)` for a Horde win).
    #[tokio::test]
    async fn the_av_herald_calls_the_dead_general_and_the_winner_to_everyone() {
        let (mut fixture, stormpike, frostwolf) = av_with_herald();
        fixture.drain_packets(stormpike);
        fixture.drain_packets(frostwolf);

        end_av(&mut fixture, Some(bg_wsg::Team::Horde));

        for who in [stormpike, frostwolf] {
            assert_eq!(
                monster_yells_heard(&mut fixture, who),
                vec!["The Stormpike General is dead!", "The Horde wins!"],
                "both sides hear the herald, loser's general first"
            );
        }
    }

    /// The sound ids `who` was sent with `SMSG_PLAY_SOUND`, oldest first.
    fn sounds_heard(fixture: &mut TestMap, who: ObjectGuid) -> Vec<u32> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_PLAY_SOUND =>
                {
                    Some(u32::from_le_bytes(body.get(0..4)?.try_into().ok()?))
                }
                _ => None,
            })
            .collect()
    }

    /// Claiming a mine plays the claiming team's "good" sound to everyone on the map.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp `BattleGroundAV::ChangeMineOwner`
    /// (:547 `PlaySoundToAll(newOwner == ALLIANCE ? BG_AV_SOUND_ALLIANCE_GOOD :
    /// BG_AV_SOUND_HORDE_GOOD)`).
    #[tokio::test]
    async fn claiming_an_av_mine_plays_the_claiming_teams_sound_to_everyone() {
        let (mut fixture, stormpike, frostwolf) = av_with_herald();
        fixture.drain_packets(stormpike);
        fixture.drain_packets(frostwolf);

        fixture.map().with_battleground(|bg, world| {
            let BgState { shared, mode } = bg;
            let BgMode::Av(av) = mode else {
                unreachable!("map 30")
            };
            let events = av
                .game
                .change_mine_owner(bg_av::AvMine::Irondeep, Some(bg_wsg::Team::Horde));
            av.apply_events(shared, world, events);
        });

        for who in [stormpike, frostwolf] {
            assert_eq!(
                sounds_heard(&mut fixture, who),
                vec![super::AV_SOUND_HORDE_GOOD],
                "everyone hears the Horde's good sound"
            );
        }
    }

    /// A drawn Alterac Valley (a premature finish with level reinforcements and teams, or a GM
    /// stop) has no winner, so the herald announces none. Upstream yells the Horde's victory on a
    /// draw. See `UPSTREAM_BUGS.md` (Alterac Valley's herald calls a draw for the Horde).
    #[tokio::test]
    async fn the_av_herald_is_silent_on_a_draw() {
        let (mut fixture, stormpike, _) = av_with_herald();
        fixture.drain_packets(stormpike);

        end_av(&mut fixture, None);

        assert!(
            monster_yells_heard(&mut fixture, stormpike).is_empty(),
            "no winner is announced for a draw"
        );
    }

    /// The `(world state, value)` pairs of every `SMSG_UPDATE_WORLD_STATE` sent to `who`, oldest
    /// first. Read off the wire (the map hand-serializes `{u32 state, u32 value}` into a raw
    /// packet), so a test pins the bytes the 1.12 client actually keys its HUD on.
    fn world_states_seen(fixture: &mut TestMap, who: ObjectGuid) -> Vec<(u32, u32)> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_UPDATE_WORLD_STATE =>
                {
                    let state = u32::from_le_bytes(body.get(0..4)?.try_into().ok()?);
                    let value = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
                    Some((state, value))
                }
                _ => None,
            })
            .collect()
    }

    /// The reinforcement counters stay off the HUD through the start countdown: a player entering
    /// during the warmup is sent both "show" states as 0, and the gates opening turns them on for
    /// everyone.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp `BattleGroundAV::Reset`
    /// (:828-831, `SetVariableData(BG_AV_STATE_SCORE_SHOW_H/_A, true, 0, 0)` — registered at 0) and
    /// `BattleGroundAV::StartingEventOpenDoors` (:322-328, `SetVariable(.., WORLD_STATE_ADD)`).
    #[tokio::test]
    async fn the_av_reinforcement_hud_appears_only_when_the_gates_open() {
        let mut fixture = TestMap::new().with_map_id(30, 1);
        let stormpike = fixture.spawn_player(|player| player.race = 1);
        fixture.drain_packets(stormpike);

        // Act: the player enters during the warmup.
        fixture.map().with_battleground(|bg, world| {
            bg.send_scoreboard_to(world, stormpike);
        });
        let shows = |seen: &[(u32, u32)]| -> Vec<(u32, u32)> {
            seen.iter()
                .copied()
                .filter(|(state, _)| {
                    [
                        super::WS_AV_SCORE_SHOW_ALLIANCE,
                        super::WS_AV_SCORE_SHOW_HORDE,
                    ]
                    .contains(state)
                })
                .collect()
        };
        let at_entry = shows(&world_states_seen(&mut fixture, stormpike));

        // Act: the gates open.
        fixture.map().with_battleground(|bg, world| {
            let now = tokio::time::Instant::now() + BG_WARMUP + Duration::from_secs(1);
            bg.tick(world, now);
        });
        let at_open = shows(&world_states_seen(&mut fixture, stormpike));

        // Assert
        assert_eq!(
            at_entry,
            vec![
                (super::WS_AV_SCORE_SHOW_ALLIANCE, 0),
                (super::WS_AV_SCORE_SHOW_HORDE, 0)
            ],
            "the counters are hidden during the countdown"
        );
        assert_eq!(
            at_open,
            vec![
                (super::WS_AV_SCORE_SHOW_HORDE, 1),
                (super::WS_AV_SCORE_SHOW_ALLIANCE, 1)
            ],
            "the gates opening shows them"
        );
    }

    /// Runs `f` against the fixture's Warsong Gulch match (map 489), with the shared framework and
    /// the map alongside it — the same disjoint borrows the real event path gets.
    fn with_wsg<R>(
        fixture: &mut TestMap,
        f: impl FnOnce(&mut BgWsg, &mut BgShared, &mut MapState) -> R,
    ) -> R {
        fixture
            .map()
            .with_battleground(|bg, world| {
                let BgState { shared, mode } = bg;
                let BgMode::Wsg(wsg) = mode else {
                    unreachable!("the fixture was built on map 489")
                };
                f(wsg, shared, world)
            })
            .expect("the fixture was built on a battleground map")
    }

    /// The flag-carrier HUD world states (2338/2339) are indexed by the **carrying player's** team,
    /// never by the team whose flag moved. The two are always opposites — you only ever carry the
    /// enemy base flag — so an owner-indexed write lights the wrong side's icon on every pickup and
    /// leaves it lit on every capture.
    ///
    /// Deliberately driven by a single alliance carrier holding the *horde* flag, so carrier team
    /// and flag-owner team never coincide: a test that happened to use matching teams would pass
    /// against the inverted code.
    ///
    /// Mutation: indexing any of the three writes by the flag's owner (`team` for the pickup, the
    /// captured flag's `enemy` for the capture, the flag's own team for the snapshot) fails here.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
    /// [`BattleGroundWS::ProcessFlagPickUpFromBase`] (`:268`) and
    /// [`BattleGroundWS::ProcessPlayerFlagScoreEvent`] (`:192`) — both
    /// `SetVariable(wsFlagHUDPickedUp[teamIdx], ..)` with the acting player's `teamIdx`, against
    /// `wsFlagHUDPickedUp[] = { BG_WS_STATE_FLAG_ALLIANCE, BG_WS_STATE_FLAG_HORDE }`
    /// (`BattleGroundWS.h:149`).
    #[tokio::test]
    async fn the_wsg_flag_hud_is_indexed_by_the_carriers_team_not_the_flags_owner() {
        // Arrange: a Warsong Gulch instance with an alliance player (human) and a horde onlooker
        // (orc) to read the broadcasts off.
        let mut fixture = TestMap::new().with_map_id(489, 1);
        let alice = fixture.spawn_player(|player| player.race = 1);
        let onlooker = fixture.spawn_player(|player| player.race = 2);
        let _ = world_states_seen(&mut fixture, onlooker); // drop the spawn chatter

        // Act: alice (ALLIANCE) picks up the HORDE base flag.
        with_wsg(&mut fixture, |wsg, shared, world| {
            let events = wsg
                .game
                .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
            assert_eq!(events.len(), 1, "the pickup produced exactly one event");
            wsg.apply_events(shared, world, alice, events);
        });

        // Assert: the ALLIANCE icon lights — 2339, the carrier's — and the horde icon (2338, the
        // flag owner's) is not written at all.
        assert_eq!(
            world_states_seen(&mut fixture, onlooker),
            vec![(WS_WSG_FLAG_ALLIANCE, WSG_FLAG_ICON_VISIBLE)],
            "a pickup lights the carrying team's icon (2339), not the flag owner's (2338)"
        );

        // Assert: a player entering mid-match is told the same thing.
        with_wsg(&mut fixture, |wsg, _shared, world| {
            wsg.send_scoreboard_to(world, onlooker);
        });
        let snapshot = world_states_seen(&mut fixture, onlooker);
        assert!(
            snapshot.contains(&(WS_WSG_FLAG_ALLIANCE, WSG_FLAG_ICON_VISIBLE)),
            "the on-join snapshot lights 2339 while an alliance player carries a flag: {snapshot:?}"
        );
        assert!(
            snapshot.contains(&(WS_WSG_FLAG_HORDE, WSG_FLAG_ICON_INVISIBLE)),
            "…and leaves 2338 dim, since no horde player carries one: {snapshot:?}"
        );

        // Act: alice runs it home and caps.
        with_wsg(&mut fixture, |wsg, shared, world| {
            let events = wsg.game.try_capture(alice, bg_wsg::Team::Alliance);
            assert!(!events.is_empty(), "the capture produced events");
            wsg.apply_events(shared, world, alice, events);
        });

        // Assert: the capture dims the SCORING team's icon (2339) — upstream's `teamIdx`, not the
        // captured flag owner's `otherTeamIdx`.
        let after_capture = world_states_seen(&mut fixture, onlooker);
        assert!(
            after_capture.contains(&(WS_WSG_FLAG_ALLIANCE, WSG_FLAG_ICON_INVISIBLE)),
            "a capture dims the captor's own icon (2339): {after_capture:?}"
        );
        assert!(
            !after_capture
                .iter()
                .any(|(state, _)| *state == WS_WSG_FLAG_HORDE),
            "a capture never touches the other team's icon (2338): {after_capture:?}"
        );
    }

    /// A dropped flag dims its carrier's HUD icon. The port broadcast no world state at all on a
    /// drop, so the "enemy has your flag" indicator stayed lit for the rest of the match — nothing
    /// else clears it until that team's next capture.
    ///
    /// Mutation: deleting the `broadcast_world_state` from the `FlagDropped` arm fails here; keeping
    /// it but indexing it by the flag's owner fails the 2339/2338 assertions.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
    /// [`BattleGroundWS::HandlePlayerDroppedFlag`] — `SetVariable(wsFlagHUDPickedUp[teamIdx],
    /// BG_WS_FLAG_ICON_INVISIBLE)` at `:246`, with `teamIdx` the dropping player's team.
    #[tokio::test]
    async fn a_dropped_wsg_flag_dims_the_carriers_hud_icon() {
        // Arrange: an alliance carrier holding the horde flag.
        let mut fixture = TestMap::new().with_map_id(489, 1);
        let alice = fixture.spawn_player(|player| player.race = 1);
        let onlooker = fixture.spawn_player(|player| player.race = 2);
        with_wsg(&mut fixture, |wsg, shared, world| {
            let events = wsg
                .game
                .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
            wsg.apply_events(shared, world, alice, events);
        });
        let lit = world_states_seen(&mut fixture, onlooker);
        assert!(
            lit.contains(&(WS_WSG_FLAG_ALLIANCE, WSG_FLAG_ICON_VISIBLE)),
            "the icon is lit before the drop, so the assertion below cannot pass vacuously: {lit:?}"
        );

        // Act: she dies and the flag hits the ground.
        with_wsg(&mut fixture, |wsg, shared, world| {
            let events = wsg.game.drop_flag(alice);
            assert_eq!(
                events,
                vec![bg_wsg::WsgEvent::FlagDropped {
                    team: bg_wsg::Team::Horde,
                    player: alice,
                }]
            );
            wsg.apply_events(shared, world, alice, events);
        });

        // Assert: the carrier's icon (2339) goes dim, and the flag owner's (2338) is untouched.
        let after_drop = world_states_seen(&mut fixture, onlooker);
        assert!(
            after_drop.contains(&(WS_WSG_FLAG_ALLIANCE, WSG_FLAG_ICON_INVISIBLE)),
            "a drop dims the dropper's own icon (2339): {after_drop:?}"
        );
        assert!(
            !after_drop
                .iter()
                .any(|(state, _)| *state == WS_WSG_FLAG_HORDE),
            "a drop never touches the other team's icon (2338): {after_drop:?}"
        );
    }

    /// A flag that returns home on its own drop timer writes no HUD state. Once the icons are keyed
    /// to the carrier's team (rather than the flag's owner, as the port had them), a blanket
    /// `INVISIBLE` on every `FlagReturned` would extinguish that team's carrier icon while one of
    /// its players is still holding the enemy flag — a regression the carrier-indexing fix would
    /// otherwise have introduced.
    ///
    /// Mutation: dropping the `actor != ObjectGuid::EMPTY` guard on the `FlagReturned` HUD write
    /// fails here.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp — only
    /// [`BattleGroundWS::ProcessDroppedFlagActions`]' own-flag arm touches `wsFlagHUDPickedUp`
    /// (`:297`); [`BattleGroundWS::RespawnDroppedFlag`] (`:125-146`) and
    /// [`BattleGroundWS::RespawnFlagAtBase`] (`:102-122`), which the `m_flagsDropTimer` expiry runs,
    /// set only `wsFlagPickedUp[]`.
    #[tokio::test]
    async fn a_timed_out_wsg_flag_return_leaves_the_other_teams_carrier_icon_alone() {
        // Arrange: both flags are out — alice (alliance) holds the horde flag, bob (horde) holds
        // the alliance flag — then alice dies and drops hers on the ground.
        let mut fixture = TestMap::new().with_map_id(489, 1);
        let alice = fixture.spawn_player(|player| player.race = 1);
        let bob = fixture.spawn_player(|player| player.race = 2);
        let onlooker = fixture.spawn_player(|player| player.race = 2);
        with_wsg(&mut fixture, |wsg, shared, world| {
            let taken = wsg
                .game
                .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
            wsg.apply_events(shared, world, alice, taken);
            let taken = wsg
                .game
                .touch_flag(bob, bg_wsg::Team::Horde, bg_wsg::Team::Alliance);
            wsg.apply_events(shared, world, bob, taken);
            let dropped = wsg.game.drop_flag(alice);
            wsg.apply_events(shared, world, alice, dropped);
        });
        let before = world_states_seen(&mut fixture, onlooker);
        assert!(
            before.contains(&(WS_WSG_FLAG_HORDE, WSG_FLAG_ICON_VISIBLE)),
            "bob's carrier icon is lit going in, so the assertion below cannot pass vacuously: \
             {before:?}"
        );

        // Act: the grounded horde flag's 10 s timer expires and it goes home by itself (no actor).
        with_wsg(&mut fixture, |wsg, shared, world| {
            let events = wsg.game.return_dropped(bg_wsg::Team::Horde);
            assert_eq!(
                events,
                vec![bg_wsg::WsgEvent::FlagReturned {
                    team: bg_wsg::Team::Horde
                }]
            );
            wsg.apply_events(shared, world, ObjectGuid::EMPTY, events);
        });

        // Assert: bob is still carrying the alliance flag, so nothing dimmed his icon.
        let after = world_states_seen(&mut fixture, onlooker);
        assert!(
            !after
                .iter()
                .any(|(state, _)| *state == WS_WSG_FLAG_HORDE || *state == WS_WSG_FLAG_ALLIANCE),
            "an unattended flag return writes no carrier-HUD state at all: {after:?}"
        );
    }

    /// A dropped flag that goes home on its drop timer plays the flag-respawn sound (8232) to
    /// everyone, for either team's flag, after its "placed at its base" line. The port sent only
    /// the line.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
    /// [`BattleGroundWS::RespawnDroppedFlag`] (:125-146) —
    /// `PlaySoundToAll(wsgFlagData[teamIdx][BG_WS_FLAG_ACTION_RESPAWN].soundId)`, which is
    /// `BG_WS_SOUND_FLAGS_RESPAWNED = 8232` for both teams (`BattleGroundWS.h:168,175`).
    #[tokio::test]
    async fn a_timed_out_wsg_flag_return_plays_the_respawn_sound() {
        for (carrier_race, carrier_team) in [(1, bg_wsg::Team::Alliance), (2, bg_wsg::Team::Horde)]
        {
            // Arrange: a carrier took the enemy flag and dropped it.
            let mut fixture = TestMap::new().with_map_id(489, 1);
            let carrier = fixture.spawn_player(|player| player.race = carrier_race);
            let onlooker = fixture.spawn_player(|player| player.race = 1);
            let flag = carrier_team.opposite();
            with_wsg(&mut fixture, |wsg, shared, world| {
                let taken = wsg.game.touch_flag(carrier, carrier_team, flag);
                wsg.apply_events(shared, world, carrier, taken);
                let dropped = wsg.game.drop_flag(carrier);
                wsg.apply_events(shared, world, carrier, dropped);
            });
            let _ = fixture.drain_packets(onlooker);

            // Act: its ground timer runs out and it goes home by itself.
            with_wsg(&mut fixture, |wsg, shared, world| {
                let events = wsg.game.return_dropped(flag);
                assert!(!events.is_empty(), "the flag was on the ground");
                wsg.apply_events(shared, world, ObjectGuid::EMPTY, events);
            });

            // Assert
            assert_eq!(
                sounds_heard(&mut fixture, onlooker),
                vec![WSG_SOUND_FLAGS_RESPAWNED],
                "everyone hears the {flag:?} flag respawn"
            );
        }
    }

    /// A flag capture plays the SCORING team's capture fanfare to everyone — 8173 for an alliance
    /// capture, 8213 for a horde one — and first strips the captor of every aura entering PvP
    /// cancels. The port played no capture sound at all and left those auras on the captor.
    ///
    /// Both teams score here, so indexing the sound by the captured flag's owner (`otherTeamIdx`)
    /// instead of the scorer's would swap the two ids and fail.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
    /// [`BattleGroundWS::ProcessPlayerFlagScoreEvent`] (:155-221) —
    /// `player->RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS)` (:162) and
    /// `PlaySoundToAll(wsgFlagData[teamIdx][BG_WS_FLAG_ACTION_CAPTURED].soundId)` (:181), against
    /// `BG_WS_SOUND_FLAG_CAPTURED_ALLIANCE = 8173` / `_HORDE = 8213` (`BattleGroundWS.h:46-47`).
    #[tokio::test]
    async fn a_wsg_capture_plays_the_scorers_fanfare_and_clears_pvp_cancelled_auras() {
        /// A self-applied inert aura that entering PvP cancels.
        const PVP_CANCELLED: u32 = 90_001;
        for (race, team, fanfare) in [
            (1, bg_wsg::Team::Alliance, 8173),
            (2, bg_wsg::Team::Horde, 8213),
        ] {
            // Arrange: a carrier of `team` holding the enemy flag, wearing an aura entering PvP
            // cancels, and an onlooker to hear the broadcast.
            let mut aura = crate::spells::SpellTemplate::test_zeroed();
            aura.id = PVP_CANCELLED;
            aura.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
            aura.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
            aura.implicit_target_a = [1, 0, 0]; // TARGET_UNIT_CASTER
            aura.aura_interrupt_flags =
                crate::world::aura_state::AURA_INTERRUPT_FLAG_PVP_ACTIVE_CANCELS;
            let mut fixture = TestMap::new().with_map_id(489, 1).with_spells([aura]);
            let carrier = fixture.spawn_player(|player| player.race = race);
            let onlooker = fixture.spawn_player(|player| player.race = 1);
            with_wsg(&mut fixture, |wsg, shared, world| {
                let taken = wsg.game.touch_flag(carrier, team, team.opposite());
                wsg.apply_events(shared, world, carrier, taken);
            });
            let template = fixture
                .map()
                .sim
                .spell_store
                .get(PVP_CANCELLED)
                .cloned()
                .expect("the aura was loaded");
            crate::world::aura_state::apply_spell_auras(
                fixture.map(),
                carrier,
                carrier,
                &template,
                0,
                crate::spells::ALL_EFFECTS,
            );
            let wears = |fixture: &mut TestMap| {
                fixture
                    .map()
                    .sim
                    .aura
                    .book
                    .of(carrier)
                    .iter()
                    .any(|aura| aura.spell == PVP_CANCELLED)
            };
            assert!(wears(&mut fixture), "the aura landed before the capture");
            let _ = fixture.drain_packets(onlooker);

            // Act: the carrier runs it home and caps.
            with_wsg(&mut fixture, |wsg, shared, world| {
                let events = wsg.game.try_capture(carrier, team);
                assert!(!events.is_empty(), "the capture produced events");
                wsg.apply_events(shared, world, carrier, events);
            });

            // Assert
            assert_eq!(
                sounds_heard(&mut fixture, onlooker),
                vec![fanfare],
                "everyone hears the {team:?} capture fanfare"
            );
            assert!(
                !wears(&mut fixture),
                "the capture cleared the aura entering PvP cancels"
            );
        }
    }

    /// A flag picked up off its base plays the pickup sound before the announcement; one picked up
    /// off the ground where a carrier dropped it announces first and plays the sound after. The
    /// port shared one arm for both and always played the sound first.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp
    /// [`BattleGroundWS::ProcessFlagPickUpFromBase`] (:252-276, `PlaySoundToAll` then
    /// `SendMessageToAll`) and [`BattleGroundWS::ProcessDroppedFlagActions`]' pickup arm (:306-324,
    /// `SendMessageToAll` then `PlaySoundToAll`).
    #[tokio::test]
    async fn a_dropped_wsg_flag_pickup_announces_before_its_sound() {
        /// The pickup's two broadcasts, in the order the onlooker received them.
        fn pickup_broadcasts(fixture: &mut TestMap, who: ObjectGuid) -> Vec<wire::ServerOpcode> {
            fixture
                .drain_packets(who)
                .into_iter()
                .filter_map(|out| match out {
                    crate::world::Outgoing::Packet { opcode, .. }
                        if opcode == wire::opcodes::SMSG_PLAY_SOUND
                            || opcode == wire::opcodes::SMSG_MESSAGECHAT =>
                    {
                        Some(opcode)
                    }
                    _ => None,
                })
                .collect()
        }
        // Arrange: alice (alliance) takes the horde flag off its base.
        let mut fixture = TestMap::new().with_map_id(489, 1);
        let alice = fixture.spawn_player(|player| player.race = 1);
        let onlooker = fixture.spawn_player(|player| player.race = 2);
        let _ = fixture.drain_packets(onlooker);
        with_wsg(&mut fixture, |wsg, shared, world| {
            let taken = wsg
                .game
                .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
            wsg.apply_events(shared, world, alice, taken);
        });
        assert_eq!(
            pickup_broadcasts(&mut fixture, onlooker),
            vec![
                wire::opcodes::SMSG_PLAY_SOUND,
                wire::opcodes::SMSG_MESSAGECHAT
            ],
            "a pickup off the base plays the sound first"
        );
        with_wsg(&mut fixture, |wsg, shared, world| {
            let dropped = wsg.game.drop_flag(alice);
            wsg.apply_events(shared, world, alice, dropped);
        });
        let _ = fixture.drain_packets(onlooker);

        // Act: she takes it up again off the ground.
        with_wsg(&mut fixture, |wsg, shared, world| {
            let taken = wsg
                .game
                .touch_flag(alice, bg_wsg::Team::Alliance, bg_wsg::Team::Horde);
            assert!(
                matches!(
                    taken.as_slice(),
                    [bg_wsg::WsgEvent::FlagTaken {
                        from_ground: true,
                        ..
                    }]
                ),
                "the second pickup is off the ground: {taken:?}"
            );
            wsg.apply_events(shared, world, alice, taken);
        });

        // Assert
        assert_eq!(
            pickup_broadcasts(&mut fixture, onlooker),
            vec![
                wire::opcodes::SMSG_MESSAGECHAT,
                wire::opcodes::SMSG_PLAY_SOUND
            ],
            "a pickup off the ground announces first"
        );
    }

    /// A finished Warsong Gulch pays both teams its map-completion bonus — two kills' worth, four on
    /// the Call to Arms weekend — on top of the winners' win bonus. Upstream sets
    /// `m_honorEndKills` in `Reset` and never pays it: `UPSTREAM_BUGS.md` (Warsong Gulch never
    /// pays its map-completion honor).
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundWS.cpp `BattleGroundWS::Reset` (:530) /
    /// `BattleGroundWS::EndBattleGround` (:539-545); the paid form is
    /// `BattleGroundAB::EndBattleGround`'s "complete `map_end` rewards (even if no team wins)".
    #[tokio::test]
    async fn a_finished_warsong_gulch_pays_both_teams_the_map_completion_bonus() {
        /// The bonus honor the losing alliance player is booked for when the horde wins.
        fn losers_bonus_honor(weekend: bool) -> u32 {
            let mut fixture = TestMap::new().with_map_id(489, 1);
            let silverwing = fixture.spawn_player(|player| player.race = 1);
            fixture
                .map()
                .with_battleground(|bg, world| {
                    let BgState { shared, mode } = bg;
                    shared.weekend = Some(weekend);
                    shared.end_premature(
                        world,
                        mode,
                        bg::BattlegroundType::WarsongGulch,
                        Some(bg_wsg::Team::Horde),
                    );
                    shared
                        .scores
                        .get(&silverwing)
                        .map_or(0, |score| score.bonus_honor)
                })
                .expect("the fixture was built on a battleground map")
        }

        for (weekend, kills) in [(false, 2), (true, 4)] {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "bonus honor is small and non-negative; this mirrors wsg_reward_team"
            )]
            let expected = honor::hk_honor_at_level(WSG_HONOR_LEVEL, kills).round() as u32;
            assert_ne!(expected, 0, "the bonus is visible at level 60");
            assert_eq!(
                losers_bonus_honor(weekend),
                expected,
                "the losers are paid {kills} kills' worth for completing the map (weekend: \
                 {weekend})"
            );
        }
    }

    /// The Alterac Valley map-completion bonus is a bonus-honor **kill count**, run through
    /// `GetBonusHonorFromKill` like every other AV award — not a raw honor amount. The port used to
    /// pay the raw 4, replicating what it had recorded as a suspected upstream bug; upstream has
    /// since confirmed the bug and fixed it, so the suspicion is retracted here.
    ///
    /// Only observable during the AV Call to Arms weekend: `BG_AV_KILL_MAP_COMPLETE` is 0 and the
    /// award is skipped entirely off-weekend, which is why the assertion is a weekend-minus-normal
    /// difference — everything else in `EndBattleGround`'s bonus loop is identical between the two.
    ///
    /// Mutation: paying `av_reward_honor_amount(.., map_complete as f32)` again makes the delta 4
    /// and fails here.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// [`BattleGroundAV::EndBattleGround`] `:413-417` —
    /// `RewardHonorToTeam(GetBonusHonorFromKill(m_honorMapComplete), ALLIANCE|HORDE)`.
    #[tokio::test]
    async fn the_av_map_completion_bonus_pays_kill_equivalents_not_raw_honor() {
        /// The bonus honor one alliance player is booked for when an otherwise-untouched Alterac
        /// Valley ends, with the Call to Arms weekend on or off.
        fn end_of_match_bonus_honor(weekend: bool) -> u32 {
            let mut fixture = TestMap::new().with_map_id(30, 1);
            let stormpike = fixture.spawn_player(|player| player.race = 1);
            fixture
                .map()
                .with_battleground(|bg, world| {
                    let BgState { shared, mode } = bg;
                    shared.weekend = Some(weekend);
                    let BgMode::Av(av) = mode else {
                        unreachable!("the fixture was built on map 30")
                    };
                    av.award_end_bonuses(shared, world);
                    shared
                        .scores
                        .get(&stormpike)
                        .map_or(0, |score| score.bonus_honor)
                })
                .expect("the fixture was built on a battleground map")
        }

        // Act: the same untouched match ended off-weekend and on-weekend. The surviving-tower and
        // captain bonuses are weekend-independent kill counts, so the difference is exactly the
        // map-completion pay.
        let normal = end_of_match_bonus_honor(false);
        let holiday = end_of_match_bonus_honor(true);
        let paid = holiday - normal;

        // Assert: four kills' worth at level 60, not the raw 4.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "bonus honor is small and non-negative; this mirrors av_reward_honor_amount"
        )]
        let expected =
            honor::hk_honor_at_level(AV_HONOR_LEVEL, AV_HONOR_MAP_COMPLETE_WEEKEND).round() as u32;
        assert_eq!(
            paid, expected,
            "completing the map pays GetBonusHonorFromKill(4), not 4 honor"
        );
        assert_ne!(
            paid, AV_HONOR_MAP_COMPLETE_WEEKEND,
            "the raw-amount payment is what upstream fixed; it must not come back"
        );
    }

    /// Which node the port's own `creature_battleground` reading calls a base's staff. Arathi Basin
    /// keys `event1` on the node and `event2` on its ownership state, and both factions' spirit
    /// guides are spawned at every node in the DB — only the *active* event's is on the field.
    ///
    /// This is the load-bearing pin for the whole spawn-event mechanism, because the port's
    /// spirit-healer flow keys on a real spirit-guide guid: with the events inert, a player at the
    /// Stables can see (and click) the enemy faction's guide.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAB.cpp `BattleGroundAB::DoUpdateBanner`
    /// → `BattleGround::SpawnEvent(node, status, true)` ("will automatically despawn other events")
    #[tokio::test]
    async fn an_arathi_basin_node_fields_only_its_owners_spirit_guide() {
        /// Arathi Basin.
        const ARATHI_BASIN: u32 = 529;
        /// `creature_template` 13116 / 13117 — the two guides `creature_battleground` pairs at every
        /// AB node (`event2` 3 = alliance-occupied, 4 = horde-occupied).
        const ALLIANCE_SPIRIT_GUIDE: u32 = 13116;
        const HORDE_SPIRIT_GUIDE: u32 = 13117;
        /// `BG_AB_NODE_STABLES`.
        const STABLES: u8 = 0;

        // Arrange — the Stables' two spirit guides, spawned side by side exactly as the DB has them.
        let mut fixture = TestMap::new().with_map_id(ARATHI_BASIN, 1);
        let alliance_guide = fixture.spawn_creature(|creature| {
            creature.entry = ALLIANCE_SPIRIT_GUIDE;
        });
        let horde_guide = fixture.spawn_creature(|creature| {
            creature.entry = HORDE_SPIRIT_GUIDE;
        });
        for guid in [alliance_guide, horde_guide] {
            fixture
                .map()
                .sim
                .spawns
                .creature_guids
                .insert(guid.counter(), guid);
        }
        let on_field =
            |fixture: &mut TestMap, guid: ObjectGuid| fixture.map().sim.map.get(guid).is_some();

        // Act 1 — the match opens and `creature_battleground` is registered against it.
        fixture.map().with_battleground(|bg, world| {
            bg.seed_initial_spawn_events();
            bg.shared
                .events
                .register(world, alliance_guide.counter(), STABLES, 3);
            bg.shared
                .events
                .register(world, horde_guide.counter(), STABLES, 4);
        });

        // Assert — every AB node starts neutral, so neither guide is standing there.
        assert!(
            !on_field(&mut fixture, alliance_guide) && !on_field(&mut fixture, horde_guide),
            "a neutral node fields no spirit guide at all"
        );

        // Act 2 — the Alliance takes the Stables.
        fixture.map().with_battleground(|bg, world| {
            let event2 = super::ab_event2(bg_ab::NodeStatus::Occupied(bg_wsg::Team::Alliance));
            bg.shared
                .events
                .spawn_event(world, STABLES, event2, true, Instant::now().into());
        });

        // Assert — the Alliance guide, and only the Alliance guide.
        assert!(
            on_field(&mut fixture, alliance_guide),
            "an Alliance-held node fields the Alliance spirit guide"
        );
        assert!(
            !on_field(&mut fixture, horde_guide),
            "…and not the Horde's, which is the whole point of the event table"
        );

        // Act 3 — the Horde takes it back.
        fixture.map().with_battleground(|bg, world| {
            let event2 = super::ab_event2(bg_ab::NodeStatus::Occupied(bg_wsg::Team::Horde));
            bg.shared
                .events
                .spawn_event(world, STABLES, event2, true, Instant::now().into());
        });

        // Assert — the guides have swapped, not accumulated.
        assert!(
            on_field(&mut fixture, horde_guide),
            "a Horde-held node fields the Horde spirit guide"
        );
        assert!(
            !on_field(&mut fixture, alliance_guide),
            "the previous owner's guide is despawned by the swap, never left standing"
        );
    }

    /// Alterac Valley seeds its opening events from each node's default owner, so the guide standing
    /// at a graveyard at the pull is that node's owner's — and the other faction's, spawned at the
    /// same graveyard in the DB, is not on the field. Its graveyard guards are a second family
    /// (`BG_AV_MAX_NODES + node`) keyed on the owner and on the armour-scrap rank, which is zero for
    /// both teams at the pull because `Reset` zeroes `m_teamQuestStatus`.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp `BattleGroundAV::InitializeNode`
    #[tokio::test]
    async fn alterac_valley_opens_with_each_nodes_default_owners_events() {
        /// Alterac Valley.
        const ALTERAC_VALLEY: u32 = 30;
        /// `BG_AV_MAX_NODES`, the offset of the graveyard-guard families.
        const GRAVE_DEFENDERS: u8 = super::AV_EVENT_GRAVE_DEFENDERS;

        let mut fixture = TestMap::new().with_map_id(ALTERAC_VALLEY, 1);
        let seeded = fixture
            .map()
            .with_battleground(|bg, _world| {
                bg.seed_initial_spawn_events();
                bg_av::AvNode::ALL
                    .iter()
                    .map(|node| {
                        let family = u8::try_from(node.index()).unwrap_or(0);
                        (
                            *node,
                            bg.shared.events.active_event(family),
                            bg.shared.events.active_event(GRAVE_DEFENDERS + family),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .expect("map 30 instance 1 is a battleground");

        for (node, node_event, guard_event) in seeded {
            let owner = node.initial_owner();
            assert_eq!(
                node_event,
                Some(super::av_event2(owner, false)),
                "{node:?} opens CONTROLLED by its default owner"
            );
            // The Alliance guide's event is 1 and the Horde's is 3; exactly one can be active.
            if let Some(other) = owner {
                let enemy = match other {
                    bg_wsg::Team::Alliance => bg_wsg::Team::Horde,
                    bg_wsg::Team::Horde => bg_wsg::Team::Alliance,
                };
                assert_ne!(
                    node_event,
                    Some(super::av_event2(Some(enemy), false)),
                    "{node:?} must not field the enemy faction's spirit guide"
                );
            }
            if node.is_tower() {
                assert_eq!(
                    guard_event, None,
                    "{node:?} is a tower: it has no graveyard guards"
                );
            } else {
                assert_eq!(
                    guard_event,
                    Some(super::bg_team_index(owner) * super::AV_EVENT_MAX_GRAVETYPES),
                    "{node:?} opens with its owner's tier-0 graveyard guards"
                );
            }
        }
    }

    /// A graveyard's guard detail is keyed on its owner AND on how many armour scraps that owner has
    /// handed in: at the 25th turn-in every graveyard the team controls swaps its Defenders for
    /// Seasoned Defenders, and the enemy's graveyards — a different team's counter — do not move.
    /// The four ranks are four distinct `creature_battleground` sets per graveyard per team, so the
    /// rank is not cosmetic: it is which creatures are standing there.
    ///
    /// This is the whole reason `m_teamQuestStatus` exists. Nothing in the reference ever calls
    /// `HandleQuestComplete` (filed as U15), so there the rank is stuck at 0 forever; here the
    /// turn-in path drives it.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// `BattleGroundAV::HandleQuestComplete` (the scrap arm) → `BattleGroundAV::PopulateNode`
    /// (`graveDefenderType`)
    #[tokio::test]
    async fn armour_scrap_turn_ins_upgrade_only_the_handing_in_teams_graveyard_guards() {
        /// Alterac Valley.
        const ALTERAC_VALLEY: u32 = 30;
        /// `BG_AV_MAX_NODES`, the offset of the graveyard-guard families.
        const GRAVE_DEFENDERS: u8 = super::AV_EVENT_GRAVE_DEFENDERS;
        /// "Armor Scraps" — the Alliance turn-in, worth 20 scraps. upstream:
        /// `BG_AV_QUEST_ARMOR_SCRAPS_A`.
        const ARMOR_SCRAPS_ALLIANCE: u32 = 7223;

        /// The live guard event of every graveyard, paired with the node it stands at.
        fn guard_events(fixture: &mut TestMap) -> Vec<(bg_av::AvNode, Option<u8>)> {
            fixture
                .map()
                .with_battleground(|bg, _world| {
                    bg_av::AvNode::ALL
                        .into_iter()
                        .filter(|node| !node.is_tower())
                        .map(|node| {
                            let family = u8::try_from(node.index()).unwrap_or(0);
                            (
                                node,
                                bg.shared.events.active_event(GRAVE_DEFENDERS + family),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .expect("map 30 instance 1 is a battleground")
        }

        /// Hands `count` armour-scrap quests in for `who`.
        fn turn_in(fixture: &mut TestMap, who: shared::ObjectGuid, count: u32) {
            for _ in 0..count {
                fixture.map().with_battleground(|bg, world| {
                    bg.handle_quest_complete(world, who, ARMOR_SCRAPS_ALLIANCE);
                });
            }
        }

        // Arrange: a live match (past the warmup) with one Alliance player to hand quests in.
        let mut fixture = TestMap::new().with_map_id(ALTERAC_VALLEY, 1);
        let human = fixture.spawn_player(|p| p.race = 1);
        fixture.map().with_battleground(|bg, _world| {
            bg.seed_initial_spawn_events();
            bg.shared.warmup = None;
        });

        // Act 1 — 24 turn-ins: 480 scraps, one short of the first rank.
        turn_in(&mut fixture, human, 24);

        // Assert: nothing has moved; every graveyard still fields its owner's rank-0 guards.
        for (node, guards) in guard_events(&mut fixture) {
            assert_eq!(
                guards,
                Some(super::bg_team_index(node.initial_owner()) * super::AV_EVENT_MAX_GRAVETYPES),
                "{node:?} keeps rank-0 guards below 500 scraps"
            );
        }

        // Act 2 — the 25th turn-in crosses 500.
        turn_in(&mut fixture, human, 1);

        // Assert: the Alliance's graveyards stepped up one rank; the Horde's did not, and neutral
        // Snowfall — owned by nobody — has no guard event at all to move.
        for (node, guards) in guard_events(&mut fixture) {
            let expected = match node.initial_owner() {
                Some(bg_wsg::Team::Alliance) => {
                    super::bg_team_index(Some(bg_wsg::Team::Alliance))
                        * super::AV_EVENT_MAX_GRAVETYPES
                        + 1
                }
                owner => super::bg_team_index(owner) * super::AV_EVENT_MAX_GRAVETYPES,
            };
            assert_eq!(
                guards,
                Some(expected),
                "{node:?} guards follow the OWNING team's scrap count, nobody else's"
            );
        }
    }

    /// A turn-in only counts while the match is being fought. Upstream's `HandleQuestComplete`
    /// leaves on `GetStatus() != STATUS_IN_PROGRESS`, so scraps handed in during the two-minute
    /// start countdown — or after the final whistle, while the scoreboard lingers — are not booked
    /// and cannot upgrade anything.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundAV.cpp
    /// `BattleGroundAV::HandleQuestComplete` (`if (GetStatus() != STATUS_IN_PROGRESS) return;`)
    #[tokio::test]
    async fn a_turn_in_outside_a_running_match_books_nothing() {
        /// Alterac Valley.
        const ALTERAC_VALLEY: u32 = 30;
        /// "Armor Scraps" — the Alliance turn-in. upstream: `BG_AV_QUEST_ARMOR_SCRAPS_A`.
        const ARMOR_SCRAPS_ALLIANCE: u32 = 7223;

        // Arrange: a fresh match, still inside its start-delay warmup.
        let mut fixture = TestMap::new().with_map_id(ALTERAC_VALLEY, 1);
        let human = fixture.spawn_player(|p| p.race = 1);

        // Act: 25 turn-ins during the countdown — enough to cross a rank if any of them counted.
        let during_warmup = fixture
            .map()
            .with_battleground(|bg, world| {
                for _ in 0..25 {
                    bg.handle_quest_complete(world, human, ARMOR_SCRAPS_ALLIANCE);
                }
                let BgMode::Av(av) = &bg.mode else {
                    panic!("map 30 runs Alterac Valley");
                };
                av.game.quest_status(bg_wsg::Team::Alliance)[0]
            })
            .expect("map 30 instance 1 is a battleground");

        // Assert
        assert_eq!(during_warmup, 0, "the doors are still shut: nothing counts");
    }

    /// When a five-minute offline hold finally lapses unclaimed the participant is gone for good,
    /// and the side whose slot they were holding is told so with `SMSG_BATTLEGROUND_PLAYER_LEFT` —
    /// otherwise the client's battleground score frame lists a name that left five minutes ago until
    /// the final whistle.
    ///
    /// Own team only, and the packet carries the departed player's bare guid. The subject is offline
    /// by definition here, so the team comes from the hold rather than from the player object.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGround.cpp — `BattleGround::Update`'s
    /// offline-queue expiry → `RemovePlayerAtLeave(guid, true, true)` →
    /// `BuildPlayerLeftBattleGroundPacket` + `SendPacketToTeam(team, data, player, false)`
    #[tokio::test]
    async fn an_expiring_offline_hold_tells_the_held_side_that_the_player_left() {
        /// Warsong Gulch.
        const WARSONG_GULCH: u32 = 489;

        // Arrange: a match with two Alliance players and one Horde player still fighting, and a
        // third Alliance character whose hold has just run out (offline — not on the map at all).
        let mut fixture = TestMap::new().with_map_id(WARSONG_GULCH, 1);
        let ally_one = fixture.spawn_player(|p| p.race = 1);
        let ally_two = fixture.spawn_player(|p| p.race = 4);
        let orc = fixture.spawn_player(|p| p.race = 2);
        let departed = shared::ObjectGuid::from_high_counter(shared::HighGuid::Player, 9001);
        for who in [ally_one, ally_two, orc] {
            fixture.drain_packets(who);
        }

        // Act
        let mut shared = shared_in_phase(false, false);
        shared.roster.insert(
            departed,
            super::BgRosterPlayer {
                team: bg_wsg::Team::Alliance,
                queue_slot: 0,
                client_instance_id: 1,
            },
        );
        super::bg_offline_hold_expired(&mut shared, fixture.map(), departed, true);
        assert!(!shared.roster.contains_key(&departed));

        // Assert: both Alliance players hear it, once each, carrying the departed guid…
        let (_, body) = wire::server::bg::player_left(departed.raw());
        for who in [ally_one, ally_two] {
            let notices: Vec<Vec<u8>> = fixture
                .drain_packets(who)
                .into_iter()
                .filter_map(|out| match out {
                    crate::world::Outgoing::Packet { opcode, body }
                        if opcode == wire::opcodes::SMSG_BATTLEGROUND_PLAYER_LEFT =>
                    {
                        Some(body)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                notices,
                vec![body.clone()],
                "an Alliance team-mate is told exactly once that the held slot's owner left"
            );
        }
        // …and the Horde does not: upstream sends to the departing player's team only.
        assert!(
            !fixture
                .sent_opcodes(orc)
                .contains(&wire::opcodes::SMSG_BATTLEGROUND_PLAYER_LEFT),
            "the enemy team never sees the other side's roster notices"
        );
    }

    /// The monster-yell lines a player was sent, oldest first.
    fn monster_yells_heard(fixture: &mut TestMap, who: shared::ObjectGuid) -> Vec<String> {
        fixture
            .drain_packets(who)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_MESSAGECHAT =>
                {
                    wire::server::chat::read_chat_line(&body)
                        .ok()
                        .map(|line| line.message)
                }
                _ => None,
            })
            .collect()
    }

    /// A status poll during the two-minute post-match linger reports the instance, the live
    /// countdown and the match age, not the zeroes of a match that is gone.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp:551 —
    /// `BuildBattleGroundStatusPacket(data, bg, ..., bg->GetClientInstanceId(), ..., i,
    /// STATUS_IN_PROGRESS, bg->GetEndTime(), bg->GetStartTime())`; `m_endTime = TIME_TO_AUTOREMOVE`
    /// at `EndBattleGround` (BattleGround.cpp:755) counts down (:433-436); BattleGroundMgr.cpp:115-117
    /// writes time1 then time2. vmangos BattleGroundHandler.cpp:547 agrees.
    /// Derivation (WSG, slot 0, client instance 3, formed 600 s ago, ended 30 s ago):
    /// 00000000 | E9010000 | 00 | 03000000 | 03000000 | time1 = 120000-30000 = 90000 (905F0100) |
    /// time2 = 600000 (C0270900). The time words are checked within a 2 s tolerance.
    #[test]
    fn a_status_poll_during_the_linger_reports_the_auto_leave_countdown() {
        let (session, mut rx) = crate::session_channel::session_channel(0, "client");
        let mut entry = online_entry(false, 489, 77);
        entry.session = session;
        let player = ObjectGuid::from_high_counter(shared::HighGuid::Player, 5);
        let online = HashMap::from([(player, entry)]);
        // BattlegroundEnded has already taken instance 77 out of the free-slot queue.
        let free_slots: HashMap<u32, bg::RunningBattleground> = HashMap::new();
        let now = Instant::now();
        let lingering = HashMap::from([(
            77,
            (
                bg::RunningBattleground {
                    bg_type: bg::BattlegroundType::WarsongGulch,
                    bracket: 0,
                    client_instance_id: 3,
                    formed_at: now.checked_sub(Duration::from_secs(600)).expect("uptime"),
                },
                now.checked_sub(Duration::from_secs(30)).expect("uptime"),
            ),
        )]);

        super::poll_battleground_status(
            &bg::BgQueue::new(),
            &online,
            &[],
            &free_slots,
            &lingering,
            player,
        );

        let body = std::iter::from_fn(|| rx.try_recv().ok())
            .find_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_BATTLEFIELD_STATUS =>
                {
                    Some(body)
                }
                _ => None,
            })
            .expect("the poll answers with SMSG_BATTLEFIELD_STATUS");
        assert_eq!(body.len(), 25);
        assert_eq!(
            body.get(..17).expect("header"),
            [
                0x00, 0x00, 0x00, 0x00, 0xE9, 0x01, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x03,
                0x00, 0x00, 0x00
            ],
            "slot 0, map 489, the unknown u8, client instance 3, STATUS_IN_PROGRESS"
        );
        let word = |at: usize| {
            u32::from_le_bytes(
                body.get(at..at + 4)
                    .expect("word")
                    .try_into()
                    .expect("four bytes"),
            )
        };
        let auto_leave = word(17);
        let since_start = word(21);
        assert!(
            (88_000..=90_000).contains(&auto_leave),
            "auto-leave is the remaining linger (~90000), got {auto_leave}"
        );
        assert!(
            (600_000..=602_000).contains(&since_start),
            "since-start is the match age (~600000), got {since_start}"
        );
    }

    /// Turning AFK inside a battleground removes the player from it (non-GMs only); turning DND,
    /// or AFK in the open world, does not.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ToggleAFK` — `if (isAFK() &&
    /// InBattleGround() && !IsGameMaster()) LeaveBattleground();`
    #[tokio::test]
    async fn going_afk_inside_a_battleground_leaves_it() {
        let mut fixture = TestMap::new().with_map_id(489, 1);
        let afk = fixture.spawn_player(|_| {});
        let dnd = fixture.spawn_player(|_| {});
        let gm = fixture.spawn_player(|_| {});
        fixture.map().sim.gm.mode.insert(gm);

        fixture.map().set_away(afk, false, "");
        fixture.map().set_away(dnd, true, "");
        fixture.map().set_away(gm, false, "");

        let leaving = &fixture.map().sim.far_teleports;
        assert!(leaving.contains(&afk), "the AFK player is sent out");
        assert!(
            !leaving.contains(&dnd),
            "DND does not leave the battleground"
        );
        assert!(!leaving.contains(&gm), "a GM may idle in a battleground");

        let mut open_world = TestMap::new();
        let idler = open_world.spawn_player(|_| {});
        open_world.map().set_away(idler, false, "");
        assert!(
            !open_world.map().sim.far_teleports.contains(&idler),
            "AFK outside a battleground moves nobody"
        );
    }

    /// s2-02: the `CMSG_BATTLEFIELD_LIST` answer (PvP frame, no NPC) carries the REQUESTER's own
    /// guid as the battlemaster.
    ///
    /// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp:353-356 —
    /// `masterGuid = _player->GetObjectGuid()` handed to `BuildBattleGroundListPacket`, which writes
    /// `data << guid` first (BattleGroundQueue.cpp:1176); vmangos BattleGroundHandler.cpp:358 agrees.
    /// Derivation for WSG with no running instances: u64 guid LE | u32 489 = E9 01 00 00 |
    /// u8 0 (min level offset) | u32 count 0.
    #[tokio::test]
    async fn s2_02_battlefield_list_from_the_pvp_frame_names_the_requester_as_battlemaster() {
        let mut fixture = TestMap::new();
        let player = fixture.spawn_player(|p| p.race = 1);
        fixture.drain_world_commands();

        fixture.map().send_battlefield_list(player, 489);

        let commands = fixture.drain_world_commands();
        let [
            crate::world::WorldCommand::Battleground {
                player: who,
                request:
                    bg::BgRequest::List {
                        bg_type,
                        battlemaster_guid,
                        battlemaster_hello: false,
                    },
            },
        ] = commands.as_slice()
        else {
            panic!("expected exactly one battleground list request");
        };
        assert_eq!(*who, player);
        let (_, body) =
            wire::server::bg::battlefield_list(*battlemaster_guid, bg_type.map_id(), &[]);
        let mut want = player.raw().to_le_bytes().to_vec();
        want.extend_from_slice(&[0xE9, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            body, want,
            "the leading u64 is the requesting player's guid"
        );
    }
}
