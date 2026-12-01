//! Per-map dungeon/raid instance state, extracted from [`MapState`](super::MapState).
//!
//! The binding/completion state a dungeon or raid instance carries. Default on a continent or a
//! battleground (both leave it untouched). This is the `Dungeon` payload for the coming `MapKind`
//! sum type, grouped off `MapState` the same way `BgState` and `OutdoorPvpState` were. Note the
//! instance *identity* (`instance_id`) and the optional `map_script` stay on `MapState` — they are
//! cross-kind concerns, not dungeon-binding state.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use db::PgPool;
use shared::ObjectGuid;
use tokio::sync::mpsc;

use super::{
    Entity, InstanceManager, MapCommand, MapHandle, MapState, OnlinePlayer, WorldCommand, now_unix,
    send_raw_to,
};
use crate::config::ServerConfig;
use crate::entities;
use crate::groups;

/// A dungeon/raid instance's binding + completion state.
#[derive(Default)]
pub(crate) struct InstanceState {
    /// This instance's completed-encounter bitmask. Set as bosses fall and persisted to
    /// `instance.encounters_mask` for a saved raid. upstream: `DungeonPersistentState`'s
    /// `m_completedEncountersMask`.
    pub(crate) encounters_mask: u32,
    /// Players this raid copy has already perm-bound (via a binding-boss kill). Mirrors the
    /// `InstancePlayerBind::perm` flag the reference consults so a *second* binding boss (or a
    /// re-kill of the same boss) does not re-bind and re-announce "You are now saved to this
    /// instance" to a player who is already saved. Task-lived, matching this instance copy's
    /// lifetime. upstream: `DungeonMap::PermBindAllPlayers`'s `if (!bind || !bind->perm)` gate.
    pub(crate) perm_bound_players: HashSet<ObjectGuid>,
}

impl InstanceState {
    /// Marks any dungeon encounter that `(credit_type, credit_entry)` completes on this map: sets its
    /// mask bit and, for a saved raid, persists the mask. A no-op off the credit table or when the
    /// bits are already set. upstream: `DungeonPersistentState::UpdateEncounterState`.
    pub(crate) fn update_encounter_state(
        &mut self,
        world: &mut MapState,
        credit_type: u8,
        credit_entry: u32,
    ) {
        let bits =
            world
                .sim
                .encounter_store
                .completed_bits(credit_type, credit_entry, world.sim.map_id);
        if bits == 0 {
            return;
        }
        if self.encounters_mask & bits == bits {
            return;
        }
        self.encounters_mask |= bits;
        let mask = self.encounters_mask;
        if world.sim.instance_id != 0 {
            let (pool, instance_id) = (world.sim.pool.clone(), world.sim.instance_id);
            crate::persist::submit(u64::from(instance_id), async move {
                if let Err(err) =
                    crate::entities::save_encounters_mask(&pool, instance_id, mask).await
                {
                    tracing::error!(instance_id, ?err, "could not persist encounters mask");
                }
            });
        }
    }

    /// Perm-binds `player` to this instance copy, returning whether it was a *new* bind (`false` when
    /// the player was already permanently bound, so the caller must not re-announce the save).
    /// upstream: the `if (!bind || !bind->perm)` gate in `DungeonMap::PermBindAllPlayers`.
    pub(crate) fn perm_bind(&mut self, player: ObjectGuid) -> bool {
        self.perm_bound_players.insert(player)
    }
}

// ---------------------------------------------------------------------------
// Instance-lifecycle orchestration free functions relocated verbatim from `super`
// (world.rs).
// ---------------------------------------------------------------------------

/// How a login's requested instance resolves: a fixed id, or "allocate a fresh one".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstanceResolution {
    /// Use this exact instance id (0 = the continent/world map).
    Fixed(u32),
    /// Allocate a fresh instance id from the [`InstanceManager`].
    Fresh,
}

/// Resolves a player's requested `instance_id` (the transient [`entities::Player::instance_id`])
/// against the target map's `instance_type` (0 continent / 1 dungeon / 2 raid / 3 BG):
/// `None`/`Some(0)` is the continent (id 0); a [`entities::FRESH_INSTANCE`] request on an
/// instanceable map asks for a fresh allocation, but on a continent is clamped to 0; a concrete id
/// passes through ONLY for an instanceable map — on a continent it too clamps to 0. upstream: the
/// instance-id selection in `Map::CreateInstance`/`Player::TeleportTo`.
pub(crate) fn resolve_instance_id(
    requested: Option<u32>,
    instance_type: Option<u32>,
) -> InstanceResolution {
    // A continent (or an unknown map) has exactly ONE copy — instance 0.
    let instanceable = instance_type.is_some_and(|kind| kind != 0);
    match requested {
        None | Some(0) => InstanceResolution::Fixed(0),
        Some(entities::FRESH_INSTANCE) => {
            if instanceable {
                InstanceResolution::Fresh
            } else {
                InstanceResolution::Fixed(0)
            }
        }
        // A concrete saved id is honoured ONLY for a truly instanceable map (dungeon/raid re-entry,
        // raid binding). On a CONTINENT a stale non-zero id — e.g. left over from a dungeon the
        // character was relocated out of without its id cleared — must clamp to 0, or the character
        // logs onto a phantom continent copy the real world never runs on: no transports (so a
        // follower can never cross-continent to its master), isolated from every other player on the
        // real copy, and mis-typed as `MapKind::Dungeon`. This is what stranded whole grouped bot
        // parties on `instance 1` of a continent, unable to follow or board a zeppelin.
        Some(id) if instanceable => InstanceResolution::Fixed(id),
        Some(_) => InstanceResolution::Fixed(0),
    }
}

/// How long a character may stay logged out before a relog inside an instance is pushed back to
/// that instance's entrance, however intact its binding. upstream: the `15 * MINUTE` literal in
/// `Player::LoadFromDB`'s instance-relocate arm.
pub(crate) const RELOCATE_AFTER_OFFLINE_SECS: i64 = 15 * 60;

/// What a login inside an instance copy does with the character's saved position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelogInstance {
    /// Leave them exactly where they logged out, in the copy they were bound to.
    Stay,
    /// Move them to the instance's entrance — still on the instance map, just inside the door —
    /// keeping the copy they are still bound to. upstream: the `time_diff > 15 * MINUTE` arm with a
    /// live `state`.
    ResumeAtEntrance,
    /// Move them to the instance's entrance in a *freshly allocated* copy: the binding is gone, so
    /// there is nothing to rejoin. upstream: the `!state` arm, where `Map::CreateMap` builds a new
    /// instance around the relocated player.
    FreshCopyAtEntrance,
}

/// Resolves a login inside an instance copy, given whether the character's binding to that copy
/// survived and how long they were logged out.
///
/// Note this is deliberately NOT "is the copy still loaded in memory": an empty copy lingers for
/// `Instance.UnloadDelay` (30 min by default), which is longer than the reference's 15-minute
/// window, so keying off liveness alone let a character resume deep inside a dungeon they had been
/// away from for half an hour. upstream: `Player::LoadFromDB` —
/// `if (GetInstanceId() && (!state || time_diff > 15 * MINUTE)) Relocate(GetMapEntranceTrigger(...))`.
pub(crate) fn relog_instance_action(bound: bool, offline_secs: i64) -> RelogInstance {
    if !bound {
        RelogInstance::FreshCopyAtEntrance
    } else if offline_secs > RELOCATE_AFTER_OFFLINE_SECS {
        RelogInstance::ResumeAtEntrance
    } else {
        RelogInstance::Stay
    }
}

/// What a character's saved position and instance id become when they log in inside an instance
/// copy. `Stay` yields the saved values unchanged, so the caller can apply this unconditionally.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelogRelocation {
    /// Where the character is placed.
    pub position: super::Position,
    /// The copy they should land in: the one they logged out of, or [`entities::FRESH_INSTANCE`]
    /// when its binding is gone and a new copy must be built around them.
    pub instance_id: Option<u32>,
}

/// The registry state [`resolve_relog_relocation`] reads. Grouped because it is the login path's
/// whole instance world — a parameter list of eight borrows would say the same thing at every call.
pub(crate) struct RelogContext<'a> {
    /// The world content pool, for the saved-raid bind lookup.
    pub pool: &'a PgPool,
    /// `Map.dbc`, for "is the saved map instanceable at all".
    pub dbc: &'a dbc::Dbc,
    /// `Instance.DisableRelocate` lives here.
    pub config: &'a ServerConfig,
    /// Each instanceable map's own entrance trigger — the arrival side of the door, requirement
    /// fields and all.
    pub map_entrance_triggers: &'a HashMap<u32, entities::AreaTriggerTeleport>,
    /// Group membership, for the group-shared bind half of the resolution.
    pub groups: &'a groups::GroupRegistry,
}

/// Resolves where a character who logged out inside an instance copy comes back: they resume exactly
/// where they stood only while their binding to that copy is intact AND they have been gone less
/// than the reference's 15-minute window; otherwise they are moved to that instance's own entrance —
/// the arrival spot just inside the door, still on the instance map.
///
/// Upstream relocates coordinates only, so a long relog resumes at the entry point rather than being
/// ejected to the continent, and this applies to raids as much as 5-mans: a perm bind outlives the
/// relocation, so walking back in returns the player to their locked copy.
///
/// Idempotent: re-running it on its own output yields the same answer (`Stay` → `Stay`;
/// `ResumeAtEntrance` → the same entrance; `FreshCopyAtEntrance` → skipped by the
/// `saved != FRESH_INSTANCE` guard), so the login path may evaluate it twice — once for the session,
/// which must know the destination before it builds the enter-world burst, and once in the registry.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::LoadFromDB`]
/// (`if (GetInstanceId() && (!state || time_diff > 15 * MINUTE))
/// Relocate(GetMapEntranceTrigger(GetMapId()))`, gated on `CONFIG_BOOL_DISABLE_INSTANCE_RELOCATE`)
pub(crate) async fn resolve_relog_relocation(
    ctx: RelogContext<'_>,
    arrival: Arrival,
    guid: ObjectGuid,
    position: super::Position,
    instance_id: Option<u32>,
    logout_time: i64,
) -> RelogRelocation {
    let Some(saved) =
        relog_copy_to_resolve(ctx.config, ctx.dbc, arrival, position.map, instance_id)
    else {
        return RelogRelocation {
            position,
            instance_id,
        };
    };
    // Does the binding that put this character in copy `saved` still stand? Upstream asks exactly
    // one question here — `GetBoundInstanceSaveForSelfOrGroup` over the one `BoundInstancesMap` that
    // holds a 5-man's bind and a raid's alike — so this port asks it once too, through the same
    // resolver the entry path uses. A login inside a copy and a zone-in to it therefore cannot
    // disagree about whether the binding still stands.
    let bound = self_or_group_bind(
        ctx.pool,
        guid.counter(),
        ctx.groups.group_id_of(guid),
        position.map,
        now_unix(),
    )
    .await
    .map_or_else(
        |err| {
            tracing::error!(
                ?err,
                map = position.map,
                "instance bind lookup failed on login; treating it as intact"
            );
            Some(saved)
        },
        SelfOrGroupBind::copy,
    ) == Some(saved);
    relog_placement(
        ctx.map_entrance_triggers,
        guid,
        position,
        instance_id,
        bound,
        now_unix().saturating_sub(logout_time),
    )
}

/// How a character reaches the registry's placement arm, which runs for a sign-on and again for
/// every far teleport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// A genuine sign-on: the character was just loaded from the database.
    /// upstream: `Player::LoadFromDB`.
    SignOn,
    /// A worldport: the character is already online and is moving to another map or copy.
    /// upstream: `Player::TeleportTo`'s far arm, completed by `HandleMoveWorldportAckOpcode`.
    Worldport,
}

/// The copy a relog must resolve a binding for, or `None` when the character's position needs no
/// instance resolution at all: a worldport, relocation disabled by config, no saved copy, the
/// continent copy (`0`), a request for a fresh one, or a map that is not instanceable.
///
/// A worldport is never relocated: the arm belongs to `Player::LoadFromDB` and nothing else, so a
/// far teleport into a copy its caller stamped (a GM `.appear` or `.summon`) lands in that copy. Run
/// on the worldport too, it sent an ungrouped GM who `.appear`ed at a player in Deadmines copy 4 —
/// a GM holding no bind to copy 4 — down the "binding is gone" arm into a freshly made copy at the
/// entrance; and once that new copy had bound them, every later `.appear` at copy 4 ended there
/// again.
///
/// Split from [`resolve_relog_relocation`] so the guards and the placement below it stay pinnable
/// without a live pool — the bind lookup between them is a database round trip and nothing else.
///
/// upstream: the `GetInstanceId()` guard of classic/src/game/Entities/Player.cpp
/// `Player::LoadFromDB` (:14347-14358), gated on `CONFIG_BOOL_DISABLE_INSTANCE_RELOCATE`
pub(crate) fn relog_copy_to_resolve(
    config: &ServerConfig,
    dbc: &dbc::Dbc,
    arrival: Arrival,
    saved_map: u32,
    instance_id: Option<u32>,
) -> Option<u32> {
    if arrival == Arrival::Worldport || config.instance.disable_relocate {
        return None;
    }
    let saved = instance_id?;
    let instanceable = dbc
        .map_instance_type(saved_map)
        .is_some_and(|kind| kind != 0);
    (saved != 0 && saved != entities::FRESH_INSTANCE && instanceable).then_some(saved)
}

