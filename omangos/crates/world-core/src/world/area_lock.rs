//! The area-trigger lock ladder: whether one character may stand on the far side of one
//! `areatrigger_teleport` door, and if not, which rung refused them.
//!
//! Upstream asks this question in four places — walking into a portal
//! (`WorldSession::HandleAreaTriggerOpcode`), acknowledging a world port
//! (`WorldSession::HandleMoveWorldportAckOpcode`), a summoning spell (`Spell::CheckCast`), and
//! **logging in** (`WorldSession::HandlePlayerLogin`, the only caller that passes
//! `forceAllChecks = true`). This module is the shared ladder they all mean; the login caller lives
//! in [`super`](super)'s registry loop, which is the one vantage point that can see every input at
//! once — the character's saved sheet, the group registry, the instance bindings in the database and
//! the live map tasks. The portal caller is split the same way: the map task runs the rungs it can
//! answer from the character it holds, and asks the registry ([`transfer_lock_status`]) for the
//! ones that read the live destination copy.
//!
//! upstream: classic/src/game/Entities/Player.cpp [`Player::GetAreaTriggerLockStatus`] +
//! classic/src/game/Globals/SharedDefines.h [`AreaLockStatus`]

use std::collections::HashMap;

use db::PgPool;
use shared::ObjectGuid;
use tokio::sync::oneshot;

use crate::config::ServerConfig;
use crate::entities::{self, AreaTriggerTeleport};
use crate::groups::{GroupKind, GroupRegistry};

/// The PvP rank a character needs before Champions Hall or the Hall of Legends will let them in.
/// upstream: classic/src/game/Chat/Channel.h `ENTER_HALL_RANK`
const ENTER_HALL_RANK: i8 = 6;

/// The `AreaTrigger.dbc` id of Orgrimmar's Hall of Legends door. upstream: the `at->entry == 2527`
/// literal in `Player::GetAreaTriggerLockStatus`.
const AREATRIGGER_HALL_OF_LEGENDS: u32 = 2527;
/// The `AreaTrigger.dbc` id of Stormwind's Champions Hall door. upstream: the `at->entry == 2532`
/// literal in `Player::GetAreaTriggerLockStatus`.
const AREATRIGGER_CHAMPIONS_HALL: u32 = 2532;

/// `Map.dbc`'s `instance_type` for a five-man dungeon. upstream: `MAP_INSTANCE`
/// (classic/src/game/Server/DBCEnums.h).
const MAP_INSTANCE: u32 = 1;
/// `Map.dbc`'s `instance_type` for a raid. upstream: `MAP_RAID`.
const MAP_RAID: u32 = 2;

/// Why a door stayed shut — or [`Ok`](Self::Ok) when it opened.
///
/// Transcribed whole, including the two rungs classic never reaches:
/// [`TooHighLevel`](Self::TooHighLevel) and [`NotAllowed`](Self::NotAllowed) are declared in the
/// enum and handled by `Player::SendTransferAbortedByLockStatus`, but no arm of
/// `GetAreaTriggerLockStatus` returns them in 1.12 (they belong to the expansions' heroic/attunement
/// gates). They are kept so the ladder and the abort message speak the same vocabulary.
///
/// upstream: classic/src/game/Globals/SharedDefines.h [`AreaLockStatus`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    dead_code,
    reason = "TooHighLevel and NotAllowed are members of upstream's AreaLockStatus that no 1.12 arm \
              returns; the enum is transcribed whole so a later caller cannot silently renumber it"
)]
pub(crate) enum AreaLockStatus {
    /// The door opens. upstream: `AREA_LOCKSTATUS_OK` (0).
    Ok,
    /// No trigger, or a destination map `Map.dbc` does not know. upstream:
    /// `AREA_LOCKSTATUS_UNKNOWN_ERROR` (1).
    UnknownError,
    /// Below the trigger's `required_level`. upstream: `AREA_LOCKSTATUS_TOO_LOW_LEVEL` (2).
    TooLowLevel,
    /// Above a maximum level. Unreachable in 1.12. upstream: `AREA_LOCKSTATUS_TOO_HIGH_LEVEL` (3).
    TooHighLevel,
    /// A raid map entered without a raid group. upstream: `AREA_LOCKSTATUS_RAID_LOCKED` (4).
    RaidLocked,
    /// The trigger's `required_quest_done` has not been rewarded. upstream:
    /// `AREA_LOCKSTATUS_QUEST_NOT_COMPLETED` (5).
    QuestNotCompleted,
    /// Neither of the trigger's key items is carried. upstream: `AREA_LOCKSTATUS_MISSING_ITEM` (6).
    MissingItem,
    /// The destination copy has an encounter in progress. upstream:
    /// `AREA_LOCKSTATUS_ZONE_IN_COMBAT` (7).
    ZoneInCombat,
    /// The destination copy is at its player cap. upstream: `AREA_LOCKSTATUS_INSTANCE_IS_FULL` (8).
    InstanceIsFull,
    /// Refused outright. Unreachable in 1.12. upstream: `AREA_LOCKSTATUS_NOT_ALLOWED` (9).
    NotAllowed,
    /// A permanent bind holds the character to a different copy. upstream:
    /// `AREA_LOCKSTATUS_HAS_BIND` (10).
    HasBind,
    /// The per-hour new-dungeon throttle. upstream: `AREA_LOCKSTATUS_TOO_MANY_INSTANCE` (11).
    TooManyInstance,
    /// Below the PvP rank the honour halls demand. upstream: `AREA_LOCKSTATUS_PVP_RANK` (100,
    /// vanilla only).
    PvpRank,
}

