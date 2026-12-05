//! Per-map gameobject-use counters, extracted from [`MapState`](super::MapState).
//!
//! The per-spawn gameobject use bookkeeping — which objects already paid their gather skill-up, each
//! gathering vein's mine count against its refill budget, and generic per-object use counts (charged
//! traps) — grouped into one owned sub-struct. Pure data grouping; the gameobject-use handlers stay
//! on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::dbscripts;
use crate::entities;

/// A map's per-spawn gameobject-use counters.
#[derive(Default)]
pub(crate) struct GoUseState {
    /// `(object, player)` pairs: the players each game object already paid its gather skill-up to
    /// this spawn. Kept across a vein's refills and a chest's restocks — one skill-up per player per
    /// spawn however many times it is opened — and cleared only when the object respawns.
    /// upstream: `GameObject::m_SkillupSet` (player guids), cleared by `ClearAllUsesData` on respawn.
    pub(crate) skillups: HashSet<(ObjectGuid, ObjectGuid)>,
    /// How many times each gathering vein (`CHEST` with `minSuccessOpens`) has been mined this
    /// spawn — it refills until its use budget is spent. upstream: `GameObject::GetUseCount`.
    pub(crate) use_counts: HashMap<ObjectGuid, u32>,
    /// Per-object use counts (traps with charges despawn when spent).
    pub(crate) uses: HashMap<ObjectGuid, u32>,
}
/// Where an `OPEN_LOCK` spell effect routes its gameobject target, decided by the object's type
/// and the spell's lock type. upstream: `Spell::SendLoot`'s gameobject-type switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenLockRoute {
    /// Use the object, no loot (doors, buttons, levers, quest objects). upstream: the
    /// `DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER` `Use(m_caster)` + return arm.
    Use,
    /// Use the object, then open its loot (chests, herbs, veins — after the skill gate).
    /// upstream: the CHEST arm's `Use(m_caster)` + "Don't return, let loots been taken".
    OpenChest,
    /// Disarm the trap: out of action until it re-arms, no loot. upstream: the TRAP arm
    /// (`LOCKTYPE_NONE`/`DISARM_TRAP`/`OPEN_ATTACKING` → `SetLootState(GO_ACTIVATED)`).
    DisarmTrap,
    /// No server action. upstream: `Spell::SendLoot`'s error-logging default (and the TRAP arm's
    /// unhandled-locktype default).
    Unhandled,
}

/// Routes an `OPEN_LOCK` gameobject target per `Spell::SendLoot`'s type switch.
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::SendLoot`.
pub(crate) fn open_lock_route(go_type: u8, lock_type: u32) -> OpenLockRoute {
    /// upstream: SharedDefines.h `LOCKTYPE_NONE` / `LOCKTYPE_DISARM_TRAP` /
    /// `LOCKTYPE_OPEN_ATTACKING`.
    const LOCKTYPE_NONE: u32 = 0;
    const LOCKTYPE_DISARM_TRAP: u32 = 4;
    const LOCKTYPE_OPEN_ATTACKING: u32 = 14;
    match go_type {
        entities::go_type::DOOR
        | entities::go_type::BUTTON
        | entities::go_type::QUESTGIVER
        | entities::go_type::SPELL_FOCUS
        | entities::go_type::GOOBER => OpenLockRoute::Use,
        entities::go_type::CHEST => OpenLockRoute::OpenChest,
        entities::go_type::TRAP
            if matches!(
                lock_type,
                LOCKTYPE_NONE | LOCKTYPE_DISARM_TRAP | LOCKTYPE_OPEN_ATTACKING
            ) =>
        {
            OpenLockRoute::DisarmTrap
        }
        _ => OpenLockRoute::Unhandled,
    }
}

/// Whether a freshly loaded gameobject spawn parks dormant instead of placing into the world:
/// a script-spawned object (negative `spawntimesecs` ⇒ `script_spawn_secs` set) is not spawned
/// by default — it exists only once a script raises it (a `RESPAWN_GAMEOBJECT` step, an
/// instance's `DoRespawnGameObject`). Event-owned spawns are exempt and ride their game event's
/// on/off lifecycle instead: upstream raises those from world scripts this port drives through
/// event placement (the Scourge Invasion summon circles come up with the attack event here,
/// where upstream's `NecropolisHealthAI` raises them), so parking them dormant would orphan them.
///
/// upstream: `GameObject::LoadFromDB` — `spawntimesecsmin < 0` ⇒ `m_spawnedByDefault = false`.
pub(crate) fn go_spawn_starts_dormant(script_spawn_secs: Option<u32>, event_owned: bool) -> bool {
    script_spawn_secs.is_some() && !event_owned
}

/// A gameobject spawn's current standing, as a respawn command sees it (the input of
/// [`go_raise_action`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoSpawnState {
    /// On the map right now. upstream: `IsSpawned()`.
    Placed,
    /// A spawned-by-default object waiting out its respawn delay (a looted chest on its clock).
    PendingRespawn,
    /// A dormant script-spawned object — negative `spawntimesecs`, never raised or parked
    /// dormant again after being looted. upstream: `!IsSpawnedByDefault() && !IsSpawned()`.
    DormantScriptSpawn,
    /// Parked for a reason a respawn command does not override (a pool's losing roll, a
    /// war-effort prop taken down), or not tracked at all.
    Parked,
}

/// What raising a gameobject spawn does, per its current state. upstream:
/// `ScriptedInstance::DoRespawnGameObject` / `SCRIPT_COMMAND_RESPAWN_GAMEOBJECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoRaise {
    /// Leave it alone: already spawned (`IsSpawned()` → break), or its game event is not
    /// running (upstream cannot resolve it — the event removed it from the grid), or it is
    /// parked for a reason a respawn command does not override.
    Nothing,
    /// A spawned-by-default object waiting out its respawn delay comes back at once.
    /// upstream: `IsSpawnedByDefault()` → `GameObject::Respawn()`.
    PullRespawnForward,
    /// A dormant script-spawned object is placed with a despawn window. upstream:
    /// `SetRespawnTime(timeToDespawn)` + `Refresh()`.
    Place,
}

/// How long a raised dormant script-spawned gameobject stands before it goes back down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoUptime {
    /// Its own `-spawntimesecs` window: a raise that sets no time of its own (a pool or game
    /// event placing the spawn, or a `RESPAWN_GAMEOBJECT` step whose despawnDelay is 0 — see
    /// `UPSTREAM_BUGS.md` (`SCRIPT_COMMAND_RESPAWN_GAMEOBJECT` with despawnDelay 0 never
    /// despawns)). upstream: `GameObject::LoadFromDB`'s `m_respawnDelay = -spawntimesecsmin`,
    /// which no `SetRespawnTime` overwrote.
    OwnWindow,
    /// `secs` seconds. upstream: `SetRespawnTime(secs)` with `secs > 0`.
    For(u32),
    /// No despawn timer at all: it stands until something takes it down. upstream:
    /// `SetRespawnTime(0)` zeroes both `m_respawnTime` and `m_respawnDelay`, and `IsSpawned()` is
    /// then true by `m_respawnDelay == 0` — a script's `SetRespawnTime(0); Respawn();` (the
    /// Scourge Invasion's circles, necropolis models and camp doodads).
    Indefinite,
}

impl GoUptime {
    /// A script's or command's `SetRespawnTime(secs)`: `0` is [`Self::Indefinite`], anything else
    /// [`Self::For`] — the raise routes that hand upstream's `SetRespawnTime` a time
    /// (`.gobject respawn`, an instance's `DoRespawnGameObject`; a `RESPAWN_GAMEOBJECT` step reads
    /// its 0 as [`Self::OwnWindow`] instead). upstream: `GameObject::SetRespawnTime`.
    pub(crate) fn set_respawn_time(secs: u32) -> Self {
        if secs == 0 {
            Self::Indefinite
        } else {
            Self::For(secs)
        }
    }
}

/// Routes a respawn command against a gameobject spawn's current state — see [`GoRaise`].
pub(crate) fn go_raise_action(state: GoSpawnState, event_off: bool) -> GoRaise {
    if event_off {
        return GoRaise::Nothing;
    }
    match state {
        GoSpawnState::Placed | GoSpawnState::Parked => GoRaise::Nothing,
        GoSpawnState::PendingRespawn => GoRaise::PullRespawnForward,
        GoSpawnState::DormantScriptSpawn => GoRaise::Place,
    }
}