/// Where a relog inside a copy is placed, once it is known whether the binding to it survived.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`
/// (`Relocate(GetMapEntranceTrigger(GetMapId()))`)
pub(crate) fn relog_placement(
    map_entrance_triggers: &HashMap<u32, entities::AreaTriggerTeleport>,
    guid: ObjectGuid,
    position: super::Position,
    instance_id: Option<u32>,
    bound: bool,
    offline_secs: i64,
) -> RelogRelocation {
    let unchanged = RelogRelocation {
        position,
        instance_id,
    };
    let action = relog_instance_action(bound, offline_secs);
    if action == RelogInstance::Stay {
        return unchanged;
    }
    let Some(entrance) = map_entrance_triggers.get(&position.map).map(|at| at.target) else {
        // Upstream logs and leaves the player put rather than guess — a missing entrance trigger is
        // a content gap, and dropping them at the continent's origin would be worse than a stale
        // position.
        tracing::error!(
            ?guid,
            map = position.map,
            "logged in to a reset instance with no area-trigger leading into it; cannot relocate \
             to its entrance"
        );
        return unchanged;
    };
    RelogRelocation {
        position: entrance,
        instance_id: if action == RelogInstance::FreshCopyAtEntrance {
            Some(entities::FRESH_INSTANCE)
        } else {
            instance_id
        },
    }
}

/// The `map -> instance` slice a player's map-side binding mirror should hold: every copy the
/// entrance gate would resolve them into — their own binds, overlaid by their GROUP's, exactly as
/// [`SelfOrGroupBind::copy`] weighs the two for one map. Membership changes swap the group half
/// wholesale, which is why a join or a leave rebuilds the mirror instead of invalidating an entry.
///
/// A permanent bind of the player's own outranks the group's, so the group half is overlaid first
/// and the player's permanent binds last; a *temporary* player bind loses to the group's, which is
/// the order upstream's three-way `pBind->perm ? … : groupBind ? … : pBind` resolves in.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
/// (:15544)
pub(crate) async fn binding_mirror(
    pool: &PgPool,
    group_id: Option<u32>,
    guid: ObjectGuid,
) -> HashMap<u32, u32> {
    let own = load_character_instance_binds(pool, guid.counter())
        .await
        .unwrap_or_else(|err| {
            tracing::error!(?err, "could not read a character's instance binds");
            Vec::new()
        });
    let group = match group_id {
        Some(group_id) => load_group_instance_binds(pool, group_id)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not read a group's instance binds");
                Vec::new()
            }),
        None => Vec::new(),
    };
    merge_bind_mirror(&own, &group)
}

/// The merge half of [`binding_mirror`], pure so the three-way precedence can be pinned.
///
/// `pBind->perm ? pBind : groupBind ? groupBind : pBind` — so the group's bind is laid over the
/// player's own, and the player's own *permanent* binds are laid over that. An ungrouped player
/// passes an empty `group` and keeps their own binds untouched.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
/// (:15544)
pub(crate) fn merge_bind_mirror(
    own: &[PlayerInstanceBind],
    group: &[PlayerInstanceBind],
) -> HashMap<u32, u32> {
    let mut mirror: HashMap<u32, u32> = own
        .iter()
        .map(|bind| (bind.map, bind.instance_id))
        .collect();
    for bind in group {
        mirror.insert(bind.map, bind.instance_id);
    }
    for bind in own.iter().filter(|bind| bind.permanent) {
        mirror.insert(bind.map, bind.instance_id);
    }
    mirror
}

/// Whether a dungeon/raid copy refuses one more entrant because it is at its
/// `instance_template.maxPlayers` cap. GMs are outside the rule on BOTH sides: a Game Master always
/// gets in, and Game Masters already inside do not count toward the cap — `GetPlayersCountExceptGMs`
/// is literally what upstream compares. A `max_players` of `0` is "no cap configured" (the value
/// battlegrounds and the template-less maps carry) and admits everyone.
///
/// The port applies this on the ARRIVAL side (the registry resolving which copy a login/transfer
/// lands on) rather than at the departure-side area trigger, because only the registry can see the
/// resolved copy's occupancy. Same admission rule, different vantage point.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetAreaTriggerLockStatus`
/// (`GetPlayersCountExceptGMs() >= GetMaxPlayers()` -> `AREA_LOCKSTATUS_INSTANCE_IS_FULL`) over
/// classic/src/game/Maps/Map.cpp `DungeonMap::GetMaxPlayers`
pub(crate) fn instance_refuses_entrant(
    entrant_gm_level: u8,
    occupants_except_gms: usize,
    max_players: u8,
) -> bool {
    entrant_gm_level == 0 && max_players > 0 && occupants_except_gms >= usize::from(max_players)
}

/// After `grace`, asks the registry to unload `(map_id, instance_id)` if it is still empty. Spawned
/// (not awaited) so the registry loop keeps running; the grace covers a quick leave-then-re-enter or
/// a relog back into the same instance. upstream: `Map::SetUnloadReferenceLock` /
/// `CONFIG_UINT32_INSTANCE_UNLOAD_DELAY`.
pub(crate) fn schedule_instance_unload(
    world_tx: &mpsc::UnboundedSender<WorldCommand>,
    map_id: u32,
    instance_id: u32,
    grace: Duration,
) {
    let tx = world_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(grace).await;
        let _ = tx.send(WorldCommand::UnloadInstanceIfEmpty {
            map_id,
            instance_id,
        });
    });
}

/// The empty-instance unload grace from config (`Instance.UnloadDelay`, default 30 min), clamped to
/// a 1 ms minimum. upstream: `std::max(CONFIG_UINT32_INSTANCE_UNLOAD_DELAY, MIN_UNLOAD_DELAY)`.
pub(crate) fn instance_unload_grace(config: &ServerConfig) -> Duration {
    Duration::from_millis(u64::from(config.instance.unload_delay).max(1))
}

/// The two binds `Player::GetBoundInstanceSaveForSelfOrGroup` weighs against one map, kept apart
/// rather than collapsed to a winner because `DungeonMap::Add` needs to know WHICH of them won.
///
/// upstream: the `InstancePlayerBind* pBind` / `InstanceGroupBind* groupBind` pair of
/// classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup` (:15544)
#[derive(Debug, Clone, Copy)]
pub(crate) struct SelfOrGroupBind {
    /// The character's own bind (`character_instance`), permanent or temporary.
    pub(crate) own: Option<entities::InstanceBind>,
    /// Their group's bind (`group_instance`), if they are in a group that holds one.
    pub(crate) group: Option<entities::InstanceBind>,
}

impl SelfOrGroupBind {
    /// The character's own bind, but only if it is permanent — the arm upstream consults first.
    pub(crate) fn own_permanent(self) -> Option<entities::InstanceBind> {
        self.own.filter(|&(_, permanent)| permanent)
    }

    /// The copy this resolves to: the character's own permanent bind, then their group's, then
    /// their own temporary one. `None` when they hold none of the three.
    pub(crate) fn copy(self) -> Option<u32> {
        self.own_permanent()
            .or(self.group)
            .or(self.own)
            .map(|(instance_id, _)| instance_id)
    }
}

/// Reads both halves of [`SelfOrGroupBind`] for one character and map.
///
/// The single resolver for "which saved copy does this character belong in": the raid-entry path and
/// the relog-relocation path both go through it, so a login inside a copy and a zone-in to the same
/// copy can never disagree about whether the binding still stands.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
/// (:15544) over `Player::GetBoundInstance` (:15476) and
/// classic/src/game/Groups/Group.cpp `Group::GetBoundInstance` (:1445)
pub(crate) async fn self_or_group_bind(
    pool: &PgPool,
    character: u32,
    group_id: Option<u32>,
    map: u32,
    now: i64,
) -> Result<SelfOrGroupBind, sqlx::Error> {
    let own = entities::character_bind_for_map(pool, character, map, now).await?;
    // Upstream only reaches the group bind when the player's own is absent or non-permanent, and
    // skipping the query in the other case keeps this path one round trip in the common case.
    let group = match group_id.filter(|_| !own.is_some_and(|(_, permanent)| permanent)) {
        Some(group_id) => entities::group_bind_for_map(pool, group_id, map, now).await?,
        None => None,
    };
    Ok(SelfOrGroupBind { own, group })
}

/// The reset stamp a freshly created dungeon copy's `instance` row carries. The only thing that
/// differs between a raid and a 5-man at creation: a raid takes **the map's** scheduled global
/// lockout, a normal dungeon `now + NORMAL_INSTANCE_RESET_TIME`.
///
/// `global_reset` is the scheduler's `GetResetTimeFor(map)`, and reading it rather than recomputing
/// is the whole difference between a global reset and a per-copy one. Computing it here — which is
/// what this port did before the scheduler existed — gives every copy made on a different *day* a
/// different lockout, so two Molten Core raids started a day apart would expire a day apart, the
/// Raid Info panel would count down to an instant the reset ladder never fires on, and the ladder's
/// eviction would land on copies whose rows said something else. `None` is the fallback for a raid
/// map the scheduler does not know (its `instance_reset` row could not be read at startup): the old
/// per-copy computation, so a raid still gets a lockout rather than none.
///
/// # The discriminator, and where it disagrees with upstream
///
/// Upstream's fork here is `mapEntry->map_type == MAP_RAID` — a `Map.dbc` fact. This port has always
/// forked on `instance_template.reset_delay > 0` instead, and in 1.12 content the two disagree on
/// **exactly one map: 229, Blackrock Spire**, which carries `reset_delay = 3` while `Map.dbc` types
/// it as an ordinary party dungeon (instance type 1). Upstream therefore stamps a fresh Blackrock
/// Spire copy with half an hour and re-arms it on every unload, and separately wipes the whole map
/// every three days; this port gives its copies the three-day instant directly. The map is still
/// globally reset on the same schedule either way — see [`super::raid_reset`]'s reach table, whose
/// `IsDungeon()` guard is transcribed exactly — so the divergence is confined to how long an *empty*
/// Blackrock Spire copy survives before it is recycled. Left as it stands rather than changed here:
/// the same `reset_delay` discriminator also drives [`reset_stamp_on_unload`] and
/// [`entities::rescue_reset_times_from_respawns`], and moving one of the three without the other two
/// would cost a Blackrock Spire party its copy across a restart.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::AddPersistentState` (:646-654) —
/// `if (mapEntry->map_type == MAP_RAID) resetTime = m_Scheduler.GetResetTimeFor(mapEntry->MapID);
/// else resetTime = time(nullptr) + NORMAL_INSTANCE_RESET_TIME;`
pub(crate) fn fresh_dungeon_reset(
    now: i64,
    reset_delay_days: u64,
    global_reset: Option<i64>,
    reset_hour: u32,
) -> i64 {
    if reset_delay_days == 0 {
        return now + entities::NORMAL_INSTANCE_RESET_TIME;
    }
    global_reset.unwrap_or_else(|| entities::next_raid_reset(now, reset_delay_days, reset_hour))
}

/// The reset stamp a dungeon copy's row takes when its last player leaves, or `None` when the copy's
/// lockout must not be touched.
///
/// Upstream keeps **unload** and **reset** as two separate events, and this is the second: whenever
/// the last player leaves a *normal* dungeon its reset is re-armed a full
/// [`entities::NORMAL_INSTANCE_RESET_TIME`] out, so the party keeps the copy across a step outside —
/// or across a restart. A raid is excluded by the `!IsRaid()` guard: its lockout is the point of it.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::SetResetSchedule` (:2170-2187) —
/// `if (!IsRaid()) … GetPersistanceState()->SetResetTime(resetTime)`, called from
/// `DungeonMap::Remove` (:2074)
pub(crate) fn reset_stamp_on_unload(reset_delay_days: u64, now: i64) -> Option<i64> {
    (reset_delay_days == 0).then(|| now + entities::NORMAL_INSTANCE_RESET_TIME)
}

/// Resolves the saved copy a player enters, and decides who gets bound to it — for a normal dungeon
/// and a raid alike, because upstream has exactly one `DungeonMap::Add` and one `BoundInstancesMap`
/// for both.
///
/// Two upstream routines, in upstream's order.
///
/// **Which copy** is `Player::GetBoundInstanceSaveForSelfOrGroup`: the player's own *permanent* bind
/// is consulted first, then their GROUP's bind, and only then their own temporary (solo) bind. A
/// player with none of the three gets a freshly allocated copy with its reset stamp.
///
/// **Who gets bound** is `DungeonMap::Add`. The distinction that matters, and that this port did not
/// model before, is that a grouped entry binds the **group**, not the player: the party's lock is one
/// shared object, and a member is perm-bound individually only when the group's own bind is already
/// permanent (a flagged boss died in it). A solo entry binds the player. `perm_inherited` reports
/// exactly that arm, so the caller sends one `SMSG_INSTANCE_SAVE_CREATED`.
///
/// Two states upstream reaches by `MANGOS_ASSERT(false)` are logged and repaired here instead of
/// aborting the process: a permanent player bind pointing at a different copy than the one being
/// entered, and a group bind doing the same. Both are unreachable by construction — the copy is
/// *taken from* whichever bind wins above — so either means the two tables have drifted, which is a
/// data repair, not a reason to take the server down.
///
/// On any DB error the entrant falls through to an unsaved fresh copy so they can still get in.
///
/// `fresh_reset` is the stamp a newly created copy's row takes, from [`fresh_dungeon_reset`]. It is
/// a parameter rather than a computation because upstream's is too: `AddPersistentState` receives
/// `resetTime` from its caller and only *derives* one when it is passed zero.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
/// (:15544) + classic/src/game/Maps/Map.cpp `DungeonMap::Add` (:1938-2033)
pub(crate) async fn resolve_dungeon_instance(
    pool: &PgPool,
    instances: &mut InstanceManager,
    group_id: Option<u32>,
    guid: ObjectGuid,
    map: u32,
    fresh_reset: i64,
    now: i64,
) -> (u32, bool) {
    let character = guid.counter();
    let binds = match self_or_group_bind(pool, character, group_id, map, now).await {
        Ok(binds) => binds,
        Err(err) => {
            tracing::error!(
                ?err,
                map,
                "instance-bind lookup failed; entering a fresh unsaved copy"
            );
            return (instances.allocate(), false);
        }
    };
    let (group_bind, own_permanent) = (binds.group, binds.own_permanent());
    let instance_id = if let Some(instance_id) = binds.copy() {
        instance_id
    } else {
        let fresh = instances.allocate();
        // The row must exist before any bind can reference it.
        if let Err(err) = entities::create_dungeon_instance(pool, fresh, map, fresh_reset).await {
            tracing::error!(?err, map, fresh, "could not create the dungeon copy");
            return (fresh, false);
        }
        fresh
    };

    // The two states upstream reaches by `MANGOS_ASSERT(false)`: a bind that won the resolution
    // above yet names a different copy than the one being entered. Unreachable by construction,
    // logged rather than fatal.
    if let Some((bound, _)) = own_permanent.filter(|&(bound, _)| bound != instance_id) {
        tracing::error!(
            character,
            map,
            bound,
            instance_id,
            "character is permanently bound to one copy but entering another; upstream asserts here"
        );
    }
    if let Some((bound, _)) = group_bind.filter(|&(bound, _)| bound != instance_id) {
        tracing::error!(
            group_id,
            map,
            bound,
            instance_id,
            "group is bound to one copy but a member is entering another; upstream asserts here"
        );
    }

    // `DungeonMap::Add`: who gets bound, decided over the two binds alone.
    let plan = plan_entry_bind(binds, group_id.is_some());
    apply_entry_bind(pool, plan, character, group_id, map, instance_id).await;
    (instance_id, plan.action == EntryBind::InheritGroupLock)
}