/// The two shard knobs that waive a rung for everybody. Both default off, and both exist so an
/// operator can run instance content the 1.12 tables would refuse (a level-capped shard, a raid run
/// with a party).
///
/// upstream: `CONFIG_BOOL_INSTANCE_IGNORE_LEVEL` / `CONFIG_BOOL_INSTANCE_IGNORE_RAID`
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LockRules {
    /// `Instance.IgnoreLevel` — the level rung never refuses.
    pub(crate) ignore_level: bool,
    /// `Instance.IgnoreRaid` — the raid-group rung never refuses.
    pub(crate) ignore_raid: bool,
}

/// Everything the ladder reads off the character trying the door.
///
/// The three `holds_*`/`completed_*` booleans are the *trigger's own* requirements already resolved
/// against this character's bags and quest log. They are answered by the caller because bags and the
/// quest log live on the map-side character while the ladder is evaluated in the registry; the
/// ladder still owns the part that is upstream's — which of the two key items is reported missing,
/// and in what order the rungs are tried.
///
/// upstream: the `this` half of classic/src/game/Entities/Player.cpp
/// [`Player::GetAreaTriggerLockStatus`]
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per yes/no fact upstream's ladder reads off the character; a bitflag would \
              hide which rung each of them answers"
)]
pub(crate) struct LockCandidate {
    /// A Game Master in GM mode skips every rung. upstream: `IsGameMaster()`.
    pub(crate) game_master: bool,
    /// The character's level. upstream: `GetLevel()`.
    pub(crate) level: u8,
    /// Whether they are in a group that is a RAID (a party does not count). upstream:
    /// `GetGroup() && GetGroup()->IsRaidGroup()`.
    pub(crate) in_raid_group: bool,
    /// Whether they carry at least one of `required_item`. upstream:
    /// `HasItemCount(at->requiredItem, 1)`.
    pub(crate) holds_required_item: bool,
    /// Whether they carry at least one of `required_item2`. upstream:
    /// `HasItemCount(at->requiredItem2, 1)`.
    pub(crate) holds_required_item2: bool,
    /// Whether `required_quest` has been *rewarded* (not merely completed in the log). upstream:
    /// `GetQuestRewardStatus(at->requiredQuest)`.
    pub(crate) completed_required_quest: bool,
    /// Their current honour rank's visual rank. upstream: `GetHonorRankInfo().visualRank`.
    pub(crate) visual_honor_rank: i8,
    /// Whether the per-hour new-instance throttle still admits them for the copy
    /// [`LockDestination::bound_copy`] resolves to. upstream:
    /// `CanEnterNewInstance(state ? state->GetInstanceId() : 0)`.
    pub(crate) can_enter_new_instance: bool,
    /// The copy their OWN *permanent* bind to the destination map names, if they hold one.
    /// upstream: `GetBoundInstance(at->target_mapId)` filtered on `pBind->perm`.
    pub(crate) own_permanent_bind: Option<u32>,
    /// The map they are standing on as the ladder runs — the "teleporting around the same map"
    /// exemption reads it. upstream: `GetMapId()`.
    pub(crate) current_map: u32,
}

/// A dungeon or raid copy that is actually running, as the ladder sees it.
///
/// Absent (`None` on [`LockDestination::live_copy`]) means upstream's `sMapMgr.FindMap` found
/// nothing — "if the map is not created, assume it is possible to enter it" — and the three
/// map-state rungs are skipped wholesale.
///
/// upstream: the `Map* map` half of classic/src/game/Entities/Player.cpp
/// [`Player::GetAreaTriggerLockStatus`]
#[derive(Debug, Clone, Copy)]
pub(crate) struct LiveDungeonCopy {
    /// The copy's id — what the second bind rung compares against. upstream:
    /// `map->GetPersistentState()`.
    pub(crate) instance_id: u32,
    /// How many non-GM players stand in it. upstream: `DungeonMap::GetPlayersCountExceptGMs()`.
    pub(crate) occupants_except_gms: usize,
    /// Its `instance_template.maxPlayers` cap (`0` = uncapped). upstream:
    /// `DungeonMap::GetMaxPlayers()`.
    pub(crate) max_players: u8,
    /// Whether its instance script reports a boss fight underway. upstream:
    /// `map->GetInstanceData()->IsEncounterInProgress()`.
    pub(crate) encounter_in_progress: bool,
}

/// Everything the ladder reads about where the door leads.
///
/// upstream: the `mapEntry` / `state` / `map` locals of classic/src/game/Entities/Player.cpp
/// [`Player::GetAreaTriggerLockStatus`]
#[derive(Debug, Clone, Copy)]
pub(crate) struct LockDestination {
    /// `Map.dbc`'s `instance_type` for the destination, or `None` when the map is not in the DBC at
    /// all — upstream's null `mapEntry`. upstream: `sMapStore.LookupEntry(at->target_mapId)`.
    pub(crate) instance_type: Option<u32>,
    /// The saved copy of the destination map the character's own-or-group binding resolves to.
    /// upstream: `GetBoundInstanceSaveForSelfOrGroup(at->target_mapId)`.
    pub(crate) bound_copy: Option<u32>,
    /// That copy, if a map task for it is running. upstream:
    /// `sMapMgr.FindMap(at->target_mapId, state ? state->GetInstanceId() : 0)`.
    pub(crate) live_copy: Option<LiveDungeonCopy>,
}