/// A game object's `Lock.dbc` id, read from the `data` slot its own type keeps it in — `data1` for
/// a door or button (whose `data0` is `startOpen`), `data4` for a fishing hole, `data0` for the
/// rest, and `0` for a type that has no lock at all (a chair, a mailbox, a summoning circle).
///
/// That last case is load-bearing: `CanUseNow` gates the mounted / shapeshifted refusals on
/// *`GetLockId() == 0`*, so it is exactly the lockless objects — chairs, mailboxes, meeting stones
/// — that a mounted or shapeshifted player is turned away from.
///
/// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::GetLockId`
pub(crate) fn go_lock_id(go_type: u8, data: &[u32; 24]) -> u32 {
    let slot = match go_type {
        entities::go_type::DOOR | entities::go_type::BUTTON => 1,
        entities::go_type::QUESTGIVER
        | entities::go_type::CHEST
        | entities::go_type::TRAP
        | entities::go_type::GOOBER
        | entities::go_type::AREADAMAGE
        | entities::go_type::CAMERA
        | entities::go_type::FLAGSTAND
        | entities::go_type::FLAGDROP => 0,
        entities::go_type::FISHINGHOLE => 4,
        _ => return 0,
    };
    data.get(slot).copied().unwrap_or(0)
}

/// Whether a game object may be used without dismounting. A mailbox always may; a questgiver,
/// sign, goober or spellcaster may when its template says so; nothing else does.
///
/// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::IsUsableMounted`
pub(crate) fn go_usable_mounted(go_type: u8, data: &[u32; 24]) -> bool {
    match go_type {
        entities::go_type::MAILBOX => true,
        entities::go_type::QUESTGIVER => data[8] != 0,
        // `text.allowMounted` and `spellcaster.allowMounted` share a slot index; upstream lists
        // them as separate arms of the same switch.
        entities::go_type::TEXT | entities::go_type::SPELLCASTER => data[3] != 0,
        entities::go_type::GOOBER => data[17] != 0,
        _ => false,
    }
}

/// Whether a game object may be used while its user is in combat. Only a chest can forbid it, via
/// `chest.notInCombat` (`data12`) — every other type is always usable.
///
/// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::IsUsableInCombat`
pub(crate) fn go_usable_in_combat(go_type: u8, data: &[u32; 24]) -> bool {
    match go_type {
        entities::go_type::CHEST => data[12] == 0,
        _ => true,
    }
}

/// Whether a game object refuses a user standing under an invulnerability (Divine Shield, Ice
/// Block). Every chest does unconditionally; the door/button/questgiver/goober/flag types do when
/// their `noDamageImmune` slot is set.
///
/// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::CannotBeUsedUnderImmunity`
pub(crate) fn go_blocked_by_immunity(go_type: u8, data: &[u32; 24]) -> bool {
    match go_type {
        entities::go_type::CHEST => true,
        // Each type names its own `noDamageImmune` slot; the pairs that happen to share an index
        // are separate arms of the same switch upstream.
        entities::go_type::DOOR | entities::go_type::FLAGDROP => data[3] != 0,
        entities::go_type::BUTTON => data[4] != 0,
        entities::go_type::QUESTGIVER | entities::go_type::FLAGSTAND => data[5] != 0,
        entities::go_type::GOOBER => data[11] != 0,
        _ => false,
    }
}

/// How far from a game object its use is still accepted, in yards, by the object's type.
///
/// Not one flat reach: a questgiver plaque or a battleground flag is `5.55556`, an innkeeper's
/// binder `10.0`, an area-damage field `0.0` (never usable by hand), and a chair or a **fishing
/// bobber** a full `100.0` — the bobber because the rod throws it 10-20 yards out
/// (`SpellRange.dbc` index 8, which all four fishing ranks use) plus the caster's bounding radius,
/// so anything under that reach makes reeling in impossible. Everything else is the shared
/// `INTERACTION_DISTANCE`.
///
/// The caller compares this against a *3D* distance widened by both actors' combat reach — see
/// [`MapState::within_interaction_distance`](super::MapState::within_interaction_distance).
///
/// upstream: classic/src/game/Entities/GameObject.cpp [`GameObject::GetInteractionDistance`]
/// + classic/src/game/Entities/ObjectDefines.h `INTERACTION_DISTANCE`
pub(crate) fn go_interaction_distance(go_type: u8) -> f32 {
    /// upstream: classic/src/game/Entities/ObjectDefines.h `INTERACTION_DISTANCE`.
    const INTERACTION_DISTANCE: f32 = 5.0;
    match go_type {
        entities::go_type::QUESTGIVER
        | entities::go_type::TEXT
        | entities::go_type::FLAGSTAND
        | entities::go_type::FLAGDROP
        | entities::go_type::MINI_GAME => 5.555_56,
        entities::go_type::BINDER => 10.0,
        entities::go_type::CHAIR | entities::go_type::FISHINGNODE => 100.0,
        entities::go_type::AREADAMAGE => 0.0,
        _ => INTERACTION_DISTANCE,
    }
}

/// The `(source, target)` pairs a dbscript step executes over, after buddy resolution: the
/// buddies replace the target (`BUDDY_AS_TARGET`) or the source; `REVERSE_DIRECTION` swaps the
/// two sides wholesale; `SOURCE_TARGETS_SELF` mirrors the sources onto the targets; the command
/// then runs once per source × target pair (multi-buddy modes fan out, the common single-buddy
/// step stays one pair).
///
/// upstream: `ScriptAction::GetScriptProcessTargets` (the `finalSources`/`finalTargets`
/// assembly) + `ScriptAction::HandleScriptStep` (the `eligiblePairs` cross product).
pub(crate) fn script_endpoints(
    step: &dbscripts::Step,
    source: ObjectGuid,
    target: ObjectGuid,
    buddies: &[ObjectGuid],
) -> Vec<(ObjectGuid, ObjectGuid)> {
    use dbscripts::flag;
    let mut sources = vec![source];
    let mut targets = vec![target];
    if !buddies.is_empty() {
        if step.data_flags & flag::BUDDY_AS_TARGET != 0 {
            targets = buddies.to_vec();
        } else {
            sources = buddies.to_vec();
        }
    }
    if step.data_flags & flag::REVERSE_DIRECTION != 0 {
        std::mem::swap(&mut sources, &mut targets);
    }
    if step.data_flags & flag::SOURCE_TARGETS_SELF != 0 {
        targets.clone_from(&sources);
    }
    let mut pairs = Vec::with_capacity(sources.len() * targets.len());
    for &source in &sources {
        for &target in &targets {
            pairs.push((source, target));
        }
    }
    pairs
}

/// Flips a door/button's visible state between open (`GO_STATE_ACTIVE`) and closed
/// (`GO_STATE_READY`): a closed door opens, an open or alternate-open door closes. Used for both
/// the on-use swing and the auto-close, so a start-open door closes on use then re-opens on reset.
///
/// upstream: `GameObject::SwitchDoorOrButton` (`GO_STATE_READY -> GO_STATE_ACTIVE`, else
/// `-> GO_STATE_READY`).
pub(crate) fn toggled_door_state(state: u8) -> u8 {
    if state == entities::GO_STATE_READY {
        entities::GO_STATE_ACTIVE
    } else {
        entities::GO_STATE_READY
    }
}

/// A used door/button's auto-close delay from the template's autoCloseTime (`data2`):
/// `data2 / 0x10000` seconds, or `None` when that quotient is 0 — such a door never auto-closes;
/// it latches in its toggled state until a script resets it.
///
/// upstream: `GameObjectInfo::GetAutoCloseTime` (`autoCloseTime / 0x10000`) +
/// `GameObject::Update` (the `GO_ACTIVATED` DOOR/BUTTON arm only resets when
/// `GetAutoCloseTime() != 0`).
pub(crate) fn door_auto_close(data2: u32) -> Option<Duration> {
    let secs = data2 / 0x10000;
    (secs != 0).then(|| Duration::from_secs(u64::from(secs)))
}

/// The loot state a game object is *created* in, as far as a door/button latch is concerned — the
/// answer of [`door_spawn_latch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoorSpawnLatch {
    /// Created un-activated (`GO_READY`): every start-closed door and everything that is not a
    /// door or button at all.
    Ready,
    /// Created `GO_ACTIVATED` with no reset ever due — a start-open door whose `autoCloseTime` is
    /// 0, which holds its open pose until a script resets it. Grand Widow Faerlina's Web.
    ActivatedIndefinitely,
    /// Created `GO_ACTIVATED` *already past* its reset deadline, because `m_cooldownTime` is 0 on a
    /// fresh object — a start-open door that has an `autoCloseTime` at all is closed by the first
    /// update that sees it.
    ActivatedPastDue,
}