/// Writes the binds [`plan_entry_bind`] decided on. Split out only so the resolver above stays one
/// readable routine; every branch is one statement of `DungeonMap::Add`.
async fn apply_entry_bind(
    pool: &PgPool,
    plan: EntryBindPlan,
    character: u32,
    group_id: Option<u32>,
    map: u32,
    instance_id: u32,
) {
    // "Solo saves should be reset when entering a group" — the group's bind governs the copy the
    // party lands in, so the entrant's own row for this map goes. Upstream logs this as an error
    // and then repairs the state exactly the same way rather than refusing the entry.
    if plan.drop_solo_bind {
        tracing::warn!(
            character,
            map,
            instance_id,
            "character held a solo raid bind while entering with a group; dropping it for the \
             group bind"
        );
        if let Err(err) = entities::unbind_character_from_map(pool, character, map).await {
            tracing::error!(?err, character, map, "could not drop the solo raid bind");
        }
    }
    match plan.action {
        EntryBind::AlreadyLocked | EntryBind::KeepPlayerBind | EntryBind::KeepGroupBind => {}
        EntryBind::BindPlayer => {
            if let Err(err) =
                entities::bind_character_to_instance(pool, character, instance_id).await
            {
                tracing::error!(
                    ?err,
                    map,
                    instance_id,
                    "could not bind player to saved raid"
                );
            }
        }
        // `group_id` is `Some` on every arm `plan_entry_bind` reaches with a group action.
        EntryBind::BindGroup => {
            if let Some(group_id) = group_id
                && let Err(err) =
                    entities::bind_group_to_instance(pool, group_id, instance_id, false).await
            {
                tracing::error!(
                    ?err,
                    group_id,
                    map,
                    instance_id,
                    "could not bind group to raid"
                );
            }
        }
        EntryBind::InheritGroupLock => {
            if let Err(err) =
                entities::perm_bind_character_to_instance(pool, character, instance_id).await
            {
                tracing::error!(
                    ?err,
                    map,
                    instance_id,
                    "could not perm-bind player to saved raid"
                );
            }
        }
    }
}

/// What `DungeonMap::Add` writes once the copy is known.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::Add` (:1947-2033)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryBind {
    /// The entrant already holds a permanent bind. Upstream's first branch writes nothing — it only
    /// asserts that the copy matches.
    AlreadyLocked,
    /// Solo entry with no bind yet: the PLAYER binds to the copy, temporarily.
    /// upstream: `if (!playerBind) player->BindToInstance(GetPersistanceState(), false)`.
    BindPlayer,
    /// Solo entry continuing a temporary bind it already holds. upstream: the `else` that asserts
    /// `playerBind->state == GetPersistentState()`.
    KeepPlayerBind,
    /// Grouped entry and the GROUP holds no bind for this map yet: the group adopts the copy.
    /// upstream: `if (!groupBind) pGroup->BindToInstance(GetPersistanceState(), false)`.
    BindGroup,
    /// Grouped entry into a copy the group already holds temporarily: nothing is written.
    KeepGroupBind,
    /// Grouped entry into a copy the group has permanently locked: the entrant is locked to it too
    /// and gets one `SMSG_INSTANCE_SAVE_CREATED`.
    /// upstream: `if (groupBind->perm) { SMSG_INSTANCE_SAVE_CREATED; BindToInstance(state, true); }`.
    InheritGroupLock,
}

/// [`EntryBind`] plus the repair that runs before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EntryBindPlan {
    /// What gets bound.
    pub(crate) action: EntryBind,
    /// Whether the entrant's own bind to this map is dropped first — "solo saves should be reset
    /// when entering a group".
    pub(crate) drop_solo_bind: bool,
}

/// `DungeonMap::Add`'s bind decision, over the two binds alone.
///
/// The distinction this port did not model before is the whole of it: **a grouped entry binds the
/// GROUP, not the player.** A party's lock is one shared object, and a member is bound individually
/// only when the group's own bind is already permanent — which is how a player joining an
/// already-saved group inherits its lockout the moment they zone in.
///
/// The permanent-player-bind arm comes first because upstream tests `playerBind && playerBind->perm`
/// before it ever looks at the group, which is also why the group arms below can assume the entrant
/// holds no permanent bind: `InheritGroupLock` is therefore always a NEW lock, always worth exactly
/// one packet.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::Add` (:1947-2033)
pub(crate) fn plan_entry_bind(binds: SelfOrGroupBind, in_group: bool) -> EntryBindPlan {
    if binds.own_permanent().is_some() {
        return EntryBindPlan {
            action: EntryBind::AlreadyLocked,
            drop_solo_bind: false,
        };
    }
    if !in_group {
        return EntryBindPlan {
            action: if binds.own.is_some() {
                EntryBind::KeepPlayerBind
            } else {
                EntryBind::BindPlayer
            },
            drop_solo_bind: false,
        };
    }
    EntryBindPlan {
        action: match binds.group {
            None => EntryBind::BindGroup,
            Some((_, true)) => EntryBind::InheritGroupLock,
            Some((_, false)) => EntryBind::KeepGroupBind,
        },
        drop_solo_bind: binds.own.is_some(),
    }
}

/// Who `.appear` binds to the target's dungeon copy before the GM travels there.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGonameCommand` (:589-606)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppearBind {
    /// The GM leads a group that holds no bind for the map: the GROUP adopts the copy.
    /// upstream: `group->BindToInstance(save, !save->CanReset())`.
    Group,
    /// Otherwise the GM binds alone. upstream: `_player->BindToInstance(save, !save->CanReset())`.
    Player,
}

/// `HandleGonameCommand`'s bind decision: nothing when the GM already holds a bind for the map
/// ("the player will not be bound to another one") or their group does; else the group when the
/// GM leads it, else the GM.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGonameCommand` (:589-606)
pub(crate) fn plan_appear_bind(
    own: Option<entities::InstanceBind>,
    group: Option<entities::InstanceBind>,
    in_group: bool,
    leads_group: bool,
) -> Option<AppearBind> {
    if own.is_some() || group.is_some() {
        return None;
    }
    Some(if in_group && leads_group {
        AppearBind::Group
    } else {
        AppearBind::Player
    })
}

/// Binds an `.appear`ing GM (or the group they lead) to the copy they are about to enter, the way
/// [`plan_appear_bind`] decides, so the copy holds them across a relog the way it holds anyone who
/// zoned in. The bind is permanent when the copy can no longer be reset — some character already
/// holds a permanent lock on it. A DB failure is logged; the GM still travels, into the copy the
/// transfer is stamped with.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGonameCommand` (:589-606)
pub(crate) async fn bind_for_appear(
    pool: &PgPool,
    requester: ObjectGuid,
    group: Option<(u32, bool)>,
    map: u32,
    instance_id: u32,
) {
    let character = requester.counter();
    let now = now_unix();
    let own = entities::character_bind_for_map(pool, character, map, now).await;
    let group_bind = match group {
        Some((group_id, _)) => entities::group_bind_for_map(pool, group_id, map, now).await,
        None => Ok(None),
    };
    let (own, group_bind) = match (own, group_bind) {
        (Ok(own), Ok(group_bind)) => (own, group_bind),
        (Err(err), _) | (_, Err(err)) => {
            tracing::error!(?err, map, instance_id, "could not read binds for .appear");
            return;
        }
    };
    let leads = group.is_some_and(|(_, leads)| leads);
    let Some(plan) = plan_appear_bind(own, group_bind, group.is_some(), leads) else {
        return;
    };
    // `!save->CanReset()`: a copy stops being resettable once any character is locked to it.
    let permanent = match sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM vanilla.character_instance \
                        WHERE instance_id = $1 AND permanent)",
    )
    .bind(i32::try_from(instance_id).unwrap_or(0))
    .fetch_one(pool)
    .await
    {
        Ok(permanent) => permanent,
        Err(err) => {
            tracing::error!(
                ?err,
                instance_id,
                "could not read whether the copy can reset"
            );
            false
        }
    };
    let written = match (plan, group) {
        (AppearBind::Group, Some((group_id, _))) => {
            entities::bind_group_to_instance(pool, group_id, instance_id, permanent).await
        }
        _ if permanent => {
            entities::perm_bind_character_to_instance(pool, character, instance_id).await
        }
        _ => entities::bind_character_to_instance(pool, character, instance_id).await,
    };
    if let Err(err) = written {
        tracing::error!(
            ?err,
            character,
            map,
            instance_id,
            "could not bind for .appear"
        );
    }
}

/// Whether the reset sweep may act on one `instance` row whose reset time has passed.
///
/// Players still inside defer the reset, and that is the whole rule: upstream reschedules a reset
/// event that finds `HavePlayers()`, and `DungeonMap::Reset` sets `m_resetAfterUnload` rather than
/// resetting under them.
///
/// There is deliberately no "…but the copy is still loaded" escape hatch. That guard existed only to
/// paper over a stamp nothing maintained: a soft copy took its `reset_unix` at creation and never
/// moved it, so a live copy came due 30 minutes into its own run. Now
/// [`reset_stamp_on_unload`] re-arms it every time the copy empties — upstream's
/// `DungeonMap::SetResetSchedule(true)` — the stamp means what it says, and an empty expired copy is
/// reapable whether or not its map task still lingers.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::_ResetInstance` (:847-868)
pub(crate) fn expired_instance_is_reapable(occupied: bool) -> bool {
    !occupied
}

/// The normal-dungeon copies with players inside. Upstream schedules a 5-man's reset only while it
/// stands empty, so a run has no clock on it however long it takes; here the row's stamp is what
/// every bind lookup reads, so the sweep holds it out for as long as anybody is in. Live (R13 run14):
/// a clear past the 30 minutes its row was created with lost the group's bind, and a wiped group's
/// ghosts walked back into a fresh copy instead of the one their corpses lay in.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::SetResetSchedule` (:2023-2041, "the reset time
/// is only scheduled when there are no payers inside")
fn soft_copies_in_use(
    occupied: impl Iterator<Item = (u32, u32)>,
    soft: impl Fn(u32) -> bool,
) -> std::collections::BTreeSet<(u32, u32)> {
    occupied.filter(|&(map, id)| id != 0 && soft(map)).collect()
}

/// Resets dungeon copies whose reset time has passed — normal and raid alike, as upstream's one
/// scheduler does: each empty one is deleted (its character and group bindings cascade away) and its
/// live map task, if any, is unloaded so the next entry rebuilds it. An occupied copy is left for a
/// later tick — upstream likewise reschedules a reset that finds players inside.
///
/// upstream: the `DungeonResetScheduler` reset events →
/// classic/src/game/Maps/MapPersistentStateMgr.cpp `MapPersistentStateManager::_ResetInstance`
/// (:847-868) / `_ResetSave`
pub(crate) async fn reset_expired_instances(
    pool: &PgPool,
    maps: &mut HashMap<(u32, u32), MapHandle>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    templates: &HashMap<u32, entities::InstanceTemplate>,
) {
    let now = now_unix();
    let occupied = online.values().map(|p| (p.map_id, p.instance_id));
    let soft = |map: u32| templates.get(&map).is_some_and(|t| t.reset_delay == 0);
    for (map, id) in soft_copies_in_use(occupied, soft) {
        if let Some(reset_unix) = reset_stamp_on_unload(0, now)
            && let Err(err) = entities::reschedule_normal_dungeon_reset(pool, id, reset_unix).await
        {
            tracing::error!(?err, map, id, "could not hold an occupied copy's reset");
        }
    }
    let expired = match entities::find_expired_instances(pool, now).await {
        Ok(expired) => expired,
        Err(err) => return tracing::error!(?err, "could not load expired instances"),
    };
    for (id, map) in expired {
        let occupied = online
            .values()
            .any(|p| p.map_id == map && p.instance_id == id);
        if !expired_instance_is_reapable(occupied) {
            continue;
        }
        if let Err(err) = entities::delete_instance(pool, id).await {
            tracing::error!(?err, map, id, "could not delete expired instance");
            continue;
        }
        if maps.remove(&(map, id)).is_some() {
            tracing::info!(map, id, "reset an expired instance copy");
        }
    }
}