/// Which rung refused `who` at `at`, and the `miscRequirement` that rung wants reported (the level,
/// the item id or the quest id — `0` for every other rung, exactly as upstream leaves it).
///
/// `force_all_checks` is upstream's parameter of the same name and does one thing: it makes the
/// player-cap rung apply even when the character is already standing on the destination map. Only
/// the login caller passes it, because only at login is "already on the map" a stale fact rather
/// than a same-map hop.
///
/// The two bind rungs at the bottom are transcribed rather than trimmed even though neither can
/// fire: `state` is *defined* as the character's own permanent bind when they hold one
/// (`GetBoundInstanceSaveForSelfOrGroup` consults `pBind->perm` first), and `map` is *found* by that
/// same `state`'s id, so both comparisons are against the value itself. They are upstream's belt to
/// the resolver's braces and cost nothing to keep honest.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::GetAreaTriggerLockStatus`]
pub(crate) fn area_trigger_lock_status(
    at: Option<&AreaTriggerTeleport>,
    who: &LockCandidate,
    dest: &LockDestination,
    rules: LockRules,
    force_all_checks: bool,
) -> (AreaLockStatus, u32) {
    // `miscRequirement = 0;` — the out-parameter is cleared before any rung can set it.
    let Some(at) = at else {
        return (AreaLockStatus::UnknownError, 0);
    };
    let Some(instance_type) = dest.instance_type else {
        return (AreaLockStatus::UnknownError, 0);
    };

    // Gamemaster can always enter.
    if who.game_master {
        return (AreaLockStatus::Ok, 0);
    }

    // Level Requirements.
    if who.level < at.required_level && !rules.ignore_level {
        return (AreaLockStatus::TooLowLevel, u32::from(at.required_level));
    }

    // Raid Requirements.
    if instance_type == MAP_RAID && !rules.ignore_raid && !who.in_raid_group {
        return (AreaLockStatus::RaidLocked, 0);
    }

    // Item Requirements: must have requiredItem OR requiredItem2, report the first one that's
    // missing.
    if at.required_item != 0 {
        if !who.holds_required_item && (at.required_item2 == 0 || !who.holds_required_item2) {
            return (AreaLockStatus::MissingItem, at.required_item);
        }
    } else if at.required_item2 != 0 && !who.holds_required_item2 {
        return (AreaLockStatus::MissingItem, at.required_item2);
    }

    // Quest Requirements.
    if at.required_quest != 0 && !who.completed_required_quest {
        return (AreaLockStatus::QuestNotCompleted, at.required_quest);
    }

    // Champions hall and hall of legends - need pvp rank.
    if hall_rank_refuses(at.entry, who.visual_honor_rank) {
        return (AreaLockStatus::PvpRank, 0);
    }

    // Check if this account tries to abuse instance resetting.
    if instance_type == MAP_INSTANCE && !who.can_enter_new_instance {
        return (AreaLockStatus::TooManyInstance, 0);
    }

    // Map's state check — skipped entirely when the copy is not created, or when the destination is
    // not a dungeon at all (`map->IsDungeon()`).
    let is_dungeon = instance_type == MAP_INSTANCE || instance_type == MAP_RAID;
    if let Some(copy) = dest.live_copy.filter(|_| is_dungeon) {
        // Cannot enter if the instance is full (player cap), GMs don't count, must not check when
        // teleporting around the same map.
        // The entrant's own GM level is 0 by construction — the game-master rung above already
        // returned — so the shared predicate is reached only on its non-GM arm here.
        if (who.current_map != at.target.map || force_all_checks)
            && super::instance::instance_refuses_entrant(
                0,
                copy.occupants_except_gms,
                copy.max_players,
            )
        {
            return (AreaLockStatus::InstanceIsFull, 0);
        }

        // In Combat check.
        if copy.encounter_in_progress {
            return (AreaLockStatus::ZoneInCombat, 0);
        }

        // Bind Checks.
        if let Some(bind) = who.own_permanent_bind
            && (Some(bind) != dest.bound_copy || bind != copy.instance_id)
        {
            return (AreaLockStatus::HasBind, 0);
        }
    }

    (AreaLockStatus::Ok, 0)
}

/// The PvP-rank rung: the two honour-hall doors (Stormwind's Champions Hall, Orgrimmar's Hall of
/// Legends) stay shut below visual rank 6 (Knight / Stone Guard).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetAreaTriggerLockStatus` (:20041-20043)
/// — `if (at->entry == 2532 || at->entry == 2527) if (GetHonorRankInfo().visualRank <
/// ENTER_HALL_RANK) return AREA_LOCKSTATUS_PVP_RANK;`
pub(crate) const fn hall_rank_refuses(trigger: u32, visual_honor_rank: i8) -> bool {
    (trigger == AREATRIGGER_CHAMPIONS_HALL || trigger == AREATRIGGER_HALL_OF_LEGENDS)
        && visual_honor_rank < ENTER_HALL_RANK
}

/// The ladder for a player walking through `at` into a dungeon: the whole of
/// `GetAreaTriggerLockStatus`, without `forceAllChecks`, so the player cap is not applied to a hop
/// around the map they already stand on. The map task the player stands on has already run the
/// rungs it can answer itself (level, items, quest, honour rank, raid group, the new-instance
/// throttle); this is where the rungs that read the live destination copy — its player cap, an
/// encounter in progress, a permanent bind to another copy — are answered, because only the
/// registry can see that copy.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:1940-1946) →
/// `GetAreaTriggerLockStatus(at, miscRequirement)`
pub(crate) async fn transfer_lock_status(
    ctx: &LoginLockContext<'_>,
    player: &entities::Player,
    at: &AreaTriggerTeleport,
) -> AreaLockStatus {
    lock_status_at(ctx, player, at, false).await
}