/// Whether a game object is created into the world **already activated**, and with what auto-close
/// deadline — see [`DoorSpawnLatch`].
///
/// A door or button whose template says `startOpen` (`data0`) spawns `GO_STATE_ACTIVE`, and
/// upstream pairs that with `m_lootState = GO_ACTIVATED` in the very same arm of `Create` — the
/// object is *born* mid-use. That pairing is load-bearing twice over: it is what makes a plain use
/// (a player clicking Grand Widow Faerlina's Web) a no-op on it, and it is the state an instance
/// script's toggle resets from on the pull. Without it the web spawns open but unlatched, one click
/// shuts it, and every later toggle of the encounter is a swing out of phase (in-game reports
/// 68/87).
///
/// `m_cooldownTime` is 0 for such an object (the constructor's value; only `UseDoorOrButton` ever
/// sets it), so the auto-close deadline it carries is *already elapsed*: a start-open door with a
/// non-zero autoCloseTime is reset by the first update that sees it, while one with autoCloseTime 0
/// holds its open pose until a script resets it. Only two spawned templates in classic take the
/// former branch (the Naxxramas `Doodad_Nox_door_slime01/02`, autoCloseTime 3 s).
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Create` (the
/// `GAMEOBJECT_TYPE_DOOR`/`_BUTTON` arm: `SetGoState(door.startOpen ? GO_STATE_ACTIVE :
/// GO_STATE_READY); if (door.startOpen) m_lootState = GO_ACTIVATED;`) + `GameObject::GameObject`
/// (`m_cooldownTime = 0`)
pub(crate) fn door_spawn_latch(go_type: u8, data0: u32, data2: u32) -> DoorSpawnLatch {
    if !matches!(go_type, entities::go_type::DOOR | entities::go_type::BUTTON) || data0 == 0 {
        return DoorSpawnLatch::Ready;
    }
    if door_auto_close(data2).is_some() {
        DoorSpawnLatch::ActivatedPastDue
    } else {
        DoorSpawnLatch::ActivatedIndefinitely
    }
}

/// The activated doors whose scheduled auto-close has arrived. A `None` deadline (an
/// autoCloseTime-0 door) is never due: it holds its toggled state until a script resets it.
///
/// upstream: `GameObject::Update` (`GO_ACTIVATED` DOOR/BUTTON:
/// `GetAutoCloseTime() && m_cooldownTime < time(nullptr)`).
pub(crate) fn due_door_resets(
    resets: &[(Option<Instant>, ObjectGuid)],
    now: Instant,
) -> Vec<ObjectGuid> {
    resets
        .iter()
        .filter(|(at, _)| at.is_some_and(|at| now >= at))
        .map(|(_, guid)| *guid)
        .collect()
}

/// A used goober's `GO_FLAG_IN_USE` lockout, from the template's autoCloseTime (`data3`):
/// `data3 / 0x10000` seconds.
///
/// Unlike a door's, this is never `None`. The goober arm of `GameObject::Update` clears
/// `GO_FLAG_IN_USE` on `m_cooldownTime` alone, with no `GetAutoCloseTime() != 0` guard, so a
/// `data3`-of-0 goober is simply free again on the next tick.
///
/// **This lockout is the ONLY thing that throttles a goober**, and knowing that is the whole of
/// `DUNGEON_AUDIT_raids_b#RB-4`: the `GO_JUST_DEACTIVATED` a used goober passes through ends at
/// `SetLootState(GO_READY)` and returns early for a non-consumable one, so it is READY again
/// immediately afterwards — it throttles nothing.
///
/// upstream: `GameObject::Use` (GOOBER: `m_cooldownTime = time(nullptr) +
/// info->GetAutoCloseTime()`) + `GameObjectInfo::GetAutoCloseTime` (`autoCloseTime / 0x10000`) +
/// `GameObject::Update` (`GO_ACTIVATED`, `case GAMEOBJECT_TYPE_GOOBER`).
pub(crate) fn goober_auto_close(data3: u32) -> Duration {
    Duration::from_secs(u64::from(data3 / 0x10000))
}

/// The used goobers whose `GO_FLAG_IN_USE` lockout has expired.
/// upstream: `GameObject::Update` (`GO_ACTIVATED`, GOOBER: `m_cooldownTime < time(nullptr)`).
pub(crate) fn due_goober_resets(resets: &[(Instant, ObjectGuid)], now: Instant) -> Vec<ObjectGuid> {
    resets
        .iter()
        .filter(|(at, _)| now >= *at)
        .map(|(_, guid)| *guid)
        .collect()
}

/// The reset deadline for a scripted `OPEN_DOOR` on a door whose template autoCloseTime is `data2`:
/// `None` when `data2` divides to 0 — such a door latches open and the script's `reset` delay is
/// ignored — otherwise `now + reset` seconds. upstream: `GameObject::UseOpenableObject` ->
/// `UseDoorOrButton(time_to_restore)` sets `m_cooldownTime = now + time_to_restore`, but
/// `GameObject::Update` acts on it only when `GameObjectInfo::GetAutoCloseTime() != 0`.
pub(crate) fn open_door_reset(data2: u32, reset: u32, now: Instant) -> Option<Instant> {
    door_auto_close(data2).map(|_| now + Duration::from_secs(u64::from(reset)))
}

/// Applies a `SCRIPT_COMMAND_MODIFY_NPC_FLAGS` change to a flag word: mode `0` removes the mask,
/// `1` sets (adds) it, `2` toggles it. An unexpected mode leaves the flags untouched (the caller
/// logs it). upstream: `ScriptAction::ExecuteDbscriptCommand` (`SCRIPT_COMMAND_MODIFY_NPC_FLAGS`).
pub(crate) fn npc_flag_change(flags: u32, mask: u32, mode: u32) -> Option<u32> {
    match mode {
        0 => Some(flags & !mask),
        1 => Some(flags | mask),
        2 => Some(flags ^ mask),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::world::harness::TestMap;

    /// A lockless type that is *not* usable mounted, so it trips `CanUseNow`'s mount arm.
    const GO_TYPE_MEETINGSTONE: u8 = entities::go_type::MEETINGSTONE;
    /// `UNIT_FLAG_CONFUSED` — the server has taken client control away.
    /// upstream: classic/src/game/Entities/Unit.h `UnitFlags`.
    const UNIT_FLAG_CONFUSED: u32 = 0x0040_0000;
    /// `UNIT_FLAG_IMMUNE`. upstream: classic/src/game/Entities/Unit.h `UnitFlags` (:496).
    const UNIT_FLAG_IMMUNE: u32 = 0x8000_0000;
    /// `GO_FLAG_LOCKED`. upstream: classic/src/game/Globals/SharedDefines.h.
    const GO_FLAG_LOCKED: u32 = 0x0000_0002;

    /// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::GetLockId` — a door and a
    /// button keep the lock in `data1` (their `data0` is `startOpen`), unlike the types that keep
    /// it in `data0`; a fishing hole keeps it in `data4`; a chair has none at all.
    #[test]
    fn a_lock_id_is_read_from_the_slot_its_own_type_keeps_it_in() {
        let mut data = [0_u32; 24];
        data[0] = 11;
        data[1] = 22;
        data[4] = 44;

        assert_eq!(go_lock_id(entities::go_type::DOOR, &data), 22, "door data1");
        assert_eq!(
            go_lock_id(entities::go_type::BUTTON, &data),
            22,
            "button data1"
        );
        assert_eq!(
            go_lock_id(entities::go_type::CHEST, &data),
            11,
            "chest data0"
        );
        assert_eq!(
            go_lock_id(entities::go_type::FISHINGHOLE, &data),
            44,
            "fishing hole data4"
        );
        assert_eq!(
            go_lock_id(entities::go_type::CHAIR, &data),
            0,
            "a chair has no lock at all"
        );
    }

    /// upstream: `GameObjectInfo::IsUsableInCombat` — only a chest can forbid it, via
    /// `chest.notInCombat` (`data12`).
    #[test]
    fn only_a_chest_can_forbid_being_used_in_combat() {
        let mut flagged = [0_u32; 24];
        flagged[12] = 1;

        assert!(!go_usable_in_combat(entities::go_type::CHEST, &flagged));
        assert!(go_usable_in_combat(entities::go_type::CHEST, &[0; 24]));
        // `data12` means something else entirely on a goober — it must not be read there.
        assert!(go_usable_in_combat(entities::go_type::GOOBER, &flagged));
    }

    /// upstream: `GameObjectInfo::IsUsableMounted` — a mailbox always, a questgiver on `data8`,
    /// nothing else by default.
    #[test]
    fn only_the_named_types_are_usable_mounted() {
        let mut allowed = [0_u32; 24];
        allowed[8] = 1;

        assert!(go_usable_mounted(entities::go_type::MAILBOX, &[0; 24]));
        assert!(go_usable_mounted(entities::go_type::QUESTGIVER, &allowed));
        assert!(!go_usable_mounted(entities::go_type::QUESTGIVER, &[0; 24]));
        assert!(!go_usable_mounted(GO_TYPE_MEETINGSTONE, &allowed));
    }

    /// upstream: `GameObjectInfo::CannotBeUsedUnderImmunity` — every chest unconditionally, the
    /// rest on their own `noDamageImmune` slot.
    #[test]
    fn every_chest_is_blocked_under_immunity_and_a_chair_never_is() {
        assert!(go_blocked_by_immunity(entities::go_type::CHEST, &[0; 24]));
        assert!(!go_blocked_by_immunity(entities::go_type::CHAIR, &[0; 24]));
        let mut immune = [0_u32; 24];
        immune[4] = 1;
        assert!(go_blocked_by_immunity(entities::go_type::BUTTON, &immune));
        assert!(!go_blocked_by_immunity(entities::go_type::BUTTON, &[0; 24]));
    }

    /// A three-slot bench at the origin, facing east.
    fn spawn_bench(fixture: &mut TestMap) -> ObjectGuid {
        fixture.spawn_gameobject(|object| {
            object.entry = 500;
            object.go_type = entities::go_type::CHAIR;
            object.size = 1.0;
            object.data[0] = 3; // slots
            object.data[1] = 0; // height
        })
    }

    /// A chair seats you on its nearest slot, so upstream measures the click against that seat and
    /// refuses past 3 yards — the gate that keeps a player from sitting on a bench across the room.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow`
    /// (`GAMEOBJECT_TYPE_CHAIR`) reached from `WorldSession::HandleGameObjectUseOpcode`
    #[tokio::test]
    async fn a_chair_out_of_reach_is_not_sat_on() {
        // Arrange: the bench is at the origin; the player stands 6 yards down the x axis, well
        // inside a chair's own 100-yard interaction reach but outside the 3-yard seat reach — so
        // the refusal under test is `CanUseNow`'s, not the range gate's.
        let mut fixture = TestMap::new();
        let chair = spawn_bench(&mut fixture);
        let player = fixture.spawn_player(|player| player.position.x = 6.0);

        // Act
        fixture.map().gameobject_use(player, chair);

        // Assert: no seat was reserved.
        assert!(
            !fixture.map().sim.pending_sits.contains_key(&player),
            "a chair 6 yards away must not seat the player"
        );
    }

    /// The other side of the same gate: standing at the bench still seats you.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow`
    /// (`GAMEOBJECT_TYPE_CHAIR`)
    #[tokio::test]
    async fn a_chair_within_reach_is_still_sat_on() {
        // Arrange: one yard from the middle seat.
        let mut fixture = TestMap::new();
        let chair = spawn_bench(&mut fixture);
        let player = fixture.spawn_player(|player| player.position.x = 1.0);

        // Act
        fixture.map().gameobject_use(player, chair);

        // Assert
        assert!(
            fixture.map().sim.pending_sits.contains_key(&player),
            "a chair one yard away must seat the player"
        );
    }

    /// The interaction reach is per object type, not one flat radius: a plaque or battleground
    /// flag is `5.55556`, a hearth binder `10.0`, an area-damage field `0.0`, and a chair or a
    /// fishing bobber a full `100.0`. Everything else — chests and questgivers, which between them
    /// are ~24,000 of the spawns in the 1.12 world — is the shared `INTERACTION_DISTANCE` of 5.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::GetInteractionDistance`
    #[test]
    fn the_interaction_reach_is_per_object_type() {
        for go_type in [
            entities::go_type::QUESTGIVER,
            entities::go_type::TEXT,
            entities::go_type::FLAGSTAND,
            entities::go_type::FLAGDROP,
            entities::go_type::MINI_GAME,
        ] {
            assert!(
                (go_interaction_distance(go_type) - 5.555_56).abs() < f32::EPSILON,
                "go type {go_type} interacts at 5.55556"
            );
        }
        assert!((go_interaction_distance(entities::go_type::BINDER) - 10.0).abs() < f32::EPSILON);
        assert!((go_interaction_distance(entities::go_type::CHAIR) - 100.0).abs() < f32::EPSILON);
        assert!(
            (go_interaction_distance(entities::go_type::FISHINGNODE) - 100.0).abs() < f32::EPSILON,
            "a bobber lands 10-20 yards out, so its reach must be the full 100"
        );
        assert!(go_interaction_distance(entities::go_type::AREADAMAGE).abs() < f32::EPSILON);
        // The `INTERACTION_DISTANCE` default — the 23,694 chests and 322 questgiver objects.
        for go_type in [
            entities::go_type::CHEST,
            entities::go_type::DOOR,
            entities::go_type::MAILBOX,
            entities::go_type::MEETINGSTONE,
            entities::go_type::GOOBER,
        ] {
            assert!(
                (go_interaction_distance(go_type) - 5.0).abs() < f32::EPSILON,
                "go type {go_type} interacts at the flat INTERACTION_DISTANCE"
            );
        }
    }

    /// A chest's reach is `INTERACTION_DISTANCE` widened by the *user's* combat reach — 5.0 + 1.5
    /// for a player, so 6 yards opens it and 8 does not. The port previously admitted anything
    /// within a flat 10 yards, which let a player loot a chest from half again as far as upstream
    /// allows.
    ///
    /// Note which reach is added: upstream's `sizefactor` reads `GetCombatReach()`, and
    /// `GameObject` does not override it, so the chest contributes `0.0`.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist`
    #[tokio::test]
    async fn a_chest_is_out_of_reach_past_the_interaction_distance_plus_combat_reach() {
        // Arrange: a chest at the origin, one player at 6 yards and one at 8.
        let mut fixture = TestMap::new();
        let chest = fixture.spawn_gameobject(|object| object.go_type = entities::go_type::CHEST);
        let near = fixture.spawn_player(|player| player.position.x = 6.0);
        let far = fixture.spawn_player(|player| player.position.x = 8.0);

        // Act / Assert
        assert!(
            fixture.map().within_interaction_distance(near, chest),
            "6 yards is inside 5.0 + the player's 1.5 combat reach"
        );
        assert!(
            !fixture.map().within_interaction_distance(far, chest),
            "8 yards is outside 5.0 + the player's 1.5 combat reach"
        );
    }

    /// The reach is measured in *three* dimensions. A chest on the floor below is refused even
    /// though the player stands directly over it — the horizontal distance the port used to
    /// compare would have read that as zero and admitted it.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist` —
    /// `GetDistance(obj, is3D, DIST_CALC_NONE)` with `is3D` defaulted to `true`
    #[tokio::test]
    async fn the_interaction_reach_is_measured_in_three_dimensions() {
        // Arrange: the chest 8 yards straight down, i.e. zero yards away horizontally.
        let mut fixture = TestMap::new();
        let chest = fixture.spawn_gameobject(|object| object.go_type = entities::go_type::CHEST);
        let overhead = fixture.spawn_player(|player| player.position.z = 8.0);

        // Act / Assert
        assert!(
            !fixture.map().within_interaction_distance(overhead, chest),
            "a chest 8 yards below is out of reach however near it is on the map"
        );
    }

    /// A chest whose template sets `chest.notInCombat` cannot be opened while its opener is in
    /// combat. The `!` on this arm is `48275eca6`'s fix — without it the check reads backwards and
    /// refuses every *ordinary* chest instead.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow` —
    /// `if (!GetGOInfo()->IsUsableInCombat() && player->IsInCombat()) return false;`
    #[tokio::test]
    async fn a_not_in_combat_chest_is_refused_to_a_player_in_combat() {
        // Arrange
        let mut fixture = TestMap::new();
        let chest = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::CHEST;
            object.data[12] = 1; // notInCombat
        });
        let plain = fixture.spawn_gameobject(|object| object.go_type = entities::go_type::CHEST);
        let player = fixture.spawn_player(|_| {});
        fixture
            .map()
            .sim
            .player_combat_until
            .insert(player, Instant::now() + Duration::from_secs(30));

        // Act / Assert: the flagged chest is refused, an ordinary one is not.
        assert!(!fixture.map().can_use_now(player, chest));
        assert!(fixture.map().can_use_now(player, plain));
    }

    /// Out of combat the same chest opens — the arm is about combat, not about the flag alone.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow`
    #[tokio::test]
    async fn a_not_in_combat_chest_opens_out_of_combat() {
        // Arrange
        let mut fixture = TestMap::new();
        let chest = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::CHEST;
            object.data[12] = 1;
        });
        let player = fixture.spawn_player(|_| {});

        // Act / Assert
        assert!(fixture.map().can_use_now(player, chest));
    }

    /// A player standing under an invulnerability (Divine Shield, Ice Block) carries
    /// `UNIT_FLAG_IMMUNE` and cannot open a chest — every chest refuses it unconditionally.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow` —
    /// `if (GetGOInfo()->CannotBeUsedUnderImmunity() && player->HasFlag(UNIT_FIELD_FLAGS,
    /// UNIT_FLAG_IMMUNE)) return false;`
    #[tokio::test]
    async fn a_bubbled_player_cannot_open_a_chest() {
        // Arrange
        let mut fixture = TestMap::new();
        let chest = fixture.spawn_gameobject(|object| object.go_type = entities::go_type::CHEST);
        let bubbled = fixture.spawn_player(|player| player.unit_flags |= UNIT_FLAG_IMMUNE);
        let plain = fixture.spawn_player(|_| {});

        // Act / Assert
        assert!(!fixture.map().can_use_now(bubbled, chest));
        assert!(fixture.map().can_use_now(plain, chest));
    }

    /// A `GO_FLAG_LOCKED` object is refused unless the player knows a spell that opens its lock.
    /// With no `Lock.dbc` row the object has no skill way at all, so nobody has one — which is
    /// upstream's answer too (`GetSpellForLock` returns null for a lock it cannot look up).
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow` —
    /// `if (HasFlag(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED) && !GetSpellForLock(player)) return false;`
    #[tokio::test]
    async fn a_locked_object_the_player_cannot_open_is_refused() {
        // Arrange: the same object, locked and unlocked.
        let mut fixture = TestMap::new();
        let locked = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::DOOR;
            object.data[1] = 7; // lockId
            object.flags |= GO_FLAG_LOCKED;
        });
        let unlocked = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::DOOR;
            object.data[1] = 7;
        });
        let player = fixture.spawn_player(|_| {});

        // Act / Assert
        assert!(!fixture.map().can_use_now(player, locked));
        assert!(fixture.map().can_use_now(player, unlocked));
    }

    /// A mounted player who cannot dismount for the click — here because the server has taken
    /// client control away — is refused by a lockless object that is not usable mounted, while a
    /// mailbox (always usable mounted) still answers.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow` —
    /// `if (!GetGOInfo()->GetLockId()) { if (player->GetMountID() &&
    /// !GetGOInfo()->IsUsableMounted() && (… || !player->IsClientControlled())) return false; … }`
    #[tokio::test]
    async fn a_mounted_player_who_cannot_dismount_is_refused_by_a_lockless_object() {
        // Arrange
        let mut fixture = TestMap::new();
        let stone = fixture.spawn_gameobject(|object| object.go_type = GO_TYPE_MEETINGSTONE);
        let mailbox =
            fixture.spawn_gameobject(|object| object.go_type = entities::go_type::MAILBOX);
        let player = fixture.spawn_player(|player| player.unit_flags |= UNIT_FLAG_CONFUSED);
        fixture.map().sim.custom_mount_display.insert(player, 1234);

        // Act / Assert
        assert!(!fixture.map().can_use_now(player, stone));
        assert!(
            fixture.map().can_use_now(player, mailbox),
            "a mailbox is usable mounted"
        );
    }

    /// On foot the same meeting stone answers — the arm is about being stuck on the mount.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow`
    #[tokio::test]
    async fn an_unmounted_player_uses_a_lockless_object_freely() {
        // Arrange
        let mut fixture = TestMap::new();
        let stone = fixture.spawn_gameobject(|object| object.go_type = GO_TYPE_MEETINGSTONE);
        let player = fixture.spawn_player(|player| player.unit_flags |= UNIT_FLAG_CONFUSED);

        // Act / Assert
        assert!(fixture.map().can_use_now(player, stone));
    }

    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::SendLoot` — the CHEST arm calls
    /// the full `GameObject::Use` and then lets loot be taken, so a spell-opened chest fires its
    /// template dbscripts / GO-use script / `data7` linked trap exactly like a clicked one.
    #[test]
    fn open_lock_routes_a_chest_through_the_full_use_pipeline() {
        // Arrange / Act: an Opening cast on a chest (lock way is irrelevant for the route).
        let route = open_lock_route(entities::go_type::CHEST, 1);

        // Assert
        assert_eq!(route, OpenLockRoute::OpenChest);
    }

    /// upstream: `Spell::SendLoot`'s `GAMEOBJECT_TYPE_TRAP` arm — `LOCKTYPE_NONE`(0),
    /// `LOCKTYPE_DISARM_TRAP`(4) and `LOCKTYPE_OPEN_ATTACKING`(14) → `SetLootState(GO_ACTIVATED)`.
    #[test]
    fn open_lock_disarms_a_trap_for_each_disarming_lock_way() {
        for lock_type in [0, 4, 14] {
            // Act
            let route = open_lock_route(entities::go_type::TRAP, lock_type);

            // Assert
            assert_eq!(
                route,
                OpenLockRoute::DisarmTrap,
                "lock type {lock_type} should disarm a trap"
            );
        }
    }

    /// upstream: `Spell::SendLoot`'s TRAP arm logs "unhandled locktype" and takes no action for
    /// any other lock way.
    #[test]
    fn open_lock_ignores_a_trap_with_a_non_disarming_lock_way() {
        // Act: LOCKTYPE_PICKLOCK on a trap — not a disarm.
        let route = open_lock_route(entities::go_type::TRAP, 1);

        // Assert
        assert_eq!(route, OpenLockRoute::Unhandled);
    }

    /// upstream: `Spell::SendLoot`'s `DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER` arm —
    /// `Use(m_caster)` then return, no loot.
    #[test]
    fn open_lock_uses_doors_buttons_and_quest_objects_without_loot() {
        for go_type in [
            entities::go_type::DOOR,
            entities::go_type::BUTTON,
            entities::go_type::QUESTGIVER,
            entities::go_type::SPELL_FOCUS,
            entities::go_type::GOOBER,
        ] {
            // Act
            let route = open_lock_route(go_type, 1);

            // Assert
            assert_eq!(
                route,
                OpenLockRoute::Use,
                "go type {go_type} should route to Use"
            );
        }
    }

    /// upstream: `Spell::SendLoot`'s error-logging default — no loot window is conjured for a
    /// type the switch doesn't handle (a fishing hole is looted through the bobber, never here).
    #[test]
    fn open_lock_takes_no_action_on_unhandled_object_types() {
        // Act
        let route = open_lock_route(entities::go_type::FISHINGHOLE, 19);

        // Assert
        assert_eq!(route, OpenLockRoute::Unhandled);
    }

    #[test]
    fn door_use_toggle_closes_a_start_open_door() {
        // A closed door (GO_STATE_READY) opens on use; using the result closes it again, and a
        // start-open door (GO_STATE_ACTIVE) closes on use — matching SwitchDoorOrButton.
        let opened = toggled_door_state(entities::GO_STATE_READY);
        assert_eq!(
            opened,
            entities::GO_STATE_ACTIVE,
            "closed door opens on use"
        );
        assert_eq!(
            toggled_door_state(opened),
            entities::GO_STATE_READY,
            "auto-close returns an opened door to closed"
        );
        assert_eq!(
            toggled_door_state(entities::GO_STATE_ACTIVE),
            entities::GO_STATE_READY,
            "start-open door closes on use"
        );
    }

    #[test]
    fn scripted_gate_reuse_reopens_on_the_second_use() {
        // Pins the fixed `use_door_or_button` alternation against the no-op regression: the FIRST
        // use of a ready gate swings + latches it (upstream `UseDoorOrButton` -> GO_ACTIVATED), and
        // a SECOND use of the still-latched gate *resets* it (upstream
        // `ScriptedInstance::DoUseDoorOrButton`'s GO_ACTIVATED -> `ResetDoorOrButton`), swinging it
        // back and dropping the latch. A Scholomance boss drives exactly this pair (pull, then
        // death) on its gate, so a start-open gate (Instructor Malicia, 177375, startOpen=1) must
        // return to open once the boss dies rather than staying sealed.
        fn use_gate(state: &mut u8, latched: &mut bool) {
            *state = toggled_door_state(*state);
            *latched = !*latched;
        }

        let mut state = entities::GO_STATE_ACTIVE; // startOpen=1 spawns open
        let mut latched = false;

        use_gate(&mut state, &mut latched); // pull: seal the room
        assert_eq!(state, entities::GO_STATE_READY, "the pull seals the gate");
        assert!(latched, "an autoCloseTime-0 gate latches shut");

        use_gate(&mut state, &mut latched); // death: must reopen
        assert_eq!(
            state,
            entities::GO_STATE_ACTIVE,
            "the boss's death must reopen the gate, not leave it sealed"
        );
        assert!(!latched, "the reset drops the latch");

        // A wipe (FAIL) then a re-pull keeps alternating cleanly.
        use_gate(&mut state, &mut latched); // re-pull: seal
        assert_eq!(state, entities::GO_STATE_READY);
        use_gate(&mut state, &mut latched); // death: open
        assert_eq!(state, entities::GO_STATE_ACTIVE);
    }

    #[test]
    fn door_reset_restores_a_start_open_door_to_open() {
        // After a start-open door is used (ACTIVE -> READY), the scheduled reset toggles it back
        // to its open default rather than forcing it closed.
        let after_use = toggled_door_state(entities::GO_STATE_ACTIVE);
        assert_eq!(after_use, entities::GO_STATE_READY);
        assert_eq!(
            toggled_door_state(after_use),
            entities::GO_STATE_ACTIVE,
            "reset re-opens the start-open door"
        );
    }

    #[test]
    fn autoclose_zero_door_schedules_no_reset() {
        // Arrange: a scripted progression door (BRD/Uldaman/SM all have data2 = 0).
        let data2 = 0;

        // Act
        let auto_close = door_auto_close(data2);

        // Assert: no auto-close is scheduled — the door latches until a script resets it
        // (upstream's GO_ACTIVATED reset is gated on a nonzero GetAutoCloseTime()).
        assert_eq!(auto_close, None, "autoCloseTime 0 must never re-close");
    }

    #[test]
    fn sub_unit_autoclose_also_schedules_no_reset() {
        // data2 below 0x10000 divides to 0 — upstream's GetAutoCloseTime() == 0 gate treats
        // it the same as an explicit zero.
        assert_eq!(door_auto_close(0xFFFF), None);
    }

    /// PIN for `DUNGEON_AUDIT_raids_b#RB-4`. A goober's lockout is its whole throttle, and unlike a
    /// door's it is never `None` — the goober arm of `GameObject::Update` clears `GO_FLAG_IN_USE`
    /// on `m_cooldownTime` alone, with no `GetAutoCloseTime() != 0` guard.
    ///
    /// Every classic gong carries `data3 = 196608`, which is exactly 3 seconds
    /// (196608 / 0x10000 = 3) — measured on entries 148917, 179910 and 180526.
    ///
    /// upstream: `GameObject::Use` (GOOBER) + `GameObjectInfo::GetAutoCloseTime`
    #[test]
    fn a_goobers_lockout_is_its_only_throttle_and_is_never_absent() {
        // Arrange/Act/Assert: the gongs' own value.
        assert_eq!(goober_auto_close(196_608), Duration::from_secs(3));
        // A door with autoCloseTime 0 latches and is never due; a goober is simply free again.
        assert_eq!(door_auto_close(0), None, "a door's zero means 'latch'");
        assert_eq!(
            goober_auto_close(0),
            Duration::ZERO,
            "a goober's zero means 'free on the next tick', not 'latched forever'"
        );

        // The queue drains only what has come due, and the lockout is unconditional.
        let used_at = Instant::now();
        let gong = ObjectGuid::from_high_counter(shared::HighGuid::GameObject, 1);
        let resets = vec![(used_at + goober_auto_close(196_608), gong)];
        assert!(
            due_goober_resets(&resets, used_at + Duration::from_secs(2)).is_empty(),
            "still locked two seconds in — this is what refuses the re-ring"
        );
        assert_eq!(
            due_goober_resets(&resets, used_at + Duration::from_secs(3)),
            vec![gong],
            "and free again on the third, exactly as upstream returns it to GO_READY"
        );
    }

    #[test]
    fn nonzero_autoclose_door_recloses_after_data2_seconds() {
        // Arrange: a 20-second autoCloseTime (data2 = 20 * 0x10000).
        let data2 = 20 * 0x10000;

        // Act
        let auto_close = door_auto_close(data2);

        // Assert
        assert_eq!(auto_close, Some(Duration::from_secs(20)));
    }

    /// A start-open door is created **activated**, so a plain use cannot move it; everything else is
    /// created un-activated. This is the state Grand Widow Faerlina's Web (181235, `data0 = 1`,
    /// `autoCloseTime` 0) spawns in, and the reason a raider's click cannot shut it (reports 68/87).
    ///
    /// The deadline half is upstream's `m_cooldownTime = 0`: a start-open door that has an
    /// autoCloseTime at all is already past due and the first update closes it, while an
    /// autoCloseTime-0 one holds its pose until a script resets it.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Create`
    #[test]
    fn a_start_open_door_is_created_already_activated() {
        // Arrange/Act/Assert: Faerlina's Web — latched, and never due for an auto-close.
        assert_eq!(
            door_spawn_latch(entities::go_type::DOOR, 1, 0),
            DoorSpawnLatch::ActivatedIndefinitely,
            "a start-open autoCloseTime-0 door is born GO_ACTIVATED and stays there"
        );
        // `Doodad_Nox_door_slime01` (181198): start-open with a 3 s autoCloseTime, so its deadline
        // has already passed at creation.
        assert_eq!(
            door_spawn_latch(entities::go_type::DOOR, 1, 3 * 0x10000),
            DoorSpawnLatch::ActivatedPastDue,
            "a start-open door with an autoCloseTime is created already past its reset deadline"
        );
        // Anub'Rekhan's Door (181126) and every other start-closed door: untouched.
        assert_eq!(
            door_spawn_latch(entities::go_type::DOOR, 0, 0),
            DoorSpawnLatch::Ready,
            "a start-closed door is created GO_READY, not activated"
        );
        // Buttons take the same arm ("safe to use door cos both have startOpen on same spot").
        assert_eq!(
            door_spawn_latch(entities::go_type::BUTTON, 1, 0),
            DoorSpawnLatch::ActivatedIndefinitely
        );
        // Nothing else has a `startOpen` at `data0` — a chest's `data0` is its lockId.
        assert_eq!(
            door_spawn_latch(entities::go_type::CHEST, 1, 0),
            DoorSpawnLatch::Ready,
            "only DOOR/BUTTON read data0 as startOpen"
        );
    }

    #[test]
    fn latched_door_is_never_due_for_reset() {
        // Arrange: an opened autoCloseTime-0 door (a `None` deadline) far past the old 1-second
        // clamp window.
        let resets = [(None, ObjectGuid::EMPTY)];
        let much_later = Instant::now() + Duration::from_hours(1);

        // Act
        let due = due_door_resets(&resets, much_later);

        // Assert: the door stays open — no reset ever comes due.
        assert!(
            due.is_empty(),
            "a latched door must never be due, got {due:?}"
        );
    }

    #[test]
    fn scheduled_door_comes_due_once_its_delay_elapses() {
        // Arrange: a door with a real autoCloseTime deadline.
        let opened_at = Instant::now();
        let resets = [(Some(opened_at + Duration::from_secs(20)), ObjectGuid::EMPTY)];

        // Act / Assert: not due before the deadline, due at/after it.
        assert!(due_door_resets(&resets, opened_at + Duration::from_secs(19)).is_empty());
        assert_eq!(
            due_door_resets(&resets, opened_at + Duration::from_secs(20)),
            vec![ObjectGuid::EMPTY],
            "a nonzero autoCloseTime door still re-closes on schedule"
        );
    }

    #[test]
    fn scripted_open_of_autoclose_zero_door_latches_open() {
        // The BRD giant-gate collisions (161462 / 161516, data2 == 0) are swung by an OPEN_DOOR
        // dbscript with a 7200 s reset delay. Upstream never re-closes an autoCloseTime-0 door, so
        // the script delay is ignored and the gate stays open — without this the gate re-sealed.
        let now = Instant::now();
        assert_eq!(open_door_reset(0, 7200, now), None);
    }

    #[test]
    fn scripted_open_of_real_autoclose_door_uses_script_delay() {
        // A door with a real autoCloseTime (the Giant Door Mechanism, data2 = 12 * 0x10000) still
        // re-closes, and after the *script's* reset delay (floored to 15 s), not the template's.
        let now = Instant::now();
        assert_eq!(
            open_door_reset(12 * 0x10000, 15, now),
            Some(now + Duration::from_secs(15)),
        );
    }

    /// A door with a real autoCloseTime (12 s, the Giant Door Mechanism's) for the scripted
    /// `OPEN_DOOR`/`CLOSE_DOOR` pins below.
    fn spawn_autoclose_door(fixture: &mut TestMap) -> ObjectGuid {
        fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::DOOR;
            object.data[2] = 12 * 0x10000;
            object.state = entities::GO_STATE_READY;
        })
    }

    /// `ai__ScriptMgr_dbscripts#F2`: a `CLOSE_DOOR` on an open door at rest (`GO_READY` — opened by
    /// an instance script's hand-set state, not by a use) is a `UseDoorOrButton`, so the door
    /// re-opens once the script's reset delay runs out. Before, the close was permanent.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UseOpenableObject`
    #[tokio::test]
    async fn a_scripted_close_of_a_resting_open_door_reopens_after_the_reset_delay() {
        // Arrange: a door an instance script stood open by hand — open, but not activated.
        let mut fixture = TestMap::new();
        let door = spawn_autoclose_door(&mut fixture);
        fixture.map().set_door_open(door, true, false);
        let now = Instant::now();

        // Act: CLOSE_DOOR with a 15 s reset.
        fixture.map().change_door(door, false, 15, false, now);

        // Assert: shut now, with the swing back scheduled after the script's delay ...
        let state = |fixture: &mut TestMap| match fixture.map().sim.map.get(door) {
            Some(crate::Entity::GameObject(object)) => object.state,
            _ => panic!("the door left the map"),
        };
        assert_eq!(state(&mut fixture), entities::GO_STATE_READY);
        assert_eq!(
            fixture.map().sim.door_resets,
            vec![(Some(now + Duration::from_secs(15)), door)],
            "the close is a use: it must schedule the door's swing back"
        );
        // ... and the reset opens it again.
        fixture.map().reset_door_or_button(door);
        assert_eq!(state(&mut fixture), entities::GO_STATE_ACTIVE);
    }

    /// A `CLOSE_DOOR` closes a door standing in its "blown apart" `GO_STATE_ACTIVE_ALTERNATIVE`
    /// pose, as it closes one standing `GO_STATE_ACTIVE`. Upstream's `UseOpenableObject(false)`
    /// tests `== GO_STATE_ACTIVE` alone and leaves it open; fixed here, see `UPSTREAM_BUGS.md`
    /// (`CLOSE_DOOR` leaves a blown-open door open).
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UseOpenableObject` (:1361);
    /// vMaNGOS `ScriptCommand_CloseDoor`
    #[tokio::test]
    async fn a_scripted_close_shuts_a_blown_open_door() {
        // Arrange: a door at rest in the alternative open pose.
        let mut fixture = TestMap::new();
        let door = spawn_autoclose_door(&mut fixture);
        fixture.map().set_door_open(door, true, true);
        let state = |fixture: &mut TestMap| match fixture.map().sim.map.get(door) {
            Some(crate::Entity::GameObject(object)) => object.state,
            _ => panic!("the door left the map"),
        };
        assert_eq!(state(&mut fixture), 2, "GO_STATE_ACTIVE_ALTERNATIVE");

        // Act
        fixture
            .map()
            .change_door(door, false, 15, false, Instant::now());

        // Assert
        assert_eq!(state(&mut fixture), entities::GO_STATE_READY);
    }

    /// `ai__ScriptMgr_dbscripts#F2`: an `OPEN_DOOR` on a closed but **activated** door (a start-open
    /// door a use swung shut) is a `ResetDoorOrButton`: it swings back open and its pending reset is
    /// dropped. Before, the open stacked a second reset, which later shut the door again.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UseOpenableObject`
    #[tokio::test]
    async fn a_scripted_open_of_an_activated_closed_door_resets_it() {
        // Arrange: closed by a use and still latched (no reset due for a minute).
        let mut fixture = TestMap::new();
        let door = spawn_autoclose_door(&mut fixture);
        let now = Instant::now();
        fixture
            .map()
            .sim
            .door_resets
            .push((Some(now + Duration::from_secs(60)), door));

        // Act
        fixture.map().change_door(door, true, 15, false, now);

        // Assert: open, and nothing left to swing it shut again.
        assert!(matches!(
            fixture.map().sim.map.get(door),
            Some(crate::Entity::GameObject(object)) if object.state == entities::GO_STATE_ACTIVE
        ));
        assert!(
            fixture.map().sim.door_resets.is_empty(),
            "the reset must clear the latch, not stack another"
        );
    }

    #[test]
    fn modify_npc_flags_change_modes_match_upstream() {
        // datalong2: 0 = remove, 1 = set (add), 2 = toggle; anything else is rejected.
        let mask = 0x1; // UNIT_NPC_FLAG_GOSSIP
        assert_eq!(npc_flag_change(0x1, mask, 0), Some(0x0), "mode 0 removes");
        assert_eq!(npc_flag_change(0x0, mask, 1), Some(0x1), "mode 1 adds");
        assert_eq!(
            npc_flag_change(0x0, mask, 2),
            Some(0x1),
            "mode 2 toggles on"
        );
        assert_eq!(
            npc_flag_change(0x1, mask, 2),
            Some(0x0),
            "mode 2 toggles off"
        );
        assert_eq!(
            npc_flag_change(0x1, mask, 9),
            None,
            "unexpected mode rejected"
        );
    }

    #[test]
    fn modify_npc_flags_remove_does_not_add_a_missing_flag() {
        // The regression: change_flag 0 on an NPC without the flag must leave it off, not flip it.
        assert_eq!(npc_flag_change(0x0, 0x1, 0), Some(0x0));
    }

    #[test]
    fn a_negative_spawntime_spawn_loads_dormant() {
        // Arrange / Act / Assert: `spawntimesecsmin < 0` ⇒ not spawned by default — parked
        // dormant until a script raises it (the WC Mysterious Chest, the Felvine Shards).
        // upstream: GameObject::LoadFromDB `m_spawnedByDefault = false`.
        assert!(go_spawn_starts_dormant(Some(300), false));
    }

    #[test]
    fn a_positive_spawntime_spawn_places_at_load() {
        // Arrange / Act / Assert: an ordinary spawn (no `script_spawn_secs`) places at load.
        assert!(!go_spawn_starts_dormant(None, false));
    }

    #[test]
    fn an_event_owned_negative_spawntime_spawn_rides_its_event() {
        // Arrange / Act / Assert: an event-gated script-spawn (a Scourge Invasion summon circle)
        // keeps the event lifecycle — placed while the event runs, not parked by this rule.
        assert!(!go_spawn_starts_dormant(Some(86_400), true));
    }

    #[test]
    fn raising_a_dormant_script_spawn_places_it() {
        // Arrange / Act / Assert: a dormant script-spawn with its event clear is placed —
        // SetRespawnTime + Refresh. upstream: DoRespawnGameObject's !IsSpawnedByDefault arm.
        assert_eq!(
            go_raise_action(GoSpawnState::DormantScriptSpawn, false),
            GoRaise::Place
        );
    }

    #[test]
    fn raising_a_pending_respawn_pulls_it_forward() {
        // Arrange / Act / Assert: a spawned-by-default object waiting out its respawn delay
        // (a looted positive-spawntime chest) comes back at once. upstream: GameObject::Respawn.
        assert_eq!(
            go_raise_action(GoSpawnState::PendingRespawn, false),
            GoRaise::PullRespawnForward
        );
    }

    #[test]
    fn raising_an_already_placed_object_does_nothing() {
        // Arrange / Act / Assert: upstream `if (pGo->IsSpawned()) break;`.
        assert_eq!(
            go_raise_action(GoSpawnState::Placed, false),
            GoRaise::Nothing
        );
    }

    #[test]
    fn raising_a_spawn_whose_event_is_off_does_nothing() {
        // Arrange / Act / Assert: upstream cannot resolve the object at all then — the event
        // removed it from the grid.
        assert_eq!(
            go_raise_action(GoSpawnState::DormantScriptSpawn, true),
            GoRaise::Nothing
        );
    }

    #[test]
    fn raising_a_pool_parked_object_does_nothing() {
        // Arrange / Act / Assert: dormant but not a script-spawn (a pool's losing roll) — a
        // respawn command does not override the pool's selection.
        assert_eq!(
            go_raise_action(GoSpawnState::Parked, false),
            GoRaise::Nothing
        );
    }

    /// A door keeps its lock in `data1`, so `CanOpenLock`'s skill gate has to read it from there.
    /// Reading `data0` — which on a door is `startOpen`, and is `0` for every real one — yielded
    /// lock id `0`, whose way list is empty, and an empty way list is read as "nothing to gate": a
    /// skill-1 rogue swung Gnomeregan's Workshop Door (GO 90858, `data0 = 0`, `data1 = 92` =
    /// Lockpicking 150) open. 107 door and 112 button templates carry a lock in `data1`.
    ///
    /// The gate is the cast's (`CheckCast`), which every Pick Lock passes before its effect; the
    /// master's door is then swung by the effect and observed through `door_resets`, where
    /// `use_door_or_button` latches it.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (`CanOpenLock`) before
    /// `Spell::EffectOpenLock`, over `GameObjectInfo::GetLockId`
    #[tokio::test]
    async fn a_doors_lock_is_read_from_data1_so_an_under_skilled_rogue_is_refused() {
        /// `LOCKTYPE_PICKLOCK`, whose skill line is Lockpicking.
        const LOCKTYPE_PICKLOCK: u32 = 1;
        /// Gnomeregan's Workshop Door lock, requiring 150.
        const LOCK_ID: u32 = 92;
        /// The Lockpicking skill line.
        const SKILL_LOCKPICKING: u16 = 633;
        /// Pick Lock.
        const PICK_LOCK: u32 = 1804;

        // Arrange: a door shaped like the live template — `startOpen` in `data0`, the lock in
        // `data1` — behind a lock demanding 150 Lockpicking, and Pick Lock as `Spell.dbc` ships it.
        let mut pick_lock = crate::spells::SpellTemplate::test_zeroed();
        pick_lock.id = PICK_LOCK;
        pick_lock.effect = [33, 0, 0];
        pick_lock.misc_value = [LOCKTYPE_PICKLOCK.cast_signed(), 0, 0];
        pick_lock.base_points = [4, 0, 0];
        pick_lock.base_dice = [1, 0, 0];
        pick_lock.die_sides = [1, 0, 0];
        pick_lock.real_points_per_level = [5.0, 0.0, 0.0];
        pick_lock.base_level = 1;
        pick_lock.spell_level = 1;
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_lock(LOCK_ID, LOCKTYPE_PICKLOCK, 150);
            dbc.push_skill_line_ability(PICK_LOCK, SKILL_LOCKPICKING);
        });
        let door = fixture.spawn_gameobject(|object| {
            object.entry = 90858;
            object.go_type = entities::go_type::DOOR;
            object.size = 1.0;
            object.data[0] = 0; // startOpen — NOT the lock
            object.data[1] = LOCK_ID;
        });
        let rogue = |fixture: &mut TestMap, value: u16| {
            fixture.spawn_player(|player| {
                player.skills.push(entities::SkillRank {
                    skill: SKILL_LOCKPICKING,
                    value,
                    max: 300,
                    temp_bonus: 0,
                    perm_bonus: 0,
                });
            })
        };
        let novice = rogue(&mut fixture, 1);
        let master = rogue(&mut fixture, 300);

        // Act / Assert: the novice's cast is refused on the door's real lock...
        assert_eq!(
            super::super::cast_state::open_lock_refusal(
                fixture.map(),
                novice,
                &pick_lock,
                door,
                None,
                None,
                true
            ),
            Some(crate::spells::CastFailure::LOW_CASTLEVEL),
            "a skill-1 rogue must not open a 150-Lockpicking door"
        );
        // ...and the master's passes, and its effect swings the door.
        assert_eq!(
            super::super::cast_state::open_lock_refusal(
                fixture.map(),
                master,
                &pick_lock,
                door,
                None,
                None,
                true
            ),
            None,
            "300 Lockpicking clears a 150 requirement"
        );
        fixture
            .map()
            .open_lock(master, door, LOCKTYPE_PICKLOCK.cast_signed());
        assert!(
            fixture
                .map()
                .sim
                .door_resets
                .iter()
                .any(|(_, guid)| *guid == door),
            "the master's Pick Lock opens it"
        );
    }

    /// A goober with no page but a `goober.gossipID` (`data19`) opens that gossip menu for the
    /// player who used it; one with a page (`data7`) shows the page instead.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
    /// (`GAMEOBJECT_TYPE_GOOBER`, :1668-1681) — `else if (info->goober.gossipID)
    /// PrepareGossipMenu(this, info->goober.gossipID)` + `SendPreparedGossip(this)`
    #[tokio::test]
    async fn a_goober_with_a_gossip_menu_opens_it() {
        const MENU: u32 = 5_101;
        for (page, gossip) in [(0, true), (42, false)] {
            let mut fixture = TestMap::new().with_gossip_menu_options([(
                MENU,
                vec![crate::npc::GossipOption {
                    id: 0,
                    text: crate::locales::LocaleText::new("Touch the stone.".to_owned()),
                    option_id: crate::npc::option::GOSSIP,
                    ..crate::npc::GossipOption::default()
                }],
            )]);
            let goober = fixture.spawn_gameobject(|object| {
                object.go_type = entities::go_type::GOOBER;
                object.size = 1.0;
                object.data[7] = page;
                object.data[19] = MENU;
            });
            let player = fixture.spawn_player(|player| player.position.x = 1.0);
            let _ = fixture.drain_packets(player);

            fixture.map().gameobject_use(player, goober);

            let sent = fixture.sent_opcodes(player);
            assert_eq!(
                sent.contains(&wire::SMSG_GOSSIP_MESSAGE),
                gossip,
                "page {page}: {sent:?}"
            );
            assert_eq!(
                sent.contains(&wire::opcodes::SMSG_GAMEOBJECT_PAGETEXT),
                !gossip
            );
        }
    }

    /// `LOCKTYPE_PICKLOCK` and a lock demanding 150 of it, for the opcode-refusal tests below.
    const OPCODE_LOCKTYPE: u32 = 1;
    const OPCODE_LOCK_ID: u32 = 92;

    /// A lockpick-locked door (lock in `data1`), the fixture it stands in, and a player beside it
    /// who does or does not know an opening spell able to clear that lock.
    fn a_locked_door(knows_the_spell: bool) -> (TestMap, ObjectGuid, ObjectGuid) {
        /// A Pick Lock stand-in whose `OPEN_LOCK` value clears any requirement.
        const PICK_LOCK: u32 = 1804;
        let mut pick_lock = crate::spells::SpellTemplate::test_zeroed();
        pick_lock.id = PICK_LOCK;
        pick_lock.effect = [33, 0, 0]; // SPELL_EFFECT_OPEN_LOCK
        pick_lock.misc_value = [OPCODE_LOCKTYPE.cast_signed(), 0, 0];
        pick_lock.base_points = [400, 0, 0];
        let mut fixture = TestMap::new()
            .with_spells([pick_lock])
            .with_dbc(|dbc| dbc.push_lock(OPCODE_LOCK_ID, OPCODE_LOCKTYPE, 150));
        let door = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::DOOR;
            object.size = 1.0;
            object.data[1] = OPCODE_LOCK_ID;
        });
        let player = fixture.spawn_player(|player| {
            player.position.x = 1.0;
            if knows_the_spell {
                player.spells.push(PICK_LOCK);
            }
        });
        (fixture, door, player)
    }

    /// Whether `door` was swung open (it latched a reset).
    fn door_swung(fixture: &mut TestMap, door: ObjectGuid) -> bool {
        fixture
            .map()
            .sim
            .door_resets
            .iter()
            .any(|(_, guid)| *guid == door)
    }

    /// A client that knows a spell able to open the object's lock is expected to CAST it, so the
    /// raw `CMSG_GAMEOBJ_USE` is dropped; a player who knows no such spell still uses the object.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` (`if (obj->GetSpellForLock(_player)) return;`,
    /// :275-279) over classic/src/game/Entities/GameObject.cpp `GameObject::GetSpellForLock`
    #[tokio::test]
    async fn the_use_opcode_is_refused_when_the_player_knows_the_locks_spell() {
        let (mut fixture, door, player) = a_locked_door(true);
        fixture.map().gameobject_use(player, door);
        assert!(
            !door_swung(&mut fixture, door),
            "a player who knows the opening spell must cast it, not click the door"
        );

        let (mut fixture, door, player) = a_locked_door(false);
        fixture.map().gameobject_use(player, door);
        assert!(
            door_swung(&mut fixture, door),
            "without such a spell the click goes on to GameObject::Use"
        );
    }

    /// A player mid-teleport has his use dropped.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` (`if (_player->IsBeingTeleported()) return;`)
    #[tokio::test]
    async fn the_use_opcode_is_refused_while_the_player_is_being_teleported() {
        let (mut fixture, door, player) = a_locked_door(false);
        fixture.map().sim.pending_teleports.insert(player);
        fixture.map().gameobject_use(player, door);
        assert!(!door_swung(&mut fixture, door));
    }

    /// A `GO_FLAG_NO_INTERACT` object and a `GAMEOBJECT_TYPE_GENERIC` one are never used from the
    /// client opcode: the chair seats no one and the generic prop does not despawn.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleGameObjectUseOpcode` (the GENERIC refusal at :289 and the
    /// `NO_INTERACT` one at :299)
    #[tokio::test]
    async fn the_use_opcode_is_refused_for_no_interact_and_generic_objects() {
        /// upstream: SharedDefines.h `GO_FLAG_NO_INTERACT`.
        const GO_FLAG_NO_INTERACT: u32 = 0x0000_0010;
        let mut fixture = TestMap::new();
        let chair = spawn_bench(&mut fixture);
        if let Some(entities::Entity::GameObject(object)) = fixture.map().sim.map.get_mut(chair) {
            object.flags |= GO_FLAG_NO_INTERACT;
        }
        let prop = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::GENERIC;
            object.size = 1.0;
        });
        let player = fixture.spawn_player(|player| player.position.x = 1.0);

        fixture.map().gameobject_use(player, chair);
        fixture.map().gameobject_use(player, prop);

        assert!(
            !fixture.map().sim.pending_sits.contains_key(&player),
            "a NO_INTERACT chair seats no one"
        );
        assert!(
            matches!(
                fixture.map().sim.map.get(prop),
                Some(entities::Entity::GameObject(_))
            ),
            "a generic object is never used from the opcode"
        );
    }

    /// A chest's `Use()` arm runs its linked trap and event, and nothing more: the loot window opens
    /// only from the Opening/gathering spell's `SendLoot`. A herb clicked through the raw opcode
    /// therefore opens no loot, while the herbalism open-lock route does.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
    /// (`GAMEOBJECT_TYPE_CHEST`, :1548-1565) against classic/src/game/Spells/SpellEffects.cpp
    /// `Spell::SendLoot` (the CHEST arm, :2142-2145, then the loot)
    #[tokio::test]
    async fn a_chest_used_through_the_opcode_opens_no_loot() {
        /// A herb lock: herbalism (lock type 2) at 1.
        const HERB_LOCK: u32 = 29;
        const LOCKTYPE_HERBALISM: i32 = 2;
        let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_lock(HERB_LOCK, 2, 1));
        let herb = fixture.spawn_gameobject(|object| {
            object.go_type = entities::go_type::CHEST;
            object.size = 1.0;
            object.data[0] = HERB_LOCK;
        });
        let player = fixture.spawn_player(|player| {
            player.position.x = 1.0;
            player.skills.push(entities::SkillRank {
                skill: 182, // Herbalism
                value: 300,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });

        fixture.map().gameobject_use(player, herb);
        assert_eq!(
            fixture.map().sim.loot_state.looting.get(&player),
            None,
            "the raw click opens no loot window"
        );

        fixture.map().open_lock(player, herb, LOCKTYPE_HERBALISM);
        assert_eq!(
            fixture.map().sim.loot_state.looting.get(&player),
            Some(&herb),
            "the gathering spell's open-lock route does"
        );
    }
}