/// Globally resets this copy: throws every player in it out to their home bind, and marks anyone the
/// teleport has not yet moved as no longer entitled to stand here.
///
/// This is upstream's `MapPersistantStateResetWorker` — `TeleportAllPlayersTo(HOMEBIND)` followed by
/// `DungeonMap::Reset(INSTANCE_RESET_GLOBAL)` — and it is **the fourth and last writer of
/// `m_InstanceValid`**, the three others being the two group-membership writers and the arrival
/// re-validation (see [`super::homebind`]).
///
/// Upstream's two halves overlap by design and are both kept, because in this port they no longer
/// overlap the same way. Upstream teleports first, and `Player::TeleportTo`'s far arm unlinks the
/// player from the map synchronously, so by the time `Reset` runs the copy is normally already
/// empty and its `m_InstanceValid = false` loop touches nobody — it is the belt to the teleport's
/// braces, for a player `TeleportTo` refused to move. Here a far teleport is a *queued command*: the
/// player is still standing in the copy when this returns, so the flag is what covers the gap, and
/// what covers a teleport that never lands at all. It costs nothing when the teleport works — the
/// destination re-validates on arrival ([`super::homebind::restore_eligibility_on_entry`]) and the
/// eviction countdown skips anyone with a teleport in flight.
///
/// There is deliberately **no game-master exemption**. Upstream's loop writes the flag for every
/// player in `m_mapRefManager` without consulting `IsGameMaster()`, and teleports GMs out with
/// everyone else; the GM guard that exists lives one layer down, in
/// [`super::homebind::homebind_step`], where it stops the *countdown* — which is the right place for
/// it, because a GM whose teleport lands is re-validated anyway.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `MapPersistantStateResetWorker` (:880-887)
/// → classic/src/game/Maps/Map.cpp `Map::TeleportAllPlayersTo` (:1716) +
/// `DungeonMap::Reset` (:1933-1968), the `method == INSTANCE_RESET_GLOBAL` arm
pub(crate) fn global_instance_reset(world: &mut MapState) {
    // Collect first: the loop below queues teleports through `&mut self`, which cannot run while the
    // entity map is borrowed. A player whose teleport is already in flight is left alone — upstream's
    // `Player::TeleportTo` opens with `if (IsBeingTeleportedFar()) return false;`, so a second hop
    // would be refused there too.
    let residents: Vec<(ObjectGuid, entities::Position)> = world
        .sim
        .sessions
        .keys()
        .filter(|guid| !world.sim.pending_teleports.contains(guid))
        .filter_map(|&guid| match world.sim.map.get(guid) {
            Some(Entity::Player(player)) => Some((guid, player.home)),
            _ => None,
        })
        .collect();
    if residents.is_empty() {
        return;
    }
    tracing::info!(
        map = world.sim.map_id,
        instance = world.sim.instance_id,
        evicted = residents.len(),
        "the raid map reset globally; sending everyone inside to their home bind"
    );
    for (guid, home) in residents {
        // `itr.getSource()->m_InstanceValid = false;` — written before the teleport is queued, so a
        // teleport that never completes still leaves the player counting down rather than parked in
        // a copy that no longer exists.
        if let Some(Entity::Player(player)) = world.sim.map.get_mut(guid) {
            player.instance_valid = false;
        }
        if home.map == world.sim.map_id {
            // A home bind on the raid map itself is not reachable from the 1.12 bind set, but the
            // same-map arm is kept for the same reason [`super::homebind`] keeps it: a far teleport
            // to the map you are already on would tear the player down and re-add them for nothing.
            world.teleport_player(guid, home);
        } else {
            world.sim.pending_teleports.insert(guid);
            let _ = world.sim.self_tx.send(MapCommand::TeleportFar {
                player: guid,
                dest: home,
                ride: None,
            });
        }
    }
}

/// Whether `INSTANCE_RESET_ALL` may act on one bind at all, before anything about who is standing
/// where is considered. The two guards both arms of upstream share, in upstream's order: an unknown
/// map is skipped, a copy somebody has permanently locked is skipped
/// (`DungeonPersistentState::CanReset`, cleared exactly by `BindToInstance(permanent = true)`), and
/// **"the reset all instances method can only reset normal maps"** — `MAP_RAID` is `2`, read by
/// number from `classic/src/game/Server/DBCEnums.h:103`.
///
/// That raid skip is not decorative here. Before this port kept its 5-man binds in the same store as
/// its raid binds, this routine walked a table that held soft dungeons only, so raids were excluded
/// by construction; walking `character_instance`/`group_instance` puts every raid lockout the
/// character holds one missing guard away from being deleted by a client that asks nicely.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::ResetInstances` (:1373-1440) and
/// classic/src/game/Entities/Player.cpp `Player::ResetInstances` (:15672)
pub(crate) fn instance_reset_all_admits(map_instance_type: Option<u32>, can_reset: bool) -> bool {
    map_instance_type.is_some_and(|kind| kind != 2) && can_reset
}

/// Resets `player`'s resettable dungeon binds (`CMSG_RESET_INSTANCES`). If `player` is in a party
/// only its leader may reset, and the party's binds are cleared; a solo player resets their own.
/// Raid lockouts and permanently locked copies are left alone — see [`instance_reset_all_admits`].
///
/// A *group* bind whose copy still holds an online member is refused with
/// `SMSG_INSTANCE_RESET_FAILED` [`RESET_FAILED_PLAYER_INSIDE`](wire::server::instance::RESET_FAILED_PLAYER_INSIDE):
/// upstream's `isEmpty = DungeonMap::Reset(method)` answers
/// false while players are inside and the bind survives. The solo arm has no such check — upstream
/// reasons that "since this is a solo instance there should not be any players inside" and deletes
/// the state regardless — and this port no longer adds one.
///
/// The copy itself is deleted, taking every bind to it through the FK cascade; that is
/// `state->DeleteFromDB()`. Upstream's `else` arm (`DELETE FROM group_instance` when the state
/// cannot be reset) is unreachable for `INSTANCE_RESET_ALL`, whose guard above already skipped every
/// non-resettable copy, so it is deliberately not written here.
///
/// Returns the `(map, instance)` copies whose binding was actually dropped, so the caller can strip
/// them from the map-side [`entities::Player::bound_soft_instances`] mirrors too.
///
/// upstream: `WorldSession::HandleResetInstancesOpcode` →
/// classic/src/game/Entities/Player.cpp `Player::ResetInstances` (:15672) /
/// classic/src/game/Groups/Group.cpp `Group::ResetInstances` (:1373)
pub(crate) async fn reset_player_instances(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    group_registry: &groups::GroupRegistry,
    player: ObjectGuid,
) -> Vec<(u32, u32)> {
    // Whose binds, and who counts as "inside". A grouped non-leader cannot reset (the client should
    // never send it, but be defensive). upstream: the `IsLeader` guard in
    // `WorldSession::HandleResetInstancesOpcode`.
    let (binds, members) = if let Some(group) = group_registry.group_of(player) {
        if group.leader != player {
            return Vec::new();
        }
        let Some(group_id) = group_registry.group_id_of(player) else {
            return Vec::new();
        };
        let binds = load_group_instance_binds(pool, group_id)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, group_id, "could not read a group's binds to reset");
                Vec::new()
            });
        let members: Vec<ObjectGuid> = group.members.iter().map(|member| member.guid).collect();
        (binds, members)
    } else {
        let binds = load_character_instance_binds(pool, player.counter())
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not read a character's binds to reset");
                Vec::new()
            });
        (binds, Vec::new())
    };

    let mut dropped = Vec::new();
    for bind in binds {
        if !instance_reset_all_admits(dbc.map_instance_type(bind.map), bind.can_reset) {
            continue;
        }
        // Empty for a solo reset, so the check below is the group arm only — which is exactly where
        // upstream has it.
        let occupied = members.iter().any(|guid| {
            online
                .get(guid)
                .is_some_and(|p| p.map_id == bind.map && p.instance_id == bind.instance_id)
        });
        if occupied {
            let (opcode, body) = wire::server::instance::instance_reset_failed(
                wire::server::instance::RESET_FAILED_PLAYER_INSIDE,
                bind.map,
            );
            send_raw_to(online, player, opcode, body);
            continue;
        }
        if let Err(err) = entities::delete_instance(pool, bind.instance_id).await {
            tracing::error!(
                ?err,
                map = bind.map,
                instance = bind.instance_id,
                "could not reset an instance copy"
            );
            continue;
        }
        dropped.push((bind.map, bind.instance_id));
        let (opcode, body) = wire::server::instance::instance_reset(bind.map);
        send_raw_to(online, player, opcode, body);
    }
    dropped
}

/// Resolves the graveyard a released ghost relocates to when the primary on-map lookup found
/// nothing on an instance map: the area, zone or map link nearest the instance's ghost `entrance`
/// (its `world_safe_locs` row lives on the continent — see
/// [`entities::closest_entrance_graveyard`]), then the default team safe-loc. Returns `found`
/// unchanged off an instance map or when it is already `Some`. A free function (not a method) so its
/// future borrows only the pool, not the non-`Send` map task, across the await.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp
/// `GraveyardManager::GetClosestGraveyardHelper` (cross-map branch) + the default safe-loc.
#[expect(
    clippy::too_many_arguments,
    reason = "GetClosestGraveYard's area/zone/map tier keys and team, the instance entrance, and \
              the on-map result it falls back from"
)]
pub(crate) async fn instance_graveyard_fallback(
    pool: &PgPool,
    on_instance_map: bool,
    death_map: u32,
    death_area: u32,
    death_zone: u32,
    entrance: Option<(u32, f32, f32)>,
    alliance: bool,
    found: Option<(f32, f32, f32)>,
) -> Option<(f32, f32, f32, u32)> {
    // The on-map lookup, when it hit, is a graveyard on the death map itself.
    if let Some((x, y, z)) = found {
        return Some((x, y, z, death_map));
    }
    if !on_instance_map {
        return None;
    }
    // A dungeon's links and the default both live on a continent map, so they carry their own
    // map — the caller far-transfers the ghost across the map boundary.
    let links =
        entities::instance_graveyard_links(pool, death_area, death_zone, death_map, alliance)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not query the instance graveyard links");
                Vec::new()
            });
    match entities::closest_entrance_graveyard(&links, death_area, death_zone, death_map, entrance)
    {
        Some(found) => Some(found),
        None => entities::default_graveyard(pool, alliance)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not query the default graveyard");
                None
            }),
    }
}

// ---------------------------------------------------------------------------
// The `.instance` GM sub-table's persistence reads/writes.
//
// These belong beside the other instance persistence in `entities::instance_db`, but that module is
// private to `entities` and reachable only through the `pub use` list in `entities.rs` — a shared
// file this batch does not own. They live here instead, next to the binding orchestration they
// serve. upstream: classic/src/game/Chat/Chat.cpp `instanceCommandTable`
// ---------------------------------------------------------------------------

/// One persisted character↔instance bind, as `.instance listbinds` and `.instance unbind` print it.
///
/// The printed facts come straight from upstream's format string: the bound map, the copy's id,
/// whether the bind is permanent, and whether the copy may still be reset. `can_reset` is upstream's
/// `DungeonPersistentState::m_canReset`, which `Player::_LoadBoundInstances` seeds as `!perm` and
/// `Player::BindToInstance` clears the moment *any* player binds permanently — so it is exactly "no
/// permanent bind holds this copy".
///
/// upstream: classic/src/game/Entities/Player.h `InstancePlayerBind` +
/// classic/src/game/Maps/MapPersistentStateMgr.h `DungeonPersistentState`
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlayerInstanceBind {
    /// The bound map.
    pub(crate) map: u32,
    /// The saved copy the character is bound to.
    pub(crate) instance_id: u32,
    /// When the copy resets (unix seconds) — the `TTR:` countdown's target.
    pub(crate) reset_unix: i64,
    /// Whether this character's bind is permanent (`character_instance.permanent`).
    pub(crate) permanent: bool,
    /// Whether the copy may still be reset: no character holds a permanent bind to it.
    pub(crate) can_reset: bool,
}

/// Every persisted bind `character_guid` holds, ordered by map so the readout is deterministic
/// (upstream walks an unordered `BoundInstancesMap`, so there is no upstream order to preserve).
///
/// Unlike [`entities::load_permanent_raid_binds`] this returns the NON-permanent binds too, because
/// upstream's `m_boundInstances` holds both and `.instance listbinds` prints the `perm:` column to
/// tell them apart. Expired copies are not filtered out either: upstream prints whatever binds the
/// player carries, negative time-to-reset and all.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadBoundInstances` (:15426)
pub(crate) async fn load_character_instance_binds(
    pool: &PgPool,
    character_guid: u32,
) -> Result<Vec<PlayerInstanceBind>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let rows = sqlx::query_as::<_, (i32, i32, i64, bool, bool)>(
        "SELECT i.map, i.id, i.reset_unix, ci.permanent, \
                NOT EXISTS (SELECT 1 FROM vanilla.character_instance p \
                            WHERE p.instance_id = i.id AND p.permanent) \
         FROM vanilla.character_instance ci \
         JOIN vanilla.instance i ON i.id = ci.instance_id \
         WHERE ci.character_guid = $1 \
         ORDER BY i.map, i.id",
    )
    .bind(i32::try_from(character_guid).unwrap_or(0))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(map, instance_id, reset_unix, permanent, can_reset)| PlayerInstanceBind {
                map: u32::try_from(map).unwrap_or(0),
                instance_id: u32::try_from(instance_id).unwrap_or(0),
                reset_unix,
                permanent,
                can_reset,
            },
        )
        .collect())
}