/// The registry state the lock ladder reads — at login and for an area-trigger transfer. Grouped
/// for the same reason [`super::instance::RelogContext`] is: a parameter list of nine borrows would
/// say the same thing at each call site.
pub(crate) struct LoginLockContext<'a> {
    /// The world content pool, for the instance-bind lookups.
    pub(super) pool: &'a PgPool,
    /// `Map.dbc`, for each destination's `instance_type`.
    pub(super) dbc: &'a dbc::Dbc,
    /// Where `Instance.IgnoreLevel` / `Instance.IgnoreRaid` live.
    pub(super) config: &'a ServerConfig,
    /// Group membership, for the raid-group rung and the group half of the bind resolution.
    pub(super) groups: &'a GroupRegistry,
    /// Whether the character signs on *in GM mode* — upstream's `IsGameMaster()`, which is the GM
    /// flag `GM.LoginState` seeds at login and not the account's security tier. Supplied by the
    /// caller because the registry computes it there for the online directory too, and the two must
    /// not be allowed to disagree. upstream: the `CONFIG_BOOL_GM_LOGIN_STATE` arm of
    /// `Player::LoadFromDB`.
    pub(super) game_master: bool,
    /// Each map's entrance trigger — the door the ladder is asked about at login.
    pub(super) map_entrance_triggers: &'a HashMap<u32, AreaTriggerTeleport>,
    /// Each instanceable map's way out, for the rung below a refused entrance.
    pub(super) go_back_triggers: &'a HashMap<u32, AreaTriggerTeleport>,
    /// Static per-map instance data, for the player cap.
    pub(super) instance_templates: &'a HashMap<u32, entities::InstanceTemplate>,
    /// The online directory — how the registry counts a live copy's non-GM occupants.
    pub(super) online: &'a HashMap<ObjectGuid, super::OnlinePlayer>,
    /// The live map tasks, so a running copy's instance script can be asked whether a boss fight is
    /// under way.
    pub(super) maps: &'a HashMap<(u32, u32), super::MapHandle>,
}

/// Runs the login lock ladder over the character's saved position and, when a rung refuses them,
/// moves them out: to the instance's own exit trigger if *that* door opens, else to their home bind.
///
/// This is the whole of upstream's login gate, and it is deliberately evaluated *before* the copy is
/// resolved and bound: `HandlePlayerLogin` asks `GetAreaTriggerLockStatus` first and only then calls
/// `GetMap()->Add(pCurrChar)`, so a character who may not be here never creates or joins a copy.
/// The destination copy the ladder reasons about is therefore the one the character's *bindings*
/// name, not the id their `characters` row happens to carry.
///
/// No message is sent. Upstream's login arm is silent — `SendTransferAbortedByLockStatus` belongs to
/// the walk-through-a-portal path, where there is a client waiting on a transfer; a login just
/// arrives somewhere else.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp [`WorldSession::HandlePlayerLogin`]
/// (:810-830) — `GetMapEntranceTrigger` → `GetAreaTriggerLockStatus(at, misc, true)` →
/// `GetGoBackTrigger` → `TeleportTo` → `TeleportToHomebind`
pub(crate) async fn relocate_login_if_locked(
    ctx: &LoginLockContext<'_>,
    player: &mut entities::Player,
) {
    let map = player.position.map;
    let lock = match ctx.map_entrance_triggers.get(&map) {
        Some(at) => lock_status_at(ctx, player, at, true).await,
        // "Some basic checks in case of a map without areatrigger": with no door to interrogate,
        // the only thing left to ask is whether `Map.dbc` knows this map at all.
        None if ctx.dbc.map_instance_type(map).is_none() => AreaLockStatus::UnknownError,
        None => AreaLockStatus::Ok,
    };
    if lock == AreaLockStatus::Ok {
        return;
    }

    // The way back out is itself a door, and upstream runs the ladder over it too — without
    // `forceAllChecks`, because this one is a genuine hop off the map being left.
    let exit = ctx.go_back_triggers.get(&map);
    let exit_lock = match exit {
        Some(at) => lock_status_at(ctx, player, at, false).await,
        None => AreaLockStatus::UnknownError,
    };
    let (destination, rung) = refused_login_destination(exit, exit_lock, player);
    tracing::info!(
        guid = ?player.guid,
        map,
        instance = ?player.instance_id,
        ?lock,
        rung,
        "login refused by the area-trigger lock ladder — relocating out"
    );
    player.position = destination;
    // Both rungs land on a continent (a ghost entrance and a home bind are non-instanceable by
    // construction), so the saved copy is dropped rather than carried onto the destination map.
    player.instance_id = Some(0);
}

/// Where a character the entrance ladder refused is put, and which rung of the fallback took them:
/// the map's own exit trigger when that door itself opens, otherwise their home bind.
///
/// The exit trigger supplies the spot only — the character keeps the facing they logged out with,
/// because upstream passes `pCurrChar->GetOrientation()` rather than `at->target_Orientation` to the
/// teleport. The ghost entrance is deliberately not a rung: that is where a *corpse marker* points,
/// not where upstream sends a locked-out login.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandlePlayerLogin` —
/// `if (!at || lockStatus != AREA_LOCKSTATUS_OK || !pCurrChar->TeleportTo(at->target_mapId,
/// at->target_X, at->target_Y, at->target_Z, pCurrChar->GetOrientation()))
/// pCurrChar->TeleportToHomebind();`
fn refused_login_destination(
    exit: Option<&AreaTriggerTeleport>,
    exit_lock: AreaLockStatus,
    player: &entities::Player,
) -> (entities::Position, &'static str) {
    match exit.filter(|_| exit_lock == AreaLockStatus::Ok) {
        Some(at) => (
            entities::Position {
                orientation: player.position.orientation,
                ..at.target
            },
            "exit trigger",
        ),
        None => (player.home, "homebind"),
    }
}

/// Assembles the ladder's inputs for one door and runs it: the destination's `Map.dbc` type, the
/// copy the character's own-or-group binding resolves to, that copy's live state if a map task is
/// running it, and the character's own sheet.
///
/// A failed bind lookup is logged and treated as "no binding", which is the reading that lets the
/// login proceed — the alternative would be to strand a character on a transient database error.
///
/// upstream: the caller-side half of classic/src/game/Entities/Player.cpp
/// [`Player::GetAreaTriggerLockStatus`] — `GetBoundInstanceSaveForSelfOrGroup` + `sMapMgr.FindMap`
pub(super) async fn lock_status_at(
    ctx: &LoginLockContext<'_>,
    player: &entities::Player,
    at: &AreaTriggerTeleport,
    force_all_checks: bool,
) -> AreaLockStatus {
    let target = at.target.map;
    let guid = player.guid;
    let instance_type = ctx.dbc.map_instance_type(target);
    // Only an instanceable destination can carry a binding at all — upstream's `m_boundInstances`
    // is keyed by dungeon map and a continent is never in it — so the two round trips are skipped
    // for the overwhelmingly common case of a login out in the world.
    let binds = if matches!(instance_type, Some(MAP_INSTANCE | MAP_RAID)) {
        super::instance::self_or_group_bind(
            ctx.pool,
            guid.counter(),
            ctx.groups.group_id_of(guid),
            target,
            super::now_unix(),
        )
        .await
        .unwrap_or_else(|err| {
            tracing::error!(
                ?err,
                map = target,
                "instance bind lookup failed on the login lock ladder; treating it as unbound"
            );
            super::instance::SelfOrGroupBind {
                own: None,
                group: None,
            }
        })
    } else {
        super::instance::SelfOrGroupBind {
            own: None,
            group: None,
        }
    };
    let bound_copy = binds.copy();
    let live_copy = live_dungeon_copy(ctx, target, bound_copy.unwrap_or(0), instance_type).await;

    let candidate = LockCandidate {
        game_master: ctx.game_master,
        level: player.level,
        in_raid_group: ctx
            .groups
            .group_of(guid)
            .is_some_and(|group| group.kind == GroupKind::Raid),
        holds_required_item: at.required_item != 0 && player.count_item(at.required_item) > 0,
        holds_required_item2: at.required_item2 != 0 && player.count_item(at.required_item2) > 0,
        completed_required_quest: player.completed_quests.contains(&at.required_quest),
        visual_honor_rank: player.honor.rank().visual_rank,
        can_enter_new_instance: player.can_enter_new_instance(bound_copy.unwrap_or(0)),
        own_permanent_bind: binds.own_permanent().map(|(instance_id, _)| instance_id),
        current_map: player.position.map,
    };
    let destination = LockDestination {
        instance_type,
        bound_copy,
        live_copy,
    };
    let rules = LockRules {
        ignore_level: ctx.config.instance.ignore_level,
        ignore_raid: ctx.config.instance.ignore_raid,
    };
    area_trigger_lock_status(Some(at), &candidate, &destination, rules, force_all_checks).0
}

/// How long the world actor waits on a copy's encounter flag. Everything that logs in, chats or
/// changes maps stands still behind this wait, and a copy blocked on the actor would never answer.
const ENCOUNTER_ANSWER_BUDGET: std::time::Duration = std::time::Duration::from_millis(250);

/// A copy's answer to "is an encounter in progress": `false` when the task ended between the lookup
/// and the question (an unloading copy has nobody fighting in it), or has not answered inside
/// [`ENCOUNTER_ANSWER_BUDGET`]. The actor may never wait on a map unbounded: every map task can block
/// on the actor (live R13 run14 deadlocked on it, and every map with it).
async fn encounter_answer(rx: oneshot::Receiver<bool>, map: u32, instance_id: u32) -> bool {
    match tokio::time::timeout(ENCOUNTER_ANSWER_BUDGET, rx).await {
        Ok(Ok(in_progress)) => in_progress,
        Ok(Err(_)) => {
            tracing::warn!(map, instance_id, "the copy stopped before it could answer");
            false
        }
        Err(_) => {
            tracing::warn!(map, instance_id, "the copy did not answer in time");
            false
        }
    }
}