/// Every persisted bind the group `group_id` holds — the group-section twin of
/// [`load_character_instance_binds`], reading `group_instance` instead of `character_instance`.
///
/// `can_reset` is the same predicate on both: a copy stops being resettable when a *character* holds
/// a permanent lock on it, because that is exactly what clears `DungeonPersistentState::m_canReset`
/// (`Player::BindToInstance(permanent = true)`, `Player.cpp:15527`). A permanent *group* bind does
/// not clear it — `Group::BindToInstance` has no `SetCanReset` call at all.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceListBindsCommand`'s group
/// half (:6045), over classic/src/game/Groups/Group.h `Group::GetBoundInstances` (:282)
pub(crate) async fn load_group_instance_binds(
    pool: &PgPool,
    group_id: u32,
) -> Result<Vec<PlayerInstanceBind>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let rows = sqlx::query_as::<_, (i32, i32, i64, bool, bool)>(
        "SELECT i.map, i.id, i.reset_unix, gi.permanent, \
                NOT EXISTS (SELECT 1 FROM vanilla.character_instance p \
                            WHERE p.instance_id = i.id AND p.permanent) \
         FROM vanilla.group_instance gi \
         JOIN vanilla.instance i ON i.id = gi.instance_id \
         WHERE gi.group_id = $1 \
         ORDER BY i.map, i.id",
    )
    .bind(i32::try_from(group_id).unwrap_or(0))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(map, instance_id, reset_unix, permanent, can_reset)| PlayerInstanceBind {
                map: u32::try_from(map).unwrap_or(0),
                instance_id: u32::try_from(instance_id).unwrap_or(0),
                reset_unix,
                permanent,
                can_reset,
            },
        )
        .collect())
}

/// Drops one character's bind to one copy, permanent or not.
///
/// Deliberately NOT [`entities::clear_temporary_bind`]: that one spares a permanent bind because it
/// models a player merely *leaving* a copy they never locked, while `.instance unbind` is upstream's
/// `Player::UnbindInstance`, whose `DELETE FROM character_instance WHERE guid = ? AND instance = ?`
/// carries no `permanent` predicate — releasing a raid lockout is the whole point of the command.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UnbindInstance` (:15487)
pub(crate) async fn unbind_character_from_instance(
    pool: &PgPool,
    character_guid: u32,
    instance_id: u32,
) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query(
        "DELETE FROM vanilla.character_instance \
         WHERE character_guid = $1 AND instance_id = $2",
    )
    .bind(i32::try_from(character_guid).unwrap_or(0))
    .bind(i32::try_from(instance_id).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Every persisted copy with the characters bound to it — one `(instance, map, None)` row for a copy
/// nobody is bound to, one `(instance, map, Some(character))` row per bind otherwise.
/// `.instance stats` folds this into "instance saves" (distinct dungeon copies) and "players bound"
/// (binds whose character is currently online).
///
/// The dungeon filter is deliberately NOT in the SQL: `MapEntry::IsDungeon()` reads `Map.dbc`, which
/// only the caller has.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::GetStatistics` (:957)
pub(crate) async fn load_instance_bind_census(
    pool: &PgPool,
) -> Result<Vec<(u32, u32, Option<u32>)>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let rows = sqlx::query_as::<_, (i32, i32, Option<i32>)>(
        "SELECT i.id, i.map, ci.character_guid \
         FROM vanilla.instance i \
         LEFT JOIN vanilla.character_instance ci ON ci.instance_id = i.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, map, character)| {
            (
                u32::try_from(id).unwrap_or(0),
                u32::try_from(map).unwrap_or(0),
                character.map(|guid| u32::try_from(guid).unwrap_or(0)),
            )
        })
        .collect())
}

/// `Map.dbc` `InstanceType` 1 (`MAP_INSTANCE`) and 2 (`MAP_RAID`) — `MapEntry::IsDungeon()`, which
/// deliberately EXCLUDES `MAP_BATTLEGROUND` (3). `Instanceable()` is the predicate that admits
/// battlegrounds; every counter `.instance stats` prints uses `IsDungeon()` instead.
///
/// upstream: classic/src/game/Server/DBCStructure.h `MapEntry::IsDungeon` (:593)
pub(crate) fn map_is_dungeon(dbc: &dbc::Dbc, map: u32) -> bool {
    matches!(dbc.map_instance_type(map), Some(1 | 2))
}

/// One `map: … inst: … perm: … canReset: … TTR: …` line for `bind`, with the `TTR` resolved against
/// `now`. upstream: the shared `PSendSysMessage` in the two `.instance` bind handlers.
fn bind_line(
    prefix: &str,
    dbc: &dbc::Dbc,
    locale: crate::locales::Locale,
    bind: &PlayerInstanceBind,
    now: i64,
) -> String {
    super::gm_readouts::instance_bind_line(
        prefix,
        bind.map,
        super::gm_readouts::map_display_name(dbc, bind.map, locale),
        bind.instance_id,
        bind.permanent,
        bind.can_reset,
        bind.reset_unix - now,
    )
}

/// The in-memory soft-dungeon bindings of one owner, as [`PlayerInstanceBind`]s.
///
/// A soft copy is never permanent (nothing perm-binds a 5-man) and therefore always resettable —
/// upstream's `Map::Initialize` creates the state with `canReset = IsDungeon()` (true) and only
/// `Player::BindToInstance(permanent = true)` ever clears it. Its reset stamp is the `instance` row
/// this port reserves for every dungeon copy; a copy whose row has gone answers `now`, i.e. `0s`.
///
/// upstream: classic/src/game/Maps/Map.cpp `Map::Initialize`
/// (`AddPersistentState(..., IsDungeon(), false)`, :211)
/// The whole `.instance listbinds` transcript for `target`: their own binds, `player binds: n`,
/// their group's binds, `group binds: n`.
///
/// One store per section, as upstream has one `BoundInstancesMap` per side: `character_instance` for
/// the player and `group_instance` for the group, each holding the 5-man binds and the raid binds
/// together.
///
/// Order is by `(map, instance)`; upstream walks an unordered map and has no order to preserve.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceListBindsCommand` (:6019)
pub(crate) async fn instance_list_bind_lines(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    locale: crate::locales::Locale,
    target: ObjectGuid,
    group_id: Option<u32>,
) -> Vec<String> {
    let now = now_unix();
    let player_binds = load_character_instance_binds(pool, target.counter())
        .await
        .unwrap_or_else(|err| {
            tracing::error!(?err, "could not read persisted instance binds");
            Vec::new()
        });
    let mut group_binds = Vec::new();
    if let Some(gid) = group_id {
        group_binds = load_group_instance_binds(pool, gid)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not read persisted group instance binds");
                Vec::new()
            });
    }

    instance_bind_lines(dbc, locale, &player_binds, &group_binds, now)
}

/// The two-section `.instance listbinds` transcript, pure so the section split and its two counters
/// can be pinned without a database.
///
/// Upstream zeroes the counter before the group block and prints its line whether or not the player
/// is in a group at all, so an ungrouped player still gets `group binds: 0`.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceListBindsCommand` (:6019)
fn instance_bind_lines(
    dbc: &dbc::Dbc,
    locale: crate::locales::Locale,
    player_binds: &[PlayerInstanceBind],
    group_binds: &[PlayerInstanceBind],
    now: i64,
) -> Vec<String> {
    let mut lines: Vec<String> = player_binds
        .iter()
        .map(|bind| bind_line("", dbc, locale, bind, now))
        .collect();
    lines.push(format!("player binds: {}", player_binds.len()));
    lines.extend(
        group_binds
            .iter()
            .map(|bind| bind_line("", dbc, locale, bind, now)),
    );
    lines.push(format!("group binds: {}", group_binds.len()));
    lines
}

/// Whether `.instance unbind` acts on a bind to `bind_map`, given the map its holder is standing on
/// and the optional single-map filter.
///
/// Both guards are upstream's, and the second one is the easy one to lose: the copy the player is
/// currently INSIDE is never unbound (`if (itr->first != player->GetMapId())`), and upstream prints
/// nothing at all for it — no "unbinding" line, no counter increment.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceUnbindCommand` (:6088-6091)
fn instance_unbind_admits(bind_map: u32, current_map: u32, map_filter: Option<u32>) -> bool {
    // `if (got_map && mapid != itr->first) { ++itr; continue; }`
    map_filter.is_none_or(|map| map == bind_map) && bind_map != current_map
}

/// Drops `target`'s OWN instance binds — the group's are left alone, as upstream's iteration over
/// `player->GetBoundInstances()` leaves them — skipping the map they are standing on and, when
/// `map_filter` is set, every other map.
///
/// Returns the transcript plus the `(map, instance)` soft copies whose binding was dropped, so the
/// caller can strip them from the map-side mirrors.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceUnbindCommand` (:6068)
pub(crate) async fn instance_unbind(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    locale: crate::locales::Locale,
    target: ObjectGuid,
    current_map: u32,
    map_filter: Option<u32>,
) -> (Vec<String>, Vec<(u32, u32)>) {
    let now = now_unix();
    let character = target.counter();
    let binds = load_character_instance_binds(pool, character)
        .await
        .unwrap_or_else(|err| {
            tracing::error!(?err, "could not read persisted instance binds");
            Vec::new()
        });

    let mut lines = Vec::with_capacity(binds.len() + 1);
    let mut dropped = Vec::new();
    let mut counter = 0_u32;
    for bind in binds {
        if !instance_unbind_admits(bind.map, current_map, map_filter) {
            continue;
        }
        lines.push(bind_line("unbinding ", dbc, locale, &bind, now));
        if let Err(err) = unbind_character_from_instance(pool, character, bind.instance_id).await {
            tracing::error!(
                ?err,
                map = bind.map,
                instance = bind.instance_id,
                "could not drop a persisted instance bind"
            );
        } else {
            dropped.push((bind.map, bind.instance_id));
        }
        counter += 1;
    }
    lines.push(format!("instances unbound: {counter}"));
    (lines, dropped)
}

/// The five `.instance stats` counters, in upstream's order.
///
/// `groups bound` is upstream's `DungeonPersistentState::GetGroupCount()`, summed over
/// `group_instance` and filtered on the group still existing in the registry, because upstream's
/// `m_groupList` holds `Group*` and `~Group` drops the group from every state it bound.
///
/// `players bound` is upstream's quantity: `m_playerList` holds `Player*`, populated on login by
/// `_LoadBoundInstances` and torn down in `~Player`, so an OFFLINE character's bind is not counted
/// even though its row survives — which is why this filters on the online directory.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleInstanceStatsCommand` (:6121) over
/// classic/src/game/Maps/MapManager.cpp `GetNumInstances`/`GetNumPlayersInInstances` (:285/:299) and
/// classic/src/game/Maps/MapPersistentStateMgr.cpp `MapPersistentStateManager::GetStatistics` (:957)
pub(crate) async fn instance_stats_lines(
    pool: &PgPool,
    dbc: &dbc::Dbc,
    maps: &HashMap<(u32, u32), MapHandle>,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    group_registry: &groups::GroupRegistry,
) -> Vec<String> {
    let input = InstanceStatsInput {
        loaded_maps: maps.keys().map(|&(map, _)| map).collect(),
        online_maps: online.values().map(|player| player.map_id).collect(),
        online_characters: online.keys().map(|guid| guid.counter()).collect(),
        census: load_instance_bind_census(pool).await.unwrap_or_else(|err| {
            tracing::error!(?err, "could not read the instance bind census");
            Vec::new()
        }),
        group_census: entities::load_group_bind_census(pool)
            .await
            .unwrap_or_else(|err| {
                tracing::error!(?err, "could not read the group instance bind census");
                Vec::new()
            })
            .into_iter()
            .filter(|&(_, group_id)| group_registry.group(group_id).is_some())
            .collect(),
    };
    instance_stat_lines(dbc, &input)
}

/// Everything [`instance_stat_lines`] counts over, gathered off the world registry so the counting
/// itself is a pure function of plain data.
pub(crate) struct InstanceStatsInput {
    /// The map id of every loaded copy (`(map, instance)` key, map half).
    pub(crate) loaded_maps: Vec<u32>,
    /// The map id every online player is standing on.
    pub(crate) online_maps: Vec<u32>,
    /// The `character.guid` of every online player — the persisted binds filter on it.
    pub(crate) online_characters: HashSet<u32>,
    /// `(instance, map, bound character)` for every persisted copy — see
    /// [`load_instance_bind_census`].
    pub(crate) census: Vec<(u32, u32, Option<u32>)>,
    /// `(instance, group)` for every persisted group bind whose group still exists — see
    /// [`entities::load_group_bind_census`].
    pub(crate) group_census: Vec<(u32, u32)>,
}

/// The counting half of [`instance_stats_lines`], pure so the five branches can be pinned.
fn instance_stat_lines(dbc: &dbc::Dbc, input: &InstanceStatsInput) -> Vec<String> {
    let instances_loaded = input
        .loaded_maps
        .iter()
        .filter(|&&map| map_is_dungeon(dbc, map))
        .count();
    let players_in_instances = input
        .online_maps
        .iter()
        .filter(|&&map| map_is_dungeon(dbc, map))
        .count();

    let mut saved_copies: HashSet<u32> = HashSet::new();
    let mut players_bound = 0_usize;
    for &(instance_id, map, character) in &input.census {
        if !map_is_dungeon(dbc, map) {
            continue;
        }
        saved_copies.insert(instance_id);
        if character.is_some_and(|guid| input.online_characters.contains(&guid)) {
            players_bound += 1;
        }
    }
    // One group bind is one `AddGroup` upstream; the census is already filtered to groups the
    // registry still holds, because `~Group` drops the group from every state it bound. The copies
    // themselves are already in `saved_copies` through the character census, which walks every
    // `instance` row.
    let groups_bound = input.group_census.len();

    vec![
        format!("instances loaded: {instances_loaded}"),
        format!("players in instances: {players_in_instances}"),
        format!("instance saves: {}", saved_copies.len()),
        format!("players bound: {players_bound}"),
        format!("groups bound: {groups_bound}"),
    ]
}

#[cfg(test)]
mod tests {
    /// The shipped `Instance.ResetTimeHour`.
    const RESET_HOUR: u32 = 4;

    use super::*;

    use crate::world::harness::TestMap;

    /// Shadowfang Keep's map id, a soft (non-raid) dungeon: `instance_template.reset_delay = 0`.
    const SOFT_DUNGEON_MAP: u32 = 33;

    /// PIN. `GetBoundInstanceSaveForSelfOrGroup` weighs three binds in a fixed order, and the order
    /// is the finding: **the player's own PERMANENT bind wins over their group's**, but their own
    /// TEMPORARY bind loses to it. Getting the middle rank wrong is what sends a raider who has
    /// killed a boss into their group's fresh copy instead of their own locked one.
    ///
    /// Mutation-checked: swapping `own_permanent().or(self.group)` to `self.group.or(...)` fails the
    /// first assert, and dropping the trailing `.or(self.own)` fails the third.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
    /// (:15544)
    #[test]
    fn a_permanent_self_bind_outranks_the_group_but_a_temporary_one_does_not() {
        // Arrange/Act/Assert: own permanent (copy 10) beats the group's copy 20.
        assert_eq!(
            SelfOrGroupBind {
                own: Some((10, true)),
                group: Some((20, false)),
            }
            .copy(),
            Some(10),
            "a permanent self-bind is consulted first"
        );
        // Own TEMPORARY loses to the group's — the party's copy is the one they all enter.
        assert_eq!(
            SelfOrGroupBind {
                own: Some((10, false)),
                group: Some((20, false)),
            }
            .copy(),
            Some(20),
            "a temporary self-bind ranks BELOW the group bind"
        );
        // With no group bind the temporary self-bind is still honoured — upstream's third arm.
        assert_eq!(
            SelfOrGroupBind {
                own: Some((10, false)),
                group: None,
            }
            .copy(),
            Some(10),
            "a temporary self-bind is the last resort, not ignored"
        );
        assert_eq!(
            SelfOrGroupBind {
                own: None,
                group: None,
            }
            .copy(),
            None,
            "holding none of the three means a fresh copy"
        );
    }

    /// PIN, and the heart of the finding: **a grouped entry binds the GROUP, not the player.** This
    /// port used to write one `character_instance` row per entering member, so a raid lockout was N
    /// per-character rows that happened to agree rather than one shared object.
    ///
    /// The second half is the payoff that model buys: a member zoning into a copy their group has
    /// already locked inherits the lock (and exactly one `SMSG_INSTANCE_SAVE_CREATED`), which is
    /// how a late joiner becomes saved to a raid in progress.
    ///
    /// Mutation-checked: returning `BindPlayer` from the `in_group` arm fails the second assert;
    /// dropping the `Some((_, true)) => InheritGroupLock` arm fails the fourth.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::Add` (:1947-2033)
    #[test]
    fn a_grouped_entry_binds_the_group_and_a_locked_group_locks_the_entrant() {
        let solo = |own| SelfOrGroupBind { own, group: None };

        // Solo, no bind: the PLAYER binds.
        assert_eq!(
            plan_entry_bind(solo(None), false),
            EntryBindPlan {
                action: EntryBind::BindPlayer,
                drop_solo_bind: false
            }
        );
        // Grouped, no bind anywhere: the GROUP binds, not the player.
        assert_eq!(
            plan_entry_bind(solo(None), true),
            EntryBindPlan {
                action: EntryBind::BindGroup,
                drop_solo_bind: false
            }
        );
        // Grouped into a copy the group merely holds: nothing is written.
        assert_eq!(
            plan_entry_bind(
                SelfOrGroupBind {
                    own: None,
                    group: Some((20, false))
                },
                true
            ),
            EntryBindPlan {
                action: EntryBind::KeepGroupBind,
                drop_solo_bind: false
            }
        );
        // Grouped into a copy the group has LOCKED: the entrant is locked to it too.
        assert_eq!(
            plan_entry_bind(
                SelfOrGroupBind {
                    own: None,
                    group: Some((20, true))
                },
                true
            ),
            EntryBindPlan {
                action: EntryBind::InheritGroupLock,
                drop_solo_bind: false
            }
        );
        // "Solo saves should be reset when entering a group": a temporary self-bind is dropped, and
        // the group adopts the copy. The player does NOT keep a row of their own.
        assert_eq!(
            plan_entry_bind(solo(Some((10, false))), true),
            EntryBindPlan {
                action: EntryBind::BindGroup,
                drop_solo_bind: true
            }
        );
        // A permanent self-bind is untouched by grouping — upstream never reaches the group arm.
        assert_eq!(
            plan_entry_bind(
                SelfOrGroupBind {
                    own: Some((10, true)),
                    group: Some((20, true))
                },
                true
            ),
            EntryBindPlan {
                action: EntryBind::AlreadyLocked,
                drop_solo_bind: false
            },
            "a permanently locked raider is neither re-bound nor stripped of their lock"
        );
    }

    /// The three-way precedence `GetBoundInstanceSaveForSelfOrGroup` resolves, as the map-side
    /// mirror the entrance gate reads: the player's own bind, overwritten by their GROUP's, unless
    /// their own is PERMANENT — quoted from the oracle, "the player's permanent player bind is taken
    /// into consideration first, then the player's group bind and finally the solo bind".
    ///
    /// This corrects a divergence the previous owner-keyed mirror carried: it filed each binding
    /// under a single owner key, so joining a party made the player's own copies stop counting
    /// outright. Upstream never drops a solo bind on a membership change — only `DungeonMap::Add`
    /// does, on the entry itself — so a grouped player whose party holds no bind for a map still
    /// resolves into their own copy of it.
    ///
    /// Mutation-checked: drop the permanent overlay and the third case answers 303; drop the group
    /// overlay and the second answers 101; drop the `own` seed and the fourth answers nothing.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstanceSaveForSelfOrGroup`
    /// (:15544)
    #[test]
    fn a_group_bind_overlays_a_players_own_unless_the_players_own_is_permanent() {
        fn bind(map: u32, instance_id: u32, permanent: bool) -> PlayerInstanceBind {
            PlayerInstanceBind {
                map,
                instance_id,
                reset_unix: 0,
                permanent,
                can_reset: !permanent,
            }
        }
        // Deadmines (36) held solo and temporarily; Stratholme (329) held solo and PERMANENTLY.
        let own = [bind(36, 101, false), bind(329, 202, true)];
        // The group holds a different copy of each.
        let group = [bind(36, 303, false), bind(329, 404, false)];

        assert_eq!(
            merge_bind_mirror(&own, &[]),
            HashMap::from([(36, 101), (329, 202)]),
            "an ungrouped player mirrors their own binds, permanent or not"
        );
        assert_eq!(
            merge_bind_mirror(&own, &group),
            HashMap::from([(36, 303), (329, 202)]),
            "the group's bind wins over a temporary solo bind and loses to a permanent one"
        );
        assert_eq!(
            merge_bind_mirror(&[bind(36, 101, false)], &group),
            HashMap::from([(36, 303), (329, 404)]),
            "a group bind for a map the player holds nothing on is theirs to enter"
        );
        assert_eq!(
            merge_bind_mirror(&[], &group),
            HashMap::from([(36, 303), (329, 404)]),
            "a player with no binds of their own mirrors their group's"
        );
    }

    /// The player cap, on both of the axes `GetPlayersCountExceptGMs() >= GetMaxPlayers()` turns on.
    ///
    /// GREEN-ON-ARRIVAL PIN — the cap was already enforced; this extracts the predicate the registry
    /// arm applied inline so it can be pinned at all. Mutation-checked: dropping either
    /// `entrant_gm_level == 0` or `max_players > 0` fails a case below, and flipping `>=` to `>`
    /// fails the at-cap case.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetAreaTriggerLockStatus`
    #[test]
    fn a_full_dungeon_copy_refuses_a_player_and_never_a_game_master() {
        // A Deadmines copy holding four of its five: room for one more.
        assert!(!instance_refuses_entrant(0, 4, 5));
        // At the cap: refused. `>=`, not `>`.
        assert!(instance_refuses_entrant(0, 5, 5));
        // Over the cap (a copy that shrank its template): still refused.
        assert!(instance_refuses_entrant(0, 9, 5));
        // A Game Master enters a full copy — `IsGameMaster()` short-circuits the lock status.
        assert!(!instance_refuses_entrant(1, 5, 5));
        // …and the Game Masters already inside were never counted: `GetPlayersCountExceptGMs`
        // filters them out before the comparison, which is why the caller passes a GM-free count.
        assert!(!instance_refuses_entrant(0, 4, 5));
        // A map with no configured cap (battlegrounds, template-less maps) admits everyone.
        assert!(!instance_refuses_entrant(0, 80, 0));
    }

    /// `Map.dbc` `InstanceType` 1 (`MAP_INSTANCE`), by number: the enum lives in `wow_world_base`,
    /// which this crate reaches only through `wow_dbc`.
    /// upstream: classic/src/game/Server/DBCStructure.h `MapEntry::IsDungeon`
    const MAP_INSTANCE: u8 = 1;