/// The live state of dungeon copy `instance_id` of `map`, or `None` when no map task is running it
/// — upstream's `sMapMgr.FindMap` returning null, which skips the three map-state rungs entirely.
///
/// The occupancy comes from the online directory rather than the map task, because the registry
/// keeps it and asking the task would cost a second round trip for a number it already knows. Only
/// the encounter flag genuinely lives inside the task.
///
/// upstream: `sMapMgr.FindMap(at->target_mapId, state ? state->GetInstanceId() : 0)` +
/// `DungeonMap::GetPlayersCountExceptGMs` + `map->GetInstanceData()->IsEncounterInProgress()`
async fn live_dungeon_copy(
    ctx: &LoginLockContext<'_>,
    map: u32,
    instance_id: u32,
    instance_type: Option<u32>,
) -> Option<LiveDungeonCopy> {
    // `map->IsDungeon()` — a continent or a battleground never reaches these rungs, so the query
    // below is never sent for one.
    if !matches!(instance_type, Some(MAP_INSTANCE | MAP_RAID)) {
        return None;
    }
    let handle = ctx.maps.get(&(map, instance_id))?;
    let (reply, rx) = oneshot::channel();
    handle.encounter_in_progress(reply);
    let encounter_in_progress = encounter_answer(rx, map, instance_id).await;
    Some(LiveDungeonCopy {
        instance_id,
        occupants_except_gms: ctx
            .online
            .values()
            .filter(|occupant| {
                occupant.map_id == map
                    && occupant.instance_id == instance_id
                    && occupant.gm_level == 0
            })
            .count(),
        max_players: ctx
            .instance_templates
            .get(&map)
            .map_or(0, |template| template.max_players),
        encounter_in_progress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::Position;

    /// A copy that never answers holds the world actor for the budget, then reads "no encounter":
    /// the actor must never wait on a map unbounded, because every map task can block on the actor
    /// (live R13 run14: the two deadlocked, and every map after them).
    #[tokio::test(start_paused = true)]
    async fn a_copy_that_never_answers_holds_the_actor_only_for_the_budget() {
        let (_silent, rx) = oneshot::channel::<bool>();
        let asked = tokio::time::Instant::now();
        assert!(!encounter_answer(rx, 36, 1).await);
        assert_eq!(asked.elapsed(), ENCOUNTER_ANSWER_BUDGET);
    }

    /// A copy that answers is taken at its word; one that has stopped has nobody fighting in it.
    #[tokio::test]
    async fn a_dungeon_copy_answers_its_encounter_as_given() {
        let (reply, rx) = oneshot::channel();
        reply.send(true).expect("the receiver stands");
        assert!(encounter_answer(rx, 36, 1).await);
        let (gone, rx) = oneshot::channel::<bool>();
        drop(gone);
        assert!(!encounter_answer(rx, 36, 1).await);
    }

    fn door(target_map: u32) -> AreaTriggerTeleport {
        AreaTriggerTeleport {
            entry: 4131,
            target: Position {
                map: target_map,
                zone: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                orientation: 0.0,
            },
            required_level: 0,
            required_item: 0,
            required_item2: 0,
            required_quest: 0,
            condition_id: 0,
            status_failed_text: crate::locales::LocaleText::default(),
        }
    }

    /// A level-60 raider with everything, standing on a continent.
    fn raider() -> LockCandidate {
        LockCandidate {
            game_master: false,
            level: 60,
            in_raid_group: true,
            holds_required_item: true,
            holds_required_item2: true,
            completed_required_quest: true,
            visual_honor_rank: 0,
            can_enter_new_instance: true,
            own_permanent_bind: None,
            current_map: 0,
        }
    }

    fn dungeon_destination() -> LockDestination {
        LockDestination {
            instance_type: Some(MAP_INSTANCE),
            bound_copy: None,
            live_copy: None,
        }
    }

    fn status(
        at: &AreaTriggerTeleport,
        who: &LockCandidate,
        dest: &LockDestination,
    ) -> AreaLockStatus {
        area_trigger_lock_status(Some(at), who, dest, LockRules::default(), true).0
    }

    #[test]
    fn an_absent_trigger_or_an_unknown_map_is_an_unknown_error() {
        // Arrange / Act / Assert: both of upstream's two opening guards.
        let at = door(409);
        assert_eq!(
            area_trigger_lock_status(
                None,
                &raider(),
                &dungeon_destination(),
                LockRules::default(),
                true,
            )
            .0,
            AreaLockStatus::UnknownError
        );
        let unknown_map = LockDestination {
            instance_type: None,
            ..dungeon_destination()
        };
        assert_eq!(
            status(&at, &raider(), &unknown_map),
            AreaLockStatus::UnknownError
        );
    }

    #[test]
    fn a_game_master_walks_past_every_rung() {
        // Arrange: a door nobody could pass — level 60, a key, a quest, a full raid copy mid-fight.
        let mut at = door(409);
        at.required_level = 60;
        at.required_item = 16309;
        at.required_quest = 7848;
        let who = LockCandidate {
            game_master: true,
            level: 1,
            in_raid_group: false,
            holds_required_item: false,
            holds_required_item2: false,
            completed_required_quest: false,
            ..raider()
        };
        let dest = LockDestination {
            instance_type: Some(MAP_RAID),
            bound_copy: Some(7),
            live_copy: Some(LiveDungeonCopy {
                instance_id: 7,
                occupants_except_gms: 40,
                max_players: 40,
                encounter_in_progress: true,
            }),
        };

        // Act / Assert
        assert_eq!(status(&at, &who, &dest), AreaLockStatus::Ok);
    }

    #[test]
    fn the_level_rung_reports_the_level_it_wants_and_bows_to_the_ignore_knob() {
        // Arrange
        let mut at = door(409);
        at.required_level = 50;
        let who = LockCandidate {
            level: 49,
            ..raider()
        };

        // Act
        let refused = area_trigger_lock_status(
            Some(&at),
            &who,
            &dungeon_destination(),
            LockRules::default(),
            true,
        );
        let waived = area_trigger_lock_status(
            Some(&at),
            &who,
            &dungeon_destination(),
            LockRules {
                ignore_level: true,
                ignore_raid: false,
            },
            true,
        );

        // Assert: the misc requirement is the level, so a caller can name it in the message.
        assert_eq!(refused, (AreaLockStatus::TooLowLevel, 50));
        assert_eq!(waived.0, AreaLockStatus::Ok);
    }

    #[test]
    fn a_raid_map_refuses_a_party_and_a_solo_player_unless_the_knob_waives_it() {
        // Arrange
        let at = door(409);
        let dest = LockDestination {
            instance_type: Some(MAP_RAID),
            ..dungeon_destination()
        };
        let who = LockCandidate {
            in_raid_group: false,
            ..raider()
        };

        // Act / Assert
        assert_eq!(status(&at, &who, &dest), AreaLockStatus::RaidLocked);
        assert_eq!(
            area_trigger_lock_status(
                Some(&at),
                &who,
                &dest,
                LockRules {
                    ignore_level: false,
                    ignore_raid: true,
                },
                true,
            )
            .0,
            AreaLockStatus::Ok
        );
        assert_eq!(status(&at, &raider(), &dest), AreaLockStatus::Ok);
    }

    #[test]
    fn either_key_item_opens_the_door_and_the_first_one_is_the_reported_one() {
        // Arrange: Onyxia's door in the shape upstream's two-item branch cares about.
        let mut at = door(249);
        at.required_item = 16309;
        at.required_item2 = 16310;
        let neither = LockCandidate {
            holds_required_item: false,
            holds_required_item2: false,
            ..raider()
        };
        let second_only = LockCandidate {
            holds_required_item: false,
            ..raider()
        };

        // Act / Assert: carrying only the alternative is enough; carrying neither reports the FIRST.
        assert_eq!(
            area_trigger_lock_status(
                Some(&at),
                &neither,
                &dungeon_destination(),
                LockRules::default(),
                true,
            ),
            (AreaLockStatus::MissingItem, 16309)
        );
        assert_eq!(
            status(&at, &second_only, &dungeon_destination()),
            AreaLockStatus::Ok
        );
    }

    #[test]
    fn a_door_with_only_the_alternative_item_set_reports_that_one() {
        // Arrange: `required_item == 0` takes upstream's `else if` arm.
        let mut at = door(249);
        at.required_item2 = 16310;
        let who = LockCandidate {
            holds_required_item2: false,
            ..raider()
        };

        // Act / Assert
        assert_eq!(
            area_trigger_lock_status(
                Some(&at),
                &who,
                &dungeon_destination(),
                LockRules::default(),
                true,
            ),
            (AreaLockStatus::MissingItem, 16310)
        );
    }

    #[test]
    fn an_unrewarded_attunement_quest_shuts_the_door_and_names_itself() {
        // Arrange: Molten Core's attunement.
        let mut at = door(409);
        at.required_quest = 7848;
        let who = LockCandidate {
            completed_required_quest: false,
            ..raider()
        };

        // Act / Assert
        assert_eq!(
            area_trigger_lock_status(
                Some(&at),
                &who,
                &dungeon_destination(),
                LockRules::default(),
                true,
            ),
            (AreaLockStatus::QuestNotCompleted, 7848)
        );
    }

    #[test]
    fn only_the_two_honour_hall_doors_ask_for_a_pvp_rank() {
        // Arrange: the two literal trigger ids, and a third door that is not one of them.
        let dest = LockDestination {
            instance_type: Some(0),
            ..dungeon_destination()
        };
        let sergeant = LockCandidate {
            visual_honor_rank: 5,
            ..raider()
        };
        let knight = LockCandidate {
            visual_honor_rank: 6,
            ..raider()
        };

        // Act / Assert
        for entry in [AREATRIGGER_CHAMPIONS_HALL, AREATRIGGER_HALL_OF_LEGENDS] {
            let at = AreaTriggerTeleport { entry, ..door(449) };
            assert_eq!(status(&at, &sergeant, &dest), AreaLockStatus::PvpRank);
            assert_eq!(status(&at, &knight, &dest), AreaLockStatus::Ok);
        }
        let ordinary = AreaTriggerTeleport {
            entry: 2533,
            ..door(449)
        };
        assert_eq!(status(&ordinary, &sergeant, &dest), AreaLockStatus::Ok);
    }

    #[test]
    fn the_per_hour_throttle_covers_five_mans_only() {
        // Arrange
        let at = door(409);
        let who = LockCandidate {
            can_enter_new_instance: false,
            ..raider()
        };

        // Act / Assert: a raid (and a continent) is never throttled.
        assert_eq!(
            status(&at, &who, &dungeon_destination()),
            AreaLockStatus::TooManyInstance
        );
        for instance_type in [Some(MAP_RAID), Some(0)] {
            let dest = LockDestination {
                instance_type,
                ..dungeon_destination()
            };
            assert_eq!(status(&at, &who, &dest), AreaLockStatus::Ok);
        }
    }

    #[test]
    fn an_uncreated_copy_is_assumed_enterable() {
        // Arrange / Act / Assert: with no live copy the three map-state rungs cannot run at all,
        // which is upstream's "if the map is not created, assume it is possible to enter it".
        let at = door(409);
        let who = LockCandidate {
            own_permanent_bind: Some(9),
            ..raider()
        };
        assert_eq!(
            status(&at, &who, &dungeon_destination()),
            AreaLockStatus::Ok
        );
    }

    #[test]
    fn a_full_copy_refuses_and_the_same_map_exemption_only_holds_without_force_all_checks() {
        // Arrange: a five-man at its cap, and a character already standing on that very map.
        let at = door(409);
        let dest = LockDestination {
            bound_copy: Some(7),
            live_copy: Some(LiveDungeonCopy {
                instance_id: 7,
                occupants_except_gms: 5,
                max_players: 5,
                encounter_in_progress: false,
            }),
            ..dungeon_destination()
        };
        let outside = raider();
        let inside = LockCandidate {
            current_map: 409,
            ..raider()
        };

        // Act / Assert: the login caller forces the check, so being inside is no exemption.
        assert_eq!(status(&at, &outside, &dest), AreaLockStatus::InstanceIsFull);
        assert_eq!(status(&at, &inside, &dest), AreaLockStatus::InstanceIsFull);
        assert_eq!(
            area_trigger_lock_status(Some(&at), &inside, &dest, LockRules::default(), false).0,
            AreaLockStatus::Ok
        );
    }

    #[test]
    fn a_boss_fight_underway_holds_the_door_shut() {
        // Arrange
        let at = door(409);
        let dest = LockDestination {
            bound_copy: Some(7),
            live_copy: Some(LiveDungeonCopy {
                instance_id: 7,
                occupants_except_gms: 1,
                max_players: 5,
                encounter_in_progress: true,
            }),
            ..dungeon_destination()
        };

        // Act / Assert
        assert_eq!(status(&at, &raider(), &dest), AreaLockStatus::ZoneInCombat);
    }

    #[test]
    fn a_permanent_bind_pointing_elsewhere_is_the_bind_rung() {
        // Arrange: a lockout to copy 3 while copy 7 is the one running. Unreachable through the
        // registry's own resolver (a permanent bind wins the resolution, so `bound_copy` would be
        // 3 too) — pinned because upstream transcribes the guard and a future resolver change must
        // not silently drop it.
        let at = door(409);
        let dest = LockDestination {
            bound_copy: Some(7),
            live_copy: Some(LiveDungeonCopy {
                instance_id: 7,
                occupants_except_gms: 1,
                max_players: 5,
                encounter_in_progress: false,
            }),
            ..dungeon_destination()
        };
        let locked_elsewhere = LockCandidate {
            own_permanent_bind: Some(3),
            ..raider()
        };
        let locked_here = LockCandidate {
            own_permanent_bind: Some(7),
            ..raider()
        };

        // Act / Assert
        assert_eq!(
            status(&at, &locked_elsewhere, &dest),
            AreaLockStatus::HasBind
        );
        assert_eq!(status(&at, &locked_here, &dest), AreaLockStatus::Ok);
    }

    /// A character standing deep in an instance, facing a direction worth preserving, whose home
    /// bind is somewhere else entirely.
    fn locked_out_character() -> entities::Player {
        let mut player = entities::Player::test_dummy();
        player.position = Position {
            map: 409,
            zone: 2717,
            x: 10.0,
            y: 20.0,
            z: 30.0,
            orientation: 1.5,
        };
        player.home = Position {
            map: 0,
            zone: 1519,
            x: -8949.0,
            y: -132.0,
            z: 83.0,
            orientation: 0.0,
        };
        player
    }

    #[test]
    fn a_refused_login_takes_the_exit_trigger_keeping_its_own_facing() {
        // Arrange: the way out of Molten Core, which itself opens.
        let exit = door(1);
        let player = locked_out_character();

        // Act
        let (destination, rung) =
            refused_login_destination(Some(&exit), AreaLockStatus::Ok, &player);

        // Assert: the trigger's spot, the character's facing — upstream passes `GetOrientation()`.
        assert_eq!(rung, "exit trigger");
        assert_eq!(destination.map, 1);
        assert!((destination.x - exit.target.x).abs() < f32::EPSILON);
        assert!((destination.orientation - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn a_refused_login_falls_through_to_the_home_bind() {
        // Arrange / Act / Assert: with no way out at all, and with a way out that is itself locked,
        // the home bind is the last rung — never the instance's ghost entrance.
        let player = locked_out_character();
        let exit = door(1);
        for (exit, exit_lock) in [
            (None, AreaLockStatus::UnknownError),
            (Some(&exit), AreaLockStatus::TooLowLevel),
        ] {
            let (destination, rung) = refused_login_destination(exit, exit_lock, &player);
            assert_eq!(rung, "homebind");
            assert_eq!(destination.map, player.home.map);
            assert!((destination.x - player.home.x).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn the_rungs_are_tried_in_upstreams_order() {
        // Arrange: a character who fails level, raid, item and quest at once on a raid door.
        let mut at = door(409);
        at.required_level = 60;
        at.required_item = 16309;
        at.required_quest = 7848;
        let dest = LockDestination {
            instance_type: Some(MAP_RAID),
            ..dungeon_destination()
        };
        let who = LockCandidate {
            level: 1,
            in_raid_group: false,
            holds_required_item: false,
            holds_required_item2: false,
            completed_required_quest: false,
            ..raider()
        };

        // Act / Assert: level first…
        assert_eq!(status(&at, &who, &dest), AreaLockStatus::TooLowLevel);
        // …then the raid group…
        let levelled = LockCandidate { level: 60, ..who };
        assert_eq!(status(&at, &levelled, &dest), AreaLockStatus::RaidLocked);
        // …then the item…
        let grouped = LockCandidate {
            in_raid_group: true,
            ..levelled
        };
        assert_eq!(status(&at, &grouped, &dest), AreaLockStatus::MissingItem);
        // …then the quest.
        let keyed = LockCandidate {
            holds_required_item: true,
            ..grouped
        };
        assert_eq!(
            status(&at, &keyed, &dest),
            AreaLockStatus::QuestNotCompleted
        );
    }
}