    fn at(map: u32, x: f32) -> super::super::Position {
        super::super::Position {
            map,
            zone: 0,
            x,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// The dbc + entrance data a relog is resolved against: Shadowfang Keep as an instanceable map
    /// with its own entrance trigger, just inside the door.
    fn relog_fixture() -> (
        dbc::Dbc,
        ServerConfig,
        HashMap<u32, entities::AreaTriggerTeleport>,
    ) {
        let mut dbc = dbc::Dbc::empty();
        dbc.push_map(SOFT_DUNGEON_MAP, MAP_INSTANCE, false);
        (
            dbc,
            ServerConfig::default(),
            // The arrival spot just INSIDE the door — on the instance map, not the continent.
            HashMap::from([(
                SOFT_DUNGEON_MAP,
                entities::AreaTriggerTeleport {
                    entry: 121,
                    target: at(SOFT_DUNGEON_MAP, -150.0),
                    required_level: 0,
                    required_item: 0,
                    required_item2: 0,
                    required_quest: 0,
                    condition_id: 0,
                    status_failed_text: crate::locales::LocaleText::default(),
                },
            )]),
        )
    }

    /// The finding's substance: this policy was unreachable at runtime, because the session ejected
    /// every relogging character to the parent continent and cleared their instance id before the
    /// registry ever saw them. Mutation-checked: making the resolver answer
    /// `templates[map].ghost_entrance` with `instance_id: None` — which is exactly what the session
    /// did — fails all three asserts here.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`
    #[test]
    fn a_quick_relog_inside_a_live_copy_resumes_in_place_not_on_the_continent() {
        // Arrange: logged out 60 seconds ago, deep inside copy 7 of Shadowfang Keep, still bound.
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let (dbc, config, entrances) = relog_fixture();
        let deep_inside = at(SOFT_DUNGEON_MAP, -400.0);

        // Act
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, SOFT_DUNGEON_MAP, Some(7)),
            Some(7),
            "a saved copy on an instanceable map is resolved"
        );
        let relocation = relog_placement(&entrances, guid, deep_inside, Some(7), true, 60);

        // Assert
        assert_eq!(
            relocation.position, deep_inside,
            "a quick relog on a live binding stays exactly where it logged out"
        );
        assert_eq!(relocation.instance_id, Some(7), "and in the same copy");
        assert_eq!(
            relocation.position.map, SOFT_DUNGEON_MAP,
            "never ejected to the parent continent"
        );
    }

    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`
    /// (`time_diff > 15 * MINUTE` with a live `state`)
    #[test]
    fn a_long_relog_lands_at_the_entrance_of_the_copy_it_still_holds() {
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let (_dbc, _config, entrances) = relog_fixture();

        let relocation = relog_placement(
            &entrances,
            guid,
            at(SOFT_DUNGEON_MAP, -400.0),
            Some(7),
            true,
            RELOCATE_AFTER_OFFLINE_SECS + 60,
        );

        // The instance's OWN entrance (still map 33), and the same copy.
        assert_eq!(relocation.position, at(SOFT_DUNGEON_MAP, -150.0));
        assert_eq!(relocation.instance_id, Some(7));
    }

    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (the `!state` arm)
    #[test]
    fn a_relog_into_a_copy_it_is_no_longer_bound_to_asks_for_a_fresh_one_at_the_entrance() {
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let (_dbc, _config, entrances) = relog_fixture();

        let relocation = relog_placement(
            &entrances,
            guid,
            at(SOFT_DUNGEON_MAP, -400.0),
            Some(7),
            false,
            0,
        );

        assert_eq!(relocation.position, at(SOFT_DUNGEON_MAP, -150.0));
        assert_eq!(relocation.instance_id, Some(entities::FRESH_INSTANCE));
    }

    /// `Instance.DisableRelocate` turns the whole arm off, as upstream's
    /// `CONFIG_BOOL_DISABLE_INSTANCE_RELOCATE` does. Also covers a map with no entrance trigger in
    /// the data: upstream logs and leaves the character put rather than guess a spot.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`
    #[test]
    fn the_relocation_is_skipped_when_disabled_or_when_the_map_has_no_entrance() {
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let deep_inside = at(SOFT_DUNGEON_MAP, -400.0);
        let (dbc, mut config, entrances) = relog_fixture();

        // The config switch: no copy is even resolved, so no bind lookup runs.
        config.instance.disable_relocate = true;
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, SOFT_DUNGEON_MAP, Some(7)),
            None,
            "Instance.DisableRelocate turns the arm off before anything is read"
        );

        // No entrance trigger leads into this map.
        let relocation = relog_placement(
            &HashMap::new(),
            guid,
            deep_inside,
            Some(7),
            true,
            RELOCATE_AFTER_OFFLINE_SECS + 60,
        );
        assert_eq!(
            relocation.position, deep_inside,
            "a missing entrance leaves the character put; it does not invent a spot"
        );
        let _ = entrances;
    }

    /// A continent login must not be touched at all — the whole arm is gated on the saved map being
    /// instanceable, and a fresh-copy request has nothing to resolve either.
    /// upstream: `if (GetInstanceId() && ...)`.
    #[test]
    fn a_continent_login_is_left_alone() {
        let (dbc, config, _entrances) = relog_fixture();

        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, 0, None),
            None,
            "a character with no saved copy resolves nothing"
        );
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, 0, Some(3)),
            None,
            "a stale copy id on a non-instanceable map resolves nothing"
        );
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, SOFT_DUNGEON_MAP, Some(0)),
            None,
            "the continent copy of an instanceable map resolves nothing"
        );
        assert_eq!(
            relog_copy_to_resolve(
                &config,
                &dbc,
                Arrival::SignOn,
                SOFT_DUNGEON_MAP,
                Some(entities::FRESH_INSTANCE)
            ),
            None,
            "a request for a fresh copy has no binding to check"
        );
    }

    /// `.appear` binds only a GM with no bind for the map whose group (if any) holds none either:
    /// the group when the GM leads it, else the GM alone.
    /// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGonameCommand` (:589-606)
    #[test]
    fn appear_binds_the_gm_or_the_group_they_lead_only_when_unbound() {
        assert_eq!(
            plan_appear_bind(None, None, false, false),
            Some(AppearBind::Player),
            "an ungrouped GM with no bind is bound to the target's copy"
        );
        assert_eq!(
            plan_appear_bind(None, None, true, true),
            Some(AppearBind::Group),
            "a GM leading an unbound group binds the group"
        );
        assert_eq!(
            plan_appear_bind(None, None, true, false),
            Some(AppearBind::Player),
            "a grouped non-leader binds alone"
        );
        assert_eq!(
            plan_appear_bind(Some((5, false)), None, false, false),
            None,
            "a GM already bound to the map is not bound to another copy"
        );
        assert_eq!(
            plan_appear_bind(None, Some((4, false)), true, true),
            None,
            "a group already bound to the map is left alone"
        );
    }

    /// The live `.appear` bug: an ungrouped GM appeared at a player in Deadmines copy 4 and stood
    /// alone in a brand-new copy 5. The GM's worldport arrived stamped with copy 4, but the
    /// registry re-ran `Player::LoadFromDB`'s relog relocation on it; the GM holds no bind to copy
    /// 4, so it took the "binding is gone" arm and asked for a fresh copy at the entrance. A
    /// worldport keeps the copy it was stamped with; only a sign-on is relocated.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (:14347-14358) is the
    /// only caller of the relocate; `Player::TeleportTo` never runs it.
    #[tokio::test]
    async fn a_worldport_into_a_stamped_copy_is_never_relocated() {
        // Arrange: copy 4 of the dungeon, which the traveller holds no bind to.
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let (dbc, config, entrances) = relog_fixture();
        let beside_target = at(SOFT_DUNGEON_MAP, -400.0);
        assert_eq!(
            relog_placement(&entrances, guid, beside_target, Some(4), false, 0).instance_id,
            Some(entities::FRESH_INSTANCE),
            "precondition: a resolved copy the traveller is not bound to asks for a fresh one"
        );

        // Act / Assert: the pure guard — the copy is resolved for a sign-on only.
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::Worldport, SOFT_DUNGEON_MAP, Some(4)),
            None,
            "a worldport resolves no copy, so no bind lookup can send it elsewhere"
        );
        assert_eq!(
            relog_copy_to_resolve(&config, &dbc, Arrival::SignOn, SOFT_DUNGEON_MAP, Some(4)),
            Some(4),
            "a sign-on into the same copy is still resolved"
        );

        // Act / Assert: the whole resolver, as the registry calls it (the harness pool never
        // connects; a worldport has nothing to look up).
        let pool = TestMap::new().map().sim.pool.clone();
        let groups = groups::GroupRegistry::default();
        let relocation = resolve_relog_relocation(
            RelogContext {
                pool: &pool,
                dbc: &dbc,
                config: &config,
                map_entrance_triggers: &entrances,
                groups: &groups,
            },
            Arrival::Worldport,
            guid,
            beside_target,
            Some(4),
            0,
        )
        .await;
        assert_eq!(
            relocation.instance_id,
            Some(4),
            "the GM lands in the target's copy"
        );
        assert_eq!(
            relocation.position, beside_target,
            "beside the target, not at the entrance"
        );
    }

    #[test]
    fn a_quick_relog_on_an_intact_bind_stays_put() {
        // Arrange / Act / Assert: the common case — step out for a minute, come back where you were.
        assert_eq!(relog_instance_action(true, 60), RelogInstance::Stay);
        // Right up to the boundary: upstream's test is `>`, so exactly 15 minutes still stays.
        assert_eq!(
            relog_instance_action(true, RELOCATE_AFTER_OFFLINE_SECS),
            RelogInstance::Stay
        );
    }

    #[test]
    fn a_long_relog_resumes_at_the_entrance_of_the_copy_it_is_still_bound_to() {
        // Arrange / Act / Assert: past 15 minutes the character is moved to the door but keeps the
        // copy — this is the arm an empty-copy-liveness check could never reach, because a copy
        // lingers for Instance.UnloadDelay (30 min) after emptying.
        assert_eq!(
            relog_instance_action(true, RELOCATE_AFTER_OFFLINE_SECS + 1),
            RelogInstance::ResumeAtEntrance
        );
        assert_eq!(
            relog_instance_action(true, 29 * 60),
            RelogInstance::ResumeAtEntrance
        );
    }

    #[test]
    fn a_vanished_bind_always_lands_in_a_fresh_copy_at_the_entrance() {
        // Arrange / Act / Assert: with no binding there is nothing to rejoin, however brief the
        // absence — upstream's `!state` arm builds a new instance around the relocated player.
        assert_eq!(
            relog_instance_action(false, 0),
            RelogInstance::FreshCopyAtEntrance
        );
        assert_eq!(
            relog_instance_action(false, 60 * 60),
            RelogInstance::FreshCopyAtEntrance
        );
    }

    /// The whole rule the reset sweep applies, now that the stamp it reads is maintained.
    ///
    /// Mutation-checked: invert the `occupied` guard and only these two asserts fail. The clause
    /// that used to sit beside it — "…unless a soft dungeon's copy is still loaded" — is deliberately
    /// gone: it was a workaround for a stamp that nothing re-armed, and with
    /// [`reset_stamp_on_unload`] wired it would keep a copy alive past its real reset.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
    /// `MapPersistentStateManager::_ResetInstance` (:847-868)
    #[test]
    fn a_soft_copy_with_players_inside_has_its_reset_held_out() {
        let occupied = [(0, 0), (36, 11), (36, 11), (36, 12), (409, 3), (489, 5)];
        assert_eq!(
            soft_copies_in_use(occupied.into_iter(), |map| map == 36),
            [(36, 11), (36, 12)].into_iter().collect(),
            "the 5-man's two copies, once each; no continent, no raid, no battleground"
        );
    }

    #[test]
    fn only_players_still_inside_defer_an_expired_copies_reset() {
        assert!(!expired_instance_is_reapable(true));
        assert!(expired_instance_is_reapable(false));
    }

    /// The stamp a FRESH copy's row carries, on both arms of the only fork between a 5-man and a
    /// raid at creation. Read by number from `MapPersistentStateMgr.h:41`
    /// (`#define NORMAL_INSTANCE_RESET_TIME 30 * MINUTE`).
    ///
    /// Mutation-checked: make the fork always take the raid arm and the first assert fails alone
    /// (`t + 1800` against a time snapped to the reset hour); nothing else in the suite reads the
    /// stamp a fresh copy takes.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
    /// `MapPersistentStateManager::AddPersistentState` (:646-654)
    #[test]
    fn a_fresh_copy_takes_the_normal_dungeon_stamp_and_a_raid_takes_its_global_lockout() {
        assert_eq!(entities::NORMAL_INSTANCE_RESET_TIME, 30 * 60);
        let now = 1_700_000_000_i64;
        // The scheduler's instant for this map — deliberately NOT what the per-copy computation
        // would produce, so an implementation that recomputes instead of reading fails here.
        let scheduled = entities::next_raid_reset(now, 3, RESET_HOUR) + 11 * 24 * 60 * 60;
        assert_eq!(
            fresh_dungeon_reset(now, 0, Some(scheduled), RESET_HOUR),
            now + 30 * 60,
            "a normal dungeon: half an hour from creation, whatever any raid schedule says"
        );
        assert_eq!(
            fresh_dungeon_reset(now, 3, Some(scheduled), RESET_HOUR),
            scheduled,
            "a raid: the map's ONE scheduled global lockout, shared by every copy"
        );
        assert_eq!(
            fresh_dungeon_reset(now, 3, None, RESET_HOUR),
            entities::next_raid_reset(now, 3, RESET_HOUR),
            "a raid whose schedule could not be read still gets a lockout, computed per copy"
        );
        assert_ne!(
            fresh_dungeon_reset(now, 3, Some(scheduled), RESET_HOUR),
            fresh_dungeon_reset(now, 0, Some(scheduled), RESET_HOUR),
            "the two arms are genuinely different values on this input"
        );
    }

    /// The re-arm this port was missing entirely: upstream keeps UNLOAD and RESET as two separate
    /// events, and an emptied *normal* dungeon has its reset pushed a full window out — which is
    /// what lets a party step outside, or ride out a restart, without losing the copy they are in
    /// the middle of. A raid is excluded by the `!IsRaid()` guard; its lockout is the point of it.
    ///
    /// Mutation-checked: drop the `reset_delay_days == 0` guard and the raid assert fails alone —
    /// the raid lockout has no other pin that would notice a copy's global reset being overwritten
    /// with `now + 30 min`.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::SetResetSchedule` (:2170-2187), from
    /// `DungeonMap::Remove` (:2074)
    #[test]
    fn an_emptied_normal_dungeon_re_arms_its_reset_and_a_raid_keeps_its_lockout() {
        let now = 1_700_000_000_i64;
        assert_eq!(reset_stamp_on_unload(0, now), Some(now + 30 * 60));
        assert_eq!(
            reset_stamp_on_unload(3, now),
            None,
            "a raid's lockout is never re-armed by its copy emptying"
        );
        assert_eq!(
            reset_stamp_on_unload(7, now),
            None,
            "…whatever its reset period"
        );
    }

    /// The two guards `INSTANCE_RESET_ALL` shares between its solo and group arms.
    ///
    /// The raid skip is the one that matters: this routine used to walk a store that held soft
    /// 5-man bindings only, so raids were excluded by construction. Reading the same
    /// `character_instance` / `group_instance` tables upstream reads puts every raid lockout the
    /// character holds behind this one predicate.
    ///
    /// Mutation-checked: drop the `kind != 2` term and the Molten Core assert fails alone; drop the
    /// `can_reset` term and the locked-copy assert fails alone.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::ResetInstances` (:1373) and
    /// classic/src/game/Entities/Player.cpp `Player::ResetInstances` (:15672); `MAP_RAID = 2` from
    /// classic/src/game/Server/DBCEnums.h:103
    #[test]
    fn reset_all_instances_skips_raids_and_permanently_locked_copies() {
        // A normal dungeon nobody has locked: the only case that resets.
        assert!(instance_reset_all_admits(Some(1), true));
        // "the reset all instances method can only reset normal maps"
        assert!(
            !instance_reset_all_admits(Some(2), true),
            "a raid lockout survives .resetinstances"
        );
        // `!state->CanReset()` — somebody holds a permanent bind to the copy.
        assert!(
            !instance_reset_all_admits(Some(1), false),
            "a permanently locked copy is never reset"
        );
        // `!entry` — a map `Map.dbc` does not know.
        assert!(!instance_reset_all_admits(None, true));
    }

    // -----------------------------------------------------------------------
    // The `.instance` GM sub-table.
    // -----------------------------------------------------------------------

    /// Molten Core: `Map.dbc` `InstanceType` 2 (`MAP_RAID`).
    const MAP_RAID: u8 = 2;
    /// Warsong Gulch: `Map.dbc` `InstanceType` 3 (`MAP_BATTLEGROUND`) — `Instanceable()` but NOT
    /// `IsDungeon()`, which is the distinction every `.instance stats` counter turns on.
    const MAP_BATTLEGROUND: u8 = 3;

    /// One 5-man, one raid, one battleground and one continent, each with its display name — the
    /// four `Map.dbc` `InstanceType`s the `.instance` readouts have to tell apart.
    fn instance_dbc() -> dbc::Dbc {
        let mut dbc = dbc::Dbc::empty();
        for (map, kind, name) in [
            (SOFT_DUNGEON_MAP, MAP_INSTANCE, "Shadowfang Keep"),
            (36, MAP_INSTANCE, "The Deadmines"),
            (409, MAP_RAID, "Molten Core"),
            (489, MAP_BATTLEGROUND, "Warsong Gulch"),
            (0, 0, "Azeroth"),
        ] {
            dbc.push_map(map, kind, kind == MAP_BATTLEGROUND);
            dbc.maps
                .rows
                .last_mut()
                .expect("just pushed")
                .map_name
                .en_gb = name.to_owned();
        }
        dbc
    }

    /// The two guards `.instance unbind` applies to each of the player's binds. The second one is
    /// the easy one to lose: the copy the holder is standing IN is never unbound, and upstream
    /// prints nothing for it at all — no line, no counter increment.
    ///
    /// Mutation-checked: dropping `bind_map != current_map` fails the "standing inside" cases, and
    /// dropping the `map_filter` term fails the single-map cases.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceUnbindCommand` (:6088-6091)
    #[test]
    fn unbind_skips_the_map_you_are_standing_on_and_honours_the_map_filter() {
        // Arrange / Act / Assert — the `all` form (no filter), caller out on the continent.
        assert!(instance_unbind_admits(SOFT_DUNGEON_MAP, 0, None));
        assert!(instance_unbind_admits(409, 0, None));
        // …and standing INSIDE Shadowfang Keep, its own bind is spared while the others go.
        assert!(!instance_unbind_admits(
            SOFT_DUNGEON_MAP,
            SOFT_DUNGEON_MAP,
            None
        ));
        assert!(instance_unbind_admits(409, SOFT_DUNGEON_MAP, None));
        // The single-map form keeps only that map.
        assert!(instance_unbind_admits(
            SOFT_DUNGEON_MAP,
            0,
            Some(SOFT_DUNGEON_MAP)
        ));
        assert!(!instance_unbind_admits(409, 0, Some(SOFT_DUNGEON_MAP)));
        // Both guards apply: naming the map you are standing in still unbinds nothing.
        assert!(!instance_unbind_admits(
            SOFT_DUNGEON_MAP,
            SOFT_DUNGEON_MAP,
            Some(SOFT_DUNGEON_MAP)
        ));
        // `mapid = atoi(args)` makes map 0 a real filter value, not a "no filter" sentinel.
        assert!(instance_unbind_admits(0, SOFT_DUNGEON_MAP, Some(0)));
    }

    /// The `.instance listbinds` transcript: the player's own binds and their count, then the
    /// group's and theirs. The group line is printed whether or not the player is in a group —
    /// upstream zeroes the counter before the group block and prints it unconditionally.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand` (:6019)
    #[test]
    fn listbinds_prints_the_player_section_then_the_group_section_each_with_its_count() {
        // Arrange — a permanent Molten Core lockout and a soft Shadowfang copy of their own, plus
        // one soft copy their group holds. `now = 0`, so every TTR is its reset stamp.
        let dbc = instance_dbc();
        let player_binds = [
            PlayerInstanceBind {
                map: SOFT_DUNGEON_MAP,
                instance_id: 200,
                reset_unix: 90,
                permanent: false,
                can_reset: true,
            },
            PlayerInstanceBind {
                map: 409,
                instance_id: 100,
                reset_unix: 3_600,
                permanent: true,
                can_reset: false,
            },
        ];
        let group_binds = [PlayerInstanceBind {
            map: SOFT_DUNGEON_MAP,
            instance_id: 202,
            reset_unix: 3_600,
            permanent: false,
            can_reset: true,
        }];

        // Act
        let lines = instance_bind_lines(
            &dbc,
            crate::locales::DEFAULT_LOCALE,
            &player_binds,
            &group_binds,
            0,
        );

        // Assert
        assert_eq!(
            lines,
            vec![
                "map: 33 (Shadowfang Keep) inst: 200 perm: no canReset: yes TTR: 1m30s".to_owned(),
                "map: 409 (Molten Core) inst: 100 perm: yes canReset: no TTR: 1h".to_owned(),
                "player binds: 2".to_owned(),
                "map: 33 (Shadowfang Keep) inst: 202 perm: no canReset: yes TTR: 1h".to_owned(),
                "group binds: 1".to_owned(),
            ]
        );

        // …and a player with nothing bound still gets both counters.
        assert_eq!(
            instance_bind_lines(&dbc, crate::locales::DEFAULT_LOCALE, &[], &[], 0),
            vec!["player binds: 0".to_owned(), "group binds: 0".to_owned()]
        );
    }

    /// The five `.instance stats` counters, on every branch that can move them.
    ///
    /// The battleground rows are the point of the fixture: `GetNumInstances`,
    /// `GetNumPlayersInInstances` and `GetStatistics` all gate on `MapEntry::IsDungeon()`
    /// (`MAP_INSTANCE || MAP_RAID`), NOT `Instanceable()` — which is the one that also admits
    /// `MAP_BATTLEGROUND`. Counting loaded copies by "has a non-zero instance id" would sweep every
    /// battleground in.
    ///
    /// The offline rows are the other point: `m_playerList`/`m_groupList` hold live pointers, torn
    /// down in `~Player`/`~Group`, so an offline character's surviving `character_instance` row and
    /// a disbanded group's lingering copy are both invisible to upstream's counters.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceStatsCommand` (:6121) over
    /// classic/src/game/Maps/MapManager.cpp (:285/:299) and
    /// classic/src/game/Maps/MapPersistentStateMgr.cpp `GetStatistics` (:957)
    #[test]
    fn stats_counts_only_dungeons_and_only_live_holders() {
        // Arrange
        let dbc = instance_dbc();
        let online_player = ObjectGuid::from_high_counter(shared::HighGuid::Player, 42);
        let offline_player = ObjectGuid::from_high_counter(shared::HighGuid::Player, 43);
        let input = InstanceStatsInput {
            // A 5-man, a raid, a battleground and a continent are all loaded; two are dungeons.
            loaded_maps: vec![SOFT_DUNGEON_MAP, 409, 489, 0],
            // Two players inside dungeons, one in a battleground, one on a continent.
            online_maps: vec![SOFT_DUNGEON_MAP, 409, 489, 0],
            online_characters: HashSet::from([online_player.counter()]),
            census: vec![
                // A Molten Core copy: one online and one offline character bound to it.
                (100, 409, Some(online_player.counter())),
                (100, 409, Some(offline_player.counter())),
                // A Shadowfang Keep copy the online character holds — a 5-man bind is a row here
                // now, in the same table as the raid bind above.
                (200, SOFT_DUNGEON_MAP, Some(online_player.counter())),
                // A Deadmines copy only the offline character holds: still a save, but its holder
                // is not in `m_playerList`, so it is not a bound player.
                (201, 36, Some(offline_player.counter())),
                // A Warsong Gulch copy — not a dungeon, so neither a save nor a bound player.
                (101, 489, Some(online_player.counter())),
                // A copy with no character bound to it at all (a group holds it) — still a save.
                (202, SOFT_DUNGEON_MAP, None),
            ],
            // Group 7 holds the raid copy AND the 5-man copy 202. Pre-filtered by the caller to
            // groups the registry still has, which is what drops a disbanded group's bind.
            group_census: vec![(100, 7), (202, 7)],
        };

        // Act
        let lines = instance_stat_lines(&dbc, &input);

        // Assert
        assert_eq!(
            lines,
            vec![
                // Shadowfang Keep and Molten Core; Warsong Gulch and Azeroth are not dungeons.
                "instances loaded: 2".to_owned(),
                "players in instances: 2".to_owned(),
                // Molten Core copy 100 plus dungeon copies 200, 201, 202 — an offline holder still
                // keeps their copy alive, so it is a save. Copy 101 is a battleground copy, so it
                // is not counted at all.
                "instance saves: 4".to_owned(),
                // The online character's Molten Core row and their Shadowfang row. The offline
                // character's rows are invisible, exactly as `m_playerList` is (it holds `Player*`,
                // torn down in `~Player`), and the battleground row is not on a dungeon.
                "players bound: 2".to_owned(),
                // Group 7's two binds — the raid lockout and the 5-man copy — now that both live in
                // `group_instance`. A disbanded group's rows never reach the census.
                "groups bound: 2".to_owned(),
            ]
        );
    }

    #[test]
    fn resolve_instance_id_maps_requests_to_continents_or_fresh_instances() {
        use crate::entities::FRESH_INSTANCE;

        // A continent (or no request) is always instance 0.
        assert_eq!(
            resolve_instance_id(None, Some(0)),
            InstanceResolution::Fixed(0)
        );
        assert_eq!(
            resolve_instance_id(Some(0), Some(1)),
            InstanceResolution::Fixed(0)
        );
        // A fresh-instance request on an instanceable map allocates; on a continent it is clamped.
        assert_eq!(
            resolve_instance_id(Some(FRESH_INSTANCE), Some(1)),
            InstanceResolution::Fresh
        );
        assert_eq!(
            resolve_instance_id(Some(FRESH_INSTANCE), Some(2)),
            InstanceResolution::Fresh
        );
        assert_eq!(
            resolve_instance_id(Some(FRESH_INSTANCE), Some(0)),
            InstanceResolution::Fixed(0)
        );
        // An unknown target map cannot honour a fresh request.
        assert_eq!(
            resolve_instance_id(Some(FRESH_INSTANCE), None),
            InstanceResolution::Fixed(0)
        );
        // A concrete instance id passes through for an INSTANCEABLE map (re-entry/binding).
        assert_eq!(
            resolve_instance_id(Some(7), Some(1)),
            InstanceResolution::Fixed(7)
        );
        // ...but a stale non-zero id on a CONTINENT clamps to 0 — a continent has no instance copies,
        // and honouring it stranded grouped bots on a phantom continent shard (no transports, isolated
        // from the master, mis-typed as a dungeon).
        assert_eq!(
            resolve_instance_id(Some(1), Some(0)),
            InstanceResolution::Fixed(0)
        );
        assert_eq!(
            resolve_instance_id(Some(5), None),
            InstanceResolution::Fixed(0)
        );
    }

    /// PIN, and the whole point of the raid global-reset scheduler existing: when a raid map's
    /// weekly reset comes due, **everyone still standing in one of its copies is thrown out**, and
    /// this is the fourth and last writer of `m_InstanceValid`.
    ///
    /// This drives the real map-side reset handler — the one `MapCommand::GlobalInstanceReset`
    /// dispatches to — and then drives the real eviction clock over the top of it, because the two
    /// have to agree: the flag alone evicts nobody, and the teleport alone would leave a straggler
    /// marked eligible in a copy that no longer exists.
    ///
    /// The **game master is evicted too**. Upstream's `Reset(INSTANCE_RESET_GLOBAL)` loop writes
    /// `m_InstanceValid = false` over `m_mapRefManager` with no `IsGameMaster()` test, and
    /// `TeleportAllPlayersTo` moves them with everyone else; the GM guard that exists lives in the
    /// countdown, which a GM never reaches because the teleport is already in flight.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp `MapPersistantStateResetWorker`
    /// (:880-887) → classic/src/game/Maps/Map.cpp `Map::TeleportAllPlayersTo` (:1716) +
    /// `DungeonMap::Reset` (:1946-1949)
    #[tokio::test]
    async fn a_global_raid_reset_throws_everyone_out_of_the_copy() {
        // Arrange: two raiders and a GM standing in a copy of Molten Core, all bound home to
        // Eastern Kingdoms.
        let mut fixture = TestMap::new().with_map_id(409, 7);
        let raider = fixture.spawn_player(|player| {
            player.home.map = 0;
            player.home.x = 123.0;
        });
        let healer = fixture.spawn_player(|player| player.home.map = 0);
        let gamemaster = fixture.spawn_player(|player| player.home.map = 0);
        fixture.map().sim.gm.mode.insert(gamemaster);
        for guid in [raider, healer, gamemaster] {
            let entitled = matches!(
                fixture.map().sim.map.get(guid),
                Some(Entity::Player(p)) if p.instance_valid
            );
            assert!(
                entitled,
                "every player starts entitled to stand where they are"
            );
        }

        // Act: the map's global reset fires.
        global_instance_reset(fixture.map());

        // Assert: all three lost their claim on the copy — the game master included.
        for guid in [raider, healer, gamemaster] {
            let trespassing = matches!(
                fixture.map().sim.map.get(guid),
                Some(Entity::Player(p)) if !p.instance_valid
            );
            assert!(
                trespassing,
                "the global reset must invalidate every occupant, GM included"
            );
        }

        // Assert: and each was sent to their own home bind, exactly once.
        let teleports: Vec<(ObjectGuid, u32, f32)> = fixture
            .drain_self_commands()
            .into_iter()
            .filter_map(|command| match command {
                MapCommand::TeleportFar { player, dest, .. } => Some((player, dest.map, dest.x)),
                _ => None,
            })
            .collect();
        assert_eq!(
            teleports.len(),
            3,
            "one teleport per occupant, got {teleports:?}"
        );
        let (_, raider_map, raider_x) = teleports
            .iter()
            .find(|&&(who, _, _)| who == raider)
            .copied()
            .expect("the raider must have been sent home");
        assert_eq!(raider_map, 0);
        assert!(
            (raider_x - 123.0).abs() < f32::EPSILON,
            "sent to their OWN bind"
        );

        // Act: the eviction clock runs over the top of the reset for a full minute.
        for _ in 0..200 {
            super::super::homebind::tick_homebind_eviction(fixture.map(), 500);
        }

        // Assert: not one extra teleport. The in-flight guard is what stops the invalidated
        // occupants being re-evicted every tick until their map change lands.
        assert!(
            fixture
                .drain_self_commands()
                .into_iter()
                .all(|command| !matches!(command, MapCommand::TeleportFar { .. })),
            "a reset already in flight must not queue a second teleport per tick"
        );
    }

    /// A global reset of an EMPTY copy writes nothing and sends nothing — upstream's `Reset` takes
    /// its `else` branch straight to the unload when `HavePlayers()` is false, and the eviction loop
    /// never runs.
    #[tokio::test]
    async fn a_global_reset_of_an_empty_copy_is_silent() {
        // Arrange: a copy of Molten Core with nobody in it.
        let mut fixture = TestMap::new().with_map_id(409, 7);

        // Act.
        global_instance_reset(fixture.map());

        // Assert.
        assert!(
            fixture.drain_self_commands().is_empty(),
            "an empty copy's global reset must not queue any work"
        );
    }
}
