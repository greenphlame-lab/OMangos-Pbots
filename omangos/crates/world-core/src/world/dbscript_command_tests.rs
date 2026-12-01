//! `dbscripts` command arms and the `Map::ScriptsStart` scheduler, pinned against
//! `classic/src/game/DBScripts/ScriptMgr.cpp` and `classic/src/game/Maps/Map.cpp`.

use shared::ObjectGuid;
use tokio::time::Instant;

use super::PendingScriptStep;
use super::harness::TestMap;
use crate::dbscripts;

/// A step with everything zeroed but the fields a test is about.
fn step(command: u32) -> dbscripts::Step {
    dbscripts::Step {
        delay: 0,
        condition_id: 0,
        speed: 0.0,
        command,
        datalong: [0; 3],
        buddy_entry: 0,
        search_radius: 0,
        data_flags: 0,
        dataint: [0; 4],
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
    }
}

/// Runs one step at once for `(source, target)`, as `tick_dbscripts` would when it falls due.
fn run(fixture: &mut TestMap, step: dbscripts::Step, source: ObjectGuid, target: ObjectGuid) {
    let now = Instant::now();
    fixture.map().run_script_step(
        &PendingScriptStep {
            fire_at: now,
            instance: 1,
            step,
            source,
            target,
            source_position: None,
            script: None,
        },
        now,
    );
}

/// A by-entry buddy search for the walker's OWN entry finds the other creature of that entry, never
/// the walker itself: the Defias Patrol's Raven steps (`creature_movement` 705201, buddy 7052) act on
/// her partner. Distance 0 made the searcher always the nearest match.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `ScriptAction::GetScriptProcessTargets`
/// (`NearestCreatureEntryWithLiveStateInObjectRangeCheck(*origin, buddyEntry, true, false, radius,
/// true)` — the last `true` is `excludeSelf`), classic/src/game/Grids/GridNotifiers.h (:1270)
#[tokio::test]
async fn a_same_entry_buddy_search_skips_the_searcher_itself() {
    const DEFIAS_PATROL: u32 = 7052;
    let mut fixture = TestMap::new();
    let walker = fixture.spawn_creature(|creature| creature.entry = DEFIAS_PATROL);
    let partner = fixture.spawn_creature(|creature| {
        creature.entry = DEFIAS_PATROL;
        creature.position.x = 5.0;
    });
    let buddy_step = dbscripts::Step {
        buddy_entry: DEFIAS_PATROL,
        search_radius: 20,
        ..step(1)
    };

    let found = fixture.map().resolve_script_buddies(&buddy_step, walker);

    assert_eq!(
        found,
        vec![partner],
        "the nearest OTHER creature of the entry is the buddy"
    );
}

/// `TERMINATE_SCRIPT` searching for its own entry looks for a partner, not for the searcher: with
/// no other creature of the entry in range the search fails, and a row without
/// `COMMAND_ADDITIONAL` then ends the script ('Jill - Search for Raven', entry 7052).
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_TERMINATE_SCRIPT` (:2607-2611,
/// `NearestCreatureEntryWithLiveStateInObjectRangeCheck(..., searchDist, true)`)
#[tokio::test]
async fn terminate_script_does_not_find_the_searcher_as_its_own_partner() {
    const DEFIAS_PATROL: u32 = 7052;
    const TERMINATE_SCRIPT: u32 = 31;
    let mut fixture = TestMap::new();
    let jill = fixture.spawn_creature(|creature| creature.entry = DEFIAS_PATROL);
    // A later step of the same run, still queued.
    let later = PendingScriptStep {
        fire_at: Instant::now() + std::time::Duration::from_secs(5),
        instance: 1,
        step: step(1),
        source: jill,
        target: jill,
        source_position: None,
        script: None,
    };
    fixture.map().sim.pending_script_steps.push(later);
    let terminate = dbscripts::Step {
        datalong: [DEFIAS_PATROL, 30, 0],
        ..step(TERMINATE_SCRIPT)
    };

    run(&mut fixture, terminate, jill, jill);

    assert!(
        fixture.map().sim.pending_script_steps.is_empty(),
        "no partner in range: the run must be terminated"
    );
}

/// A one-point `creature_movement_template` path node at `x`.
fn node(point_id: u32, x: f32) -> crate::entities::Waypoint {
    crate::entities::Waypoint {
        x,
        y: 0.0,
        z: 0.0,
        orientation: None,
        point_id,
        script_id: 0,
        wait_ms: 0,
    }
}

/// Lands a creature on the guid a dbscript summon pre-allocated, the way the off-task template
/// load's `MapCommand::TempSummonArrived` does.
fn land(
    fixture: &mut TestMap,
    guid: ObjectGuid,
    build: impl FnOnce(&mut crate::entities::Creature),
) {
    let mut creature = crate::entities::Creature::test_dummy();
    creature.guid = guid;
    creature.entry = guid.entry();
    creature.position.map = fixture.map().sim.map_id;
    build(&mut creature);
    let state = super::summon_state::TempSummon {
        summoner: ObjectGuid::EMPTY,
        expires_at: None,
        kind: super::summon_state::TempSpawnType::DeadDespawn,
        lifetime: std::time::Duration::ZERO,
        arrival_notify: None,
        pulse_spell: None,
        linked_owner_aura: None,
    };
    fixture
        .map()
        .finish_temp_summon(creature, state, None, None);
}

/// The guid the next summon on this map will be given.
fn next_summon(fixture: &mut TestMap, entry: u32) -> ObjectGuid {
    ObjectGuid::from_high_entry_counter(
        shared::HighGuid::Unit,
        entry,
        fixture.map().sim.next_summon_counter,
    )
}

/// `(npc_flags, faction)` of a creature on the map.
fn creature_fields(fixture: &mut TestMap, guid: ObjectGuid) -> Option<(u32, u32)> {
    match fixture.map().sim.map.get(guid) {
        Some(crate::entities::Entity::Creature(creature)) => {
            Some((creature.npc_flags, creature.faction))
        }
        _ => None,
    }
}

/// A `TEMP_SPAWN_CREATURE` row with x = y = z = 0 summons at the spawner — a close point in front
/// of it, beyond both bounding radii — not at the map origin. The Zul'Gurub Spider Egg hatches its
/// Spawn of Mar'li at the egg; the Desolace Demon Portals put their guardian at the portal.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature` (:2047-2051)
#[tokio::test]
async fn a_zero_position_temp_spawn_lands_at_the_spawner() {
    let mut fixture = TestMap::new();
    let egg = fixture.spawn_creature(|creature| {
        creature.position.x = 100.0;
        creature.position.y = 200.0;
        creature.position.z = 50.0;
        creature.position.orientation = 0.0;
    });
    let at = fixture
        .map()
        .sim
        .map
        .get(egg)
        .map(crate::entities::Entity::position)
        .expect("egg");
    let spawn = dbscripts::Step {
        datalong: [15_041, 0, 0],
        ..step(10)
    };

    let position = fixture.map().dbscript_temp_spawn_position(&spawn, egg, at);

    let reach = 1.0
        + fixture.map().sim.unit_bounding_radius(egg)
        + super::geometry::DEFAULT_WORLD_OBJECT_SIZE;
    assert!(
        (position.x - (100.0 + reach)).abs() < 1e-3 && (position.y - 200.0).abs() < 1e-3,
        "the summon stands in front of the spawner, got ({}, {})",
        position.x,
        position.y
    );
    assert!((position.z - 50.0).abs() < 1e-3);
}

/// A close-point summon lands with its OWN bounding radius in the reach, not the default object
/// size the first placement had to assume while its template loaded: a radius-2 summon stands
/// `CONTACT_DISTANCE + spawner radius + 2` in front of the spawner.
///
/// upstream: classic/src/game/Entities/Creature.cpp `CreatureCreatePos::SelectFinalPoint` →
/// classic/src/game/Entities/Object.cpp `WorldObject::GetClosePoint` (`cr->GetObjectBoundingRadius()`)
#[tokio::test]
async fn a_zero_position_temp_spawn_lands_beyond_its_own_bounding_radius() {
    const ENTRY: u32 = 15_041;
    let mut fixture = TestMap::new();
    let egg = fixture.spawn_creature(|creature| {
        creature.position.x = 100.0;
        creature.position.y = 200.0;
        creature.position.z = 50.0;
        creature.position.orientation = 0.0;
    });
    let summon = next_summon(&mut fixture, ENTRY);
    let spawn = dbscripts::Step {
        datalong: [ENTRY, 0, 0],
        ..step(10)
    };

    // The off-task load builds the summon where the first placement put it.
    let at = fixture
        .map()
        .sim
        .map
        .get(egg)
        .map(crate::entities::Entity::position)
        .expect("egg");
    let first = fixture.map().dbscript_temp_spawn_position(&spawn, egg, at);
    run(&mut fixture, spawn, egg, egg);
    land(&mut fixture, summon, |creature| {
        creature.bounding_radius = 2.0;
        creature.position = first;
    });

    let landed = fixture
        .map()
        .sim
        .map
        .get(summon)
        .map(crate::entities::Entity::position)
        .expect("the summon is on the map");
    let reach = 1.0 + fixture.map().sim.unit_bounding_radius(egg) + 2.0;
    assert!(
        (landed.x - (100.0 + reach)).abs() < 1e-3 && (landed.y - 200.0).abs() < 1e-3,
        "the summon stands its own radius clear of the spawner, got ({}, {})",
        landed.x,
        landed.y
    );
}

/// `TEMP_SPAWN_CREATURE`'s `datalong3` is the summon's default waypoint path, `dataint = 1` spawns it
/// running: quest 667 "Death From Below" sends its Daggerspine raiders down
/// `creature_movement_template` paths 1-5. Without them the waves idle at their spawn point.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE`
/// (:2056-2063) → classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature`
/// (`SetWalk(!setRun)`, `SetDefaultPathId(pathId)`) → `MotionMaster::Initialize`
#[tokio::test]
async fn a_temp_spawn_walks_its_named_path_and_runs() {
    const DAGGERSPINE_RAIDER: u32 = 2775;
    let mut fixture = TestMap::new();
    fixture.map().sim.paths.movement.insert(
        (DAGGERSPINE_RAIDER, 0),
        vec![node(1, 900.0), node(2, 901.0)],
    );
    fixture.map().sim.paths.movement.insert(
        (DAGGERSPINE_RAIDER, 3),
        vec![node(1, 10.0), node(2, 20.0), node(3, 30.0)],
    );
    let giver = fixture.spawn_creature(|_| {});
    let player = fixture.spawn_player(|_| {});
    let summon = next_summon(&mut fixture, DAGGERSPINE_RAIDER);
    let spawn = dbscripts::Step {
        datalong: [DAGGERSPINE_RAIDER, 0, 3],
        dataint: [1, 0, 0, 0],
        x: 1.0,
        y: 1.0,
        z: 1.0,
        ..step(10)
    };

    run(&mut fixture, spawn, giver, player);
    land(&mut fixture, summon, |creature| creature.movement_type = 2);

    let patrol: Vec<f32> = fixture
        .map()
        .sim
        .escort
        .patrols
        .get(&summon)
        .map(|patrol| patrol.path.iter().map(|wp| wp.x).collect())
        .unwrap_or_default();
    assert_eq!(
        patrol,
        vec![10.0, 20.0, 30.0],
        "path 3, not the default path 0"
    );
    assert!(
        fixture.map().sim.creature_runs_ooc.contains(&summon),
        "dataint = 1 spawns the summon running"
    );
}

/// A map script's path summon can arrive running and without some of its npc flags: Mizzle the
/// Crafty runs his throne walk with no gossip until its point-7 dbscript gives it back.
///
/// upstream: `instance_dire_maul.cpp` (`case TYPE_KING_GORDOK`) — `SummonCreature`, then
/// `RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`, `SetWalk(false)`, `MoveWaypoint()`
#[tokio::test]
async fn a_path_summon_arrives_running_without_its_stripped_npc_flags() {
    const MIZZLE: u32 = 14_353;
    let mut fixture = TestMap::new();
    fixture
        .map()
        .sim
        .paths
        .movement
        .insert((MIZZLE, 0), vec![node(1, 10.0), node(2, 20.0)]);
    let summon = next_summon(&mut fixture, MIZZLE);
    let player = fixture.spawn_player(|_| {});
    let position = fixture
        .map()
        .sim
        .map
        .get(player)
        .map(crate::entities::Entity::position)
        .expect("the player stands on the map");

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::SummonCreatureOnPath {
            entry: MIZZLE,
            position,
            despawn_ms: 0,
            path_id: 0,
            run: true,
            remove_npc_flags: 0x1,
            summoner: shared::ObjectGuid::EMPTY,
        }]);
    land(&mut fixture, summon, |creature| creature.npc_flags = 0x3);

    assert_eq!(
        creature_fields(&mut fixture, summon).map(|(npc_flags, _)| npc_flags),
        Some(0x2),
        "the gossip bit is gone, the others stay"
    );
    assert!(fixture.map().sim.creature_runs_ooc.contains(&summon));
    assert!(fixture.map().sim.escort.patrols.contains_key(&summon));
}

/// `TEMP_SPAWN_CREATURE`'s `dataint4` applies a `creature_spawn_data_template` row to the summon and
/// starts that row's relay script on it, against the dbscript's target (the Call of Water spirits,
/// relay 700701; Highlord Mograine, relay 9001).
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature` (:2091-2150)
#[tokio::test]
async fn a_temp_spawn_applies_its_spawn_data_template_and_relay() {
    const ENTRY: u32 = 12_345;
    const SPAWN_DATA: u32 = 88;
    const RELAY: u32 = 20_663;
    let mut fixture = TestMap::new();
    let mut store = crate::npc::NpcStore::default();
    store.set_spawn_templates([(
        SPAWN_DATA,
        crate::npc::SpawnDataTemplate {
            npc_flags: 2,
            unit_flags: -1,
            faction: 35,
            equipment_id: -1,
            spawn_flags: 1,
            relay_id: RELAY,
            ..crate::npc::SpawnDataTemplate::default()
        },
    )]);
    fixture.map().sim.npc_store = std::sync::Arc::new(store);
    fixture.map().sim.script_store = std::sync::Arc::new(dbscripts::ScriptStore::from_steps(
        dbscripts::ScriptKind::Relay,
        RELAY,
        vec![dbscripts::Step {
            delay: 5_000,
            ..step(0)
        }],
    ));
    let giver = fixture.spawn_creature(|_| {});
    let player = fixture.spawn_player(|_| {});
    let summon = next_summon(&mut fixture, ENTRY);
    let spawn = dbscripts::Step {
        datalong: [ENTRY, 0, 0],
        dataint: [0, 0, 0, i32::try_from(SPAWN_DATA).expect("fits")],
        x: 1.0,
        y: 1.0,
        z: 1.0,
        ..step(10)
    };

    run(&mut fixture, spawn, giver, player);
    land(&mut fixture, summon, |creature| {
        creature.npc_flags = 0;
        creature.faction = 7;
    });

    assert_eq!(
        creature_fields(&mut fixture, summon),
        Some((2, 35)),
        "the template's overrides apply"
    );
    assert!(fixture.map().sim.creature_runs_ooc.contains(&summon));
    assert!(
        fixture
            .map()
            .sim
            .pending_script_steps
            .iter()
            .any(
                |pending| pending.script == Some((dbscripts::ScriptKind::Relay, RELAY))
                    && pending.source == summon
                    && pending.target == player
            ),
        "the relay runs on the summon against the dbscript target"
    );
}

/// A summon whose `creature_spawn_data_template` sets `SPAWN_FLAG_DISABLE_GRAVITY` (0x04) levitates:
/// it carries `MOVEFLAG_LEVITATING` in its create, alongside the template's hover (0x02).
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature` (:2120-2127,
/// `SetHover(true)` / `SetLevitate(true)`) → classic/src/game/Entities/Unit.cpp `Unit::SetLevitate`
#[tokio::test]
async fn a_temp_spawn_with_gravity_disabled_levitates() {
    const ENTRY: u32 = 12_346;
    const SPAWN_DATA: u32 = 89;
    let mut fixture = TestMap::new();
    let mut store = crate::npc::NpcStore::default();
    store.set_spawn_templates([(
        SPAWN_DATA,
        crate::npc::SpawnDataTemplate {
            npc_flags: -1,
            unit_flags: -1,
            equipment_id: -1,
            spawn_flags: 0x04,
            ..crate::npc::SpawnDataTemplate::default()
        },
    )]);
    fixture.map().sim.npc_store = std::sync::Arc::new(store);
    let giver = fixture.spawn_creature(|_| {});
    let summon = next_summon(&mut fixture, ENTRY);
    let spawn = dbscripts::Step {
        datalong: [ENTRY, 0, 0],
        dataint: [0, 0, 0, i32::try_from(SPAWN_DATA).expect("fits")],
        x: 1.0,
        y: 1.0,
        z: 1.0,
        ..step(10)
    };

    run(&mut fixture, spawn, giver, giver);
    land(&mut fixture, summon, |_| {});

    let levitating = match fixture.map().sim.map.get(summon) {
        Some(crate::entities::Entity::Creature(creature)) => creature.levitating,
        _ => false,
    };
    assert!(levitating, "gravity-disabled summons levitate");
    let (flags, _) = crate::update::living_movement_flags(false, levitating, None);
    assert_eq!(
        flags & wire::MOVEFLAG_LEVITATING,
        wire::MOVEFLAG_LEVITATING,
        "its create carries MOVEFLAG_LEVITATING"
    );
}

/// How many `SMSG_MONSTER_MOVE`s `observer` was sent since the last drain.
fn monster_moves(fixture: &mut TestMap, observer: ObjectGuid) -> usize {
    fixture
        .sent_opcodes(observer)
        .into_iter()
        .filter(|opcode| *opcode == wire::opcodes::SMSG_MONSTER_MOVE)
        .count()
}

/// The stored facing of a unit on the map.
fn facing(fixture: &mut TestMap, guid: ObjectGuid) -> f32 {
    fixture
        .map()
        .sim
        .map
        .get(guid)
        .map(crate::entities::Entity::position)
        .expect("on the map")
        .orientation
}

/// `MOVE_TO`'s "just turn around" branch (x = y = z = 0) turns the source with a facing spline every
/// observer sees: High Overlord Saurfang's two facing-only steps for quest 7784, and the 98
/// `creature_movement` node scripts that turn a guard toward a speaker.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVE_TO` (:1864-1871) →
/// classic/src/game/Entities/Unit.cpp `Unit::SetFacingTo` (`MoveSplineInit::SetFacing` + `Launch`)
#[tokio::test]
async fn a_turn_only_move_to_sends_the_new_facing() {
    let mut fixture = TestMap::new();
    let saurfang = fixture.spawn_creature(|_| {});
    let observer = fixture.spawn_player(|player| player.position.x = 3.0);
    let _ = fixture.drain_packets(observer);
    let turn = dbscripts::Step { o: 1.5, ..step(3) };

    run(&mut fixture, turn, saurfang, observer);

    assert!((facing(&mut fixture, saurfang) - 1.5).abs() < 1e-6);
    assert_eq!(
        monster_moves(&mut fixture, observer),
        1,
        "the turn must reach the client"
    );
}

/// `SET_FACING` turns the source toward its target with a facing spline every observer sees.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_SET_FACING` (:2778-2797) →
/// classic/src/game/Entities/Unit.cpp `Unit::SetFacingToObject`
#[tokio::test]
async fn set_facing_turns_the_source_toward_its_target_on_the_client() {
    let mut fixture = TestMap::new();
    let guard = fixture.spawn_creature(|_| {});
    let speaker = fixture.spawn_player(|player| player.position.y = 3.0);
    let _ = fixture.drain_packets(speaker);

    run(&mut fixture, step(36), guard, speaker);

    assert!((facing(&mut fixture, guard) - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert_eq!(
        monster_moves(&mut fixture, speaker),
        1,
        "the turn must reach the client"
    );
}

/// `SET_FACING` with `resetFacing` turns the source to the reset facing of its current movement —
/// for a creature whose movement has none (idle, wandering), its RESPAWN facing, not the wander's
/// origin or a leash home — and does nothing at all without a target.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_SET_FACING` (:2778-2797:
/// `if (!pTarget) return false;` then `top()->GetResetPosition(...)` else `GetRespawnCoord`)
#[tokio::test]
async fn set_facing_reset_turns_to_the_respawn_facing_and_needs_a_target() {
    let mut fixture = TestMap::new();
    let guard = fixture.spawn_creature(|creature| creature.health = 100);
    let speaker = fixture.spawn_player(|player| player.position.y = 3.0);
    let at = fixture
        .map()
        .sim
        .map
        .get(guard)
        .map(crate::entities::Entity::position)
        .expect("spawned");
    fixture.map().sim.spawn_origins.insert(
        guard.counter(),
        crate::entities::Position {
            orientation: 2.0,
            ..at
        },
    );
    fixture.map().sim.wander.units.insert(
        guard,
        super::wander_state::Wander {
            origin: crate::entities::Position {
                orientation: 1.0,
                ..at
            },
            radius: 5.0,
            next_move_at: Instant::now(),
            moves_left: 1,
            confused: false,
            walk: true,
        },
    );
    let reset = dbscripts::Step {
        datalong: [1, 0, 0],
        ..step(36)
    };

    run(&mut fixture, reset, guard, ObjectGuid::EMPTY);
    assert!(
        facing(&mut fixture, guard).abs() < 1e-6,
        "no target: the command does nothing"
    );

    run(&mut fixture, reset, guard, speaker);
    assert!(
        (facing(&mut fixture, guard) - 2.0).abs() < 1e-6,
        "a wanderer's reset facing is its respawn facing, got {}",
        facing(&mut fixture, guard)
    );
}

/// `SCRIPT_COMMAND_EMOTE` plays its emote the `Unit::HandleEmote` way: the miner patrol's
/// `STATE_WORK_MINING` (233, an `Emotes.dbc` loop) becomes the looping `UNIT_NPC_EMOTESTATE` rather
/// than a one-shot `SMSG_EMOTE`, a `0` step clears that state, and a command emote (1, talk) is
/// still the one-shot.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_EMOTE` (:1812-1827) →
/// classic/src/game/Entities/Unit.cpp `Unit::HandleEmote` (:2324-2335)
#[tokio::test]
async fn a_state_emote_loops_and_emote_zero_clears_it() {
    const ONESHOT_TALK: u32 = 1;
    const STATE_WORK_MINING: u32 = 233;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_emote(ONESHOT_TALK, 0);
        dbc.push_emote(STATE_WORK_MINING, 1);
    });
    let miner = fixture.spawn_creature(|_| {});
    let observer = fixture.spawn_player(|player| player.position.x = 3.0);
    let _ = fixture.drain_packets(observer);
    let emote = |id: u32| dbscripts::Step {
        datalong: [id, 0, 0],
        ..step(1)
    };

    run(&mut fixture, emote(STATE_WORK_MINING), miner, miner);
    let state = fixture.sent_opcodes(observer);
    run(&mut fixture, emote(0), miner, miner);
    let clear = fixture.sent_opcodes(observer);
    run(&mut fixture, emote(ONESHOT_TALK), miner, miner);
    let talk = fixture.sent_opcodes(observer);

    let update = wire::opcodes::SMSG_UPDATE_OBJECT;
    assert_eq!(state, vec![update], "a state emote is UNIT_NPC_EMOTESTATE");
    // ...and it is stored on the creature, so a later create carries the cleared state.
    assert_eq!(
        match fixture.map().sim.map.get(miner) {
            Some(crate::entities::Entity::Creature(creature)) => creature.emote_state,
            _ => None,
        },
        Some(0),
        "the emote state is kept on the creature, not only broadcast"
    );
    assert_eq!(clear, vec![update], "emote 0 clears the state");
    assert_eq!(
        talk,
        vec![wire::opcodes::SMSG_EMOTE],
        "a command emote is one-shot"
    );
}

/// A two-step script under `kind`/`id`: a TALK at once and another 30 s later.
fn rp_script(kind: dbscripts::ScriptKind, id: u32) -> std::sync::Arc<dbscripts::ScriptStore> {
    std::sync::Arc::new(dbscripts::ScriptStore::from_steps(
        kind,
        id,
        vec![
            step(0),
            dbscripts::Step {
                delay: 30_000,
                ..step(0)
            },
        ],
    ))
}

/// How many steps of `kind`/`id` are queued.
fn queued(fixture: &mut TestMap, kind: dbscripts::ScriptKind, id: u32) -> usize {
    fixture
        .map()
        .sim
        .pending_script_steps
        .iter()
        .filter(|pending| pending.script == Some((kind, id)))
        .count()
}

/// Quest-start and quest-end scripts are unique by their SOURCE, the questgiver: when a second
/// player accepts or turns in while the giver's RP sequence is still running, nothing new is
/// queued — five players turning in quest 411 together see one copy, not five interleaved ones.
///
/// upstream: classic/src/game/Entities/Player.cpp (:12534, :12713 —
/// `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE`) → classic/src/game/Maps/Map.cpp `Map::ScriptsStart`
/// (:2181-2193)
#[tokio::test]
async fn a_quest_end_script_already_running_on_its_giver_is_not_started_again() {
    const QUEST_END: u32 = 411;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = rp_script(dbscripts::ScriptKind::QuestEnd, QUEST_END);
    let giver = fixture.spawn_creature(|_| {});
    let first = fixture.spawn_player(|_| {});
    let second = fixture.spawn_player(|_| {});
    let now = Instant::now();

    for player in [first, second] {
        fixture.map().start_dbscript_with(
            dbscripts::ScriptKind::QuestEnd,
            QUEST_END,
            giver,
            player,
            now,
            super::ScriptExec::Source,
        );
    }

    // The TALK at delay 0 ran inside the first start; its 30 s step is the one queued.
    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::QuestEnd, QUEST_END),
        1,
        "one run's delayed step: the second turn-in starts nothing"
    );
}

/// Every other start defaults to `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE_TARGET`: the same script on
/// the same `(source, target)` pair does not overlap itself, while a different target still runs.
///
/// upstream: classic/src/game/Maps/Map.h `Map::ScriptsStart`'s default argument, classic/src/game/
/// DBScripts/ScriptMgr.h `ScriptAction::IsSameScript`
#[tokio::test]
async fn a_default_start_is_unique_by_source_and_target() {
    const RELAY: u32 = 9_001;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = rp_script(dbscripts::ScriptKind::Relay, RELAY);
    let actor = fixture.spawn_creature(|_| {});
    let one = fixture.spawn_player(|_| {});
    let other = fixture.spawn_player(|_| {});
    let now = Instant::now();

    for target in [one, one, other] {
        fixture
            .map()
            .start_dbscript(dbscripts::ScriptKind::Relay, RELAY, actor, target, now);
    }

    // Each run's zero-delay TALK ran inside its start; the delayed steps are what is queued.
    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::Relay, RELAY),
        2,
        "the repeat on the same pair starts nothing; the other target runs its own copy"
    );
}

/// A script's zero-delay steps run inside the start itself, as upstream's do — so a
/// `TERMINATE_SCRIPT` at step 0 that finds no partner ends the run there: nothing after it is
/// queued, and a zero-delay step behind it never runs.
///
/// upstream: classic/src/game/Maps/Map.cpp `Map::ScriptsStart` (:2198-2212, "first handle all
/// scripts with 0 delay" — `if (sa.HandleScriptStep()) return true;`)
#[tokio::test]
async fn a_terminate_at_step_zero_stops_the_start_itself() {
    const JILL: u32 = 7052;
    const RELAY: u32 = 705_201;
    const STATE_WORK_MINING: u32 = 233;
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_emote(STATE_WORK_MINING, 1));
    fixture.map().sim.script_store = std::sync::Arc::new(dbscripts::ScriptStore::from_steps(
        dbscripts::ScriptKind::Relay,
        RELAY,
        vec![
            // No other creature of the entry in range: the run is terminated.
            dbscripts::Step {
                datalong: [JILL, 30, 0],
                ..step(31)
            },
            dbscripts::Step {
                datalong: [STATE_WORK_MINING, 0, 0],
                ..step(1)
            },
            dbscripts::Step {
                delay: 5_000,
                ..step(0)
            },
        ],
    ));
    let jill = fixture.spawn_creature(|creature| creature.entry = JILL);

    fixture.map().start_dbscript(
        dbscripts::ScriptKind::Relay,
        RELAY,
        jill,
        jill,
        Instant::now(),
    );

    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::Relay, RELAY),
        0,
        "the terminate at step 0 leaves nothing queued"
    );
    assert_eq!(
        match fixture.map().sim.map.get(jill) {
            Some(crate::entities::Entity::Creature(creature)) => creature.emote_state,
            _ => None,
        },
        None,
        "the zero-delay step behind the terminate never ran"
    );
}

/// The x of every node of `guid`'s current patrol.
fn patrol_xs(fixture: &mut TestMap, guid: ObjectGuid) -> Vec<f32> {
    fixture
        .map()
        .sim
        .escort
        .patrols
        .get(&guid)
        .map(|patrol| patrol.path.iter().map(|wp| wp.x).collect())
        .unwrap_or_default()
}

/// The generator on top of `guid`'s motion master.
fn top(
    fixture: &mut TestMap,
    guid: ObjectGuid,
) -> Option<crate::motion::motion_master::GeneratorKind> {
    fixture
        .map()
        .sim
        .motion_state
        .masters
        .get(&guid)
        .map(crate::motion::motion_master::MotionMaster::top_kind)
}

/// A patroller walking its default path.
fn patroller(fixture: &mut TestMap, entry: u32) -> ObjectGuid {
    let guid = fixture.spawn_creature(|creature| creature.entry = entry);
    super::motion_state::start_patrol(
        fixture.map(),
        guid,
        vec![node(1, 500.0), node(2, 501.0)],
        Instant::now(),
    );
    guid
}

/// `MOVEMENT` WAYPOINT with a path id walks the creature's own `creature_movement_template` path of
/// that id, node by node — not a shared `waypoint_path` that happens to have the same id, and not a
/// straight beeline to its last node. Bart Tidewater (`creature_movement` 148102: type 2, path 2)
/// walks entry 1481's three-node path 2.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` (:2340-2345) →
/// classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp `LoadPath` (:44-50)
#[tokio::test]
async fn movement_waypoint_walks_the_entry_template_path_of_that_id() {
    const BART: u32 = 1481;
    let mut fixture = TestMap::new();
    fixture
        .map()
        .sim
        .paths
        .movement
        .insert((BART, 2), vec![node(1, 10.0), node(2, 20.0), node(3, 30.0)]);
    fixture
        .map()
        .sim
        .paths
        .formation
        .insert(2, vec![node(1, -6692.0), node(2, -6693.0)]);
    let bart = patroller(&mut fixture, BART);
    let walk = dbscripts::Step {
        datalong: [2, 2, 0],
        ..step(20)
    };

    run(&mut fixture, walk, bart, bart);

    assert_eq!(patrol_xs(&mut fixture, bart), vec![10.0, 20.0, 30.0]);
    assert_eq!(
        top(&mut fixture, bart),
        Some(crate::motion::motion_master::GeneratorKind::Waypoint),
        "a real node-by-node walk, not a point move"
    );
}

/// `datalong3 & 0x2` reads the path from the shared `waypoint_path` table instead.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` (:2295-2297)
#[tokio::test]
async fn movement_waypoint_with_the_waypoint_path_flag_reads_waypoint_path() {
    let mut fixture = TestMap::new();
    fixture
        .map()
        .sim
        .paths
        .formation
        .insert(7, vec![node(1, 70.0), node(2, 71.0)]);
    let walker = patroller(&mut fixture, 99);
    let walk = dbscripts::Step {
        datalong: [2, 7, 0x2],
        ..step(20)
    };

    run(&mut fixture, walk, walker, walker);

    assert_eq!(patrol_xs(&mut fixture, walker), vec![70.0, 71.0]);
}

/// `MOVEMENT` IDLE parks a patroller: `StopMoving` + `Clear(false, true)` + `MoveIdle` drop its
/// waypoint generator. GENERIC script 3 'Change Movement To 0 - Idle' sits on 34 patrol nodes.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` IDLE (:2327-2331)
#[tokio::test]
async fn movement_idle_stops_a_patrol() {
    let mut fixture = TestMap::new();
    let walker = patroller(&mut fixture, 99);

    run(&mut fixture, step(20), walker, walker);

    assert_eq!(
        top(&mut fixture, walker),
        Some(crate::motion::motion_master::GeneratorKind::Idle)
    );
    assert!(!fixture.map().sim.escort.patrols.contains_key(&walker));
}

/// `MOVEMENT` RANDOM with a timer (`datalong3`) is a TIMED wander pushed over the patrol: the patrol
/// is suspended while it runs and resumes when the timer ends ('Random (30 secs TEMP)', scripts 21,
/// 44001, 406401). Without `COMMAND_ADDITIONAL` it centres on the spawn point, and a zero radius
/// takes the spawn's own wander distance.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` RANDOM
/// (:2332-2350) → `MotionMaster::MoveRandomAroundPoint` (`TimedWanderMovementGenerator`)
#[tokio::test]
async fn movement_random_with_a_timer_suspends_the_patrol_until_it_ends() {
    let mut fixture = TestMap::new();
    let walker = patroller(&mut fixture, 99);
    if let Some(crate::entities::Entity::Creature(creature)) = fixture.map().sim.map.get_mut(walker)
    {
        creature.wander_distance = 7.0;
        creature.position.x = 40.0;
    }
    let spawn = crate::entities::Position {
        map: 0,
        zone: 0,
        x: 12.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
    };
    fixture
        .map()
        .sim
        .spawn_origins
        .insert(walker.counter(), spawn);
    let wander = dbscripts::Step {
        datalong: [1, 0, 30_000],
        ..step(20)
    };
    let now = Instant::now();

    run(&mut fixture, wander, walker, walker);

    let (origin_x, radius) = fixture
        .map()
        .sim
        .wander
        .units
        .get(&walker)
        .map(|w| (w.origin.x, w.radius))
        .expect("a wander was installed");
    assert_eq!(
        (origin_x, radius),
        (12.0, 7.0),
        "spawn point, spawn wander distance"
    );
    assert_eq!(
        top(&mut fixture, walker),
        Some(crate::motion::motion_master::GeneratorKind::Idle),
        "the patrol is suspended under the wander"
    );

    fixture
        .map()
        .expire_scripted_wanders(now + std::time::Duration::from_secs(31));

    assert!(!fixture.map().sim.wander.units.contains_key(&walker));
    assert_eq!(
        top(&mut fixture, walker),
        Some(crate::motion::motion_master::GeneratorKind::Waypoint),
        "the patrol resumes when the timed wander ends"
    );
}

/// `MOVEMENT` RANDOM wanders at the gait the step names: `MoveRandomAroundPoint(..., textId[0] ==
/// 0)` walks unless `dataint` is set, whatever the creature's own walk/run state — 1 of the 72
/// untimed RANDOM rows runs.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` RANDOM (:2340-2348)
/// → classic/src/game/MotionGenerators/RandomMovementGenerator.cpp `_setLocation`
/// (`init.SetWalk(i_walk)`)
#[tokio::test]
async fn movement_random_walks_unless_its_dataint_is_set() {
    let gait = |dataint: i32, runs_ooc: bool| {
        let mut fixture = TestMap::new();
        let wanderer = fixture.spawn_creature(|creature| creature.health = 100);
        if runs_ooc {
            fixture.map().sim.creature_runs_ooc.insert(wanderer);
        }
        let wander = dbscripts::Step {
            datalong: [1, 5, 0],
            dataint: [dataint, 0, 0, 0],
            ..step(20)
        };
        run(&mut fixture, wander, wanderer, wanderer);
        fixture.map().start_wander_leg(wanderer, Instant::now());
        fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&wanderer)
            .and_then(crate::motion::motion_master::MotionMaster::spline_is_walk)
    };
    assert_eq!(
        gait(0, true),
        Some(true),
        "dataint 0 walks, even for a runner"
    );
    assert_eq!(gait(1, false), Some(false), "a set dataint runs");
}

/// A script's `MOVEMENT` WAYPOINT/PATH hands its target to the path: each node's movement script
/// runs against that target rather than against the walker.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` (:2318-2330,
/// `targetGuid = pTarget->GetObjectGuid()`) → `MoveWaypoint(..., targetGuid)` →
/// classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp `OnArrived` (`ScriptsStart(
/// SCRIPT_TYPE_CREATURE_MOVEMENT, node.script_id, &creature, m_guid ? GetWorldObject(m_guid) :
/// &creature)`)
#[tokio::test]
async fn movement_waypoint_runs_its_node_scripts_against_the_scripts_target() {
    const WALKER: u32 = 1481;
    const NODE_SCRIPT: u32 = 148_101;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = std::sync::Arc::new(dbscripts::ScriptStore::from_steps(
        dbscripts::ScriptKind::CreatureMovement,
        NODE_SCRIPT,
        vec![dbscripts::Step {
            delay: 1_000,
            ..step(0)
        }],
    ));
    let mut first = node(1, 10.0);
    first.script_id = NODE_SCRIPT;
    fixture
        .map()
        .sim
        .paths
        .movement
        .insert((WALKER, 2), vec![first, node(2, 20.0)]);
    let walker = patroller(&mut fixture, WALKER);
    let player = fixture.spawn_player(|_| {});
    let walk = dbscripts::Step {
        datalong: [2, 2, 0],
        ..step(20)
    };

    run(&mut fixture, walk, walker, player);
    super::motion_state::fire_patrol_arrival(fixture.map(), walker, 0, Instant::now());

    let targets: Vec<ObjectGuid> = fixture
        .map()
        .sim
        .pending_script_steps
        .iter()
        .filter(|pending| {
            pending.script == Some((dbscripts::ScriptKind::CreatureMovement, NODE_SCRIPT))
        })
        .map(|pending| pending.target)
        .collect();
    assert_eq!(
        targets,
        vec![player],
        "the node script runs against the target"
    );
}

/// The spline-flags word of an `SMSG_MONSTER_MOVE` body: after the packed mover guid, the 12-byte
/// position, the spline id and the facing-type byte.
fn spline_flags(body: &[u8]) -> Option<u32> {
    let mask = *body.first()?;
    let at = 1 + mask.count_ones() as usize + 12 + 4 + 1;
    let word = body.get(at..at + 4)?;
    Some(u32::from_le_bytes([
        *word.first()?,
        *word.get(1)?,
        *word.get(2)?,
        *word.get(3)?,
    ]))
}

/// `MOVEMENT` PATH walks the path rather than flying it unless the script sets the flying flag
/// (`datalong3 & 0x4`), which none of the 10 classic rows does: the leg is a ground spline, with no
/// `Flying` spline flag on the wire.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` PATH (:2350-2354,
/// `MovePath(..., flying = timerOrPassTargetOrCyclic & 0x4, speed, cyclic = & 0x8, targetGuid)`) →
/// classic/src/game/MotionGenerators/PathMovementGenerator.cpp `FixedPathMovementGenerator::Move`
/// (`if (m_flying) init.SetFly(); else { /* non catmullrom */ ... }`)
#[tokio::test]
async fn movement_path_walks_unless_the_script_asks_it_to_fly() {
    /// `MoveSplineFlag::Flying`.
    const SPLINEFLAG_FLYING: u32 = 0x0000_0200;
    let leg_flags = |flags: u32| {
        let mut fixture = TestMap::new();
        fixture
            .map()
            .sim
            .paths
            .movement
            .insert((99, 4), vec![node(1, 5.0), node(2, 10.0)]);
        let walker = patroller(&mut fixture, 99);
        let observer = fixture.spawn_player(|player| player.position.x = 3.0);
        let path = dbscripts::Step {
            datalong: [3, 4, flags],
            ..step(20)
        };
        run(&mut fixture, path, walker, walker);
        let _ = fixture.drain_packets(observer);
        super::motion_state::update_motion(fixture.map(), Instant::now(), true);
        fixture
            .drain_packets(observer)
            .into_iter()
            .find_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_MONSTER_MOVE =>
                {
                    spline_flags(&body)
                }
                _ => None,
            })
            .expect("the path launched a leg")
    };
    assert_eq!(
        leg_flags(0) & SPLINEFLAG_FLYING,
        0,
        "a walked path is a ground spline"
    );
    assert_ne!(
        leg_flags(0x4) & SPLINEFLAG_FLYING,
        0,
        "the flying flag flies it"
    );
}

/// `MOVEMENT` is skipped while the source is in combat.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` (:2287-2291)
#[tokio::test]
async fn movement_is_skipped_in_combat() {
    let mut fixture = TestMap::new();
    let walker = patroller(&mut fixture, 99);
    let foe = fixture.spawn_player(|player| player.position.x = 2.0);
    fixture.map().begin_attack(walker, foe, Instant::now());
    assert!(fixture.map().sim.melee.state.contains_key(&walker));

    run(&mut fixture, step(20), walker, walker);

    assert_eq!(patrol_xs(&mut fixture, walker), vec![500.0, 501.0]);
}

/// `MOVE_TO` walks the source there on its motion master, pushed over its patrol (which resumes
/// afterwards) instead of snapping the server position, at the step's `speed`, and starts its relay
/// script (`datalong`) on arrival with the step's target.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVE_TO` (:1885-1893) →
/// `MotionMaster::MovePoint` → classic/src/game/MotionGenerators/PointMovementGenerator.cpp
/// `PointMovementGenerator::MovementInform` (the relay)
#[tokio::test]
async fn move_to_walks_over_the_patrol_and_starts_its_relay_on_arrival() {
    const RELAY: u32 = 720_703;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = std::sync::Arc::new(dbscripts::ScriptStore::from_steps(
        dbscripts::ScriptKind::Relay,
        RELAY,
        vec![dbscripts::Step {
            delay: 1_000,
            ..step(0)
        }],
    ));
    let walker = patroller(&mut fixture, 99);
    let player = fixture.spawn_player(|player| player.position.y = 3.0);
    let move_to = dbscripts::Step {
        datalong: [RELAY, 0, 0],
        speed: 7.0,
        x: 21.0,
        y: 0.0,
        z: 0.0,
        ..step(3)
    };
    let now = Instant::now();

    run(&mut fixture, move_to, walker, player);

    let x = fixture
        .map()
        .sim
        .map
        .get(walker)
        .map(crate::entities::Entity::position)
        .expect("walker")
        .x;
    assert!(
        x.abs() < 1e-3,
        "the server position is not snapped ahead of the client"
    );
    assert_eq!(
        top(&mut fixture, walker),
        Some(crate::motion::motion_master::GeneratorKind::Point)
    );
    let speed = fixture
        .map()
        .sim
        .motion_state
        .masters
        .get(&walker)
        .and_then(crate::motion::motion_master::MotionMaster::spline_speed);
    assert_eq!(speed, Some(7.0));

    super::motion_state::tick_move_arrivals(fixture.map(), now + std::time::Duration::from_secs(4));

    assert!(
        fixture
            .map()
            .sim
            .pending_script_steps
            .iter()
            .any(|pending| {
                pending.script == Some((dbscripts::ScriptKind::Relay, RELAY))
                    && pending.source == walker
                    && pending.target == player
            }),
        "the relay starts on arrival"
    );
}

/// `MOVE_TO` with `dataint = 1` walks the source back to its respawn point.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVE_TO` (:1850-1861)
#[tokio::test]
async fn move_to_with_text_one_returns_to_the_respawn_point() {
    let mut fixture = TestMap::new();
    let troyas = fixture.spawn_creature(|creature| creature.position.x = 30.0);
    let spawn = crate::entities::Position {
        map: 0,
        zone: 0,
        x: 5.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
    };
    fixture
        .map()
        .sim
        .spawn_origins
        .insert(troyas.counter(), spawn);
    let home = dbscripts::Step {
        dataint: [1, 0, 0, 0],
        ..step(3)
    };

    run(&mut fixture, home, troyas, troyas);

    let dest = fixture
        .map()
        .sim
        .motion_state
        .masters
        .get(&troyas)
        .and_then(crate::motion::motion_master::MotionMaster::spline_final);
    assert_eq!(dest.map(|d| d.x), Some(5.0));
}

/// `SEND_AI_EVENT` with no radius and a PLAYER target delivers the event to the SOURCE creature's
/// own AI, with the player as its sender and invoker — the script tells the NPC "this player did
/// it". The port only handled the radius and creature-target arms, so the event was dropped.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_SEND_AI_EVENT` (:2772-2773 —
/// `pSource->AI()->ReceiveAIEvent(type, pTarget, pTarget, value)`)
#[tokio::test]
async fn send_ai_event_to_a_player_target_reaches_the_source_itself() {
    const ENTRY: u32 = 7201;
    const AI_EVENT_CUSTOM_A: i32 = 5;
    const SEND_AI_EVENT: u32 = 35;
    let mut fixture = TestMap::new();
    fixture.map().sim.ai_store = std::sync::Arc::new(crate::ai::AiStore::for_test(
        ENTRY,
        vec![crate::ai::AiEvent {
            event_type: crate::ai::event::RECEIVE_AI_EVENT,
            inverse_phase_mask: 0,
            chance: 100,
            flags: 0x01,
            params: [AI_EVENT_CUSTOM_A, 0, 0, 0, 0, 0],
            actions: [
                crate::ai::AiAction {
                    kind: crate::ai::action::SET_PHASE,
                    params: [2, 0, 0],
                },
                crate::ai::AiAction::default(),
                crate::ai::AiAction::default(),
            ],
        }],
    ));
    let npc = fixture.spawn_creature(|creature| creature.entry = ENTRY);
    let events = fixture.map().sim.ai_store.events(ENTRY).to_vec();
    let state = crate::ai::AiState::new(&events, Instant::now().into_std(), &mut rand::rng());
    fixture.map().sim.ai.insert(npc, state);
    let player = fixture.spawn_player(|player| player.position.x = 2.0);
    let send = dbscripts::Step {
        datalong: [AI_EVENT_CUSTOM_A.unsigned_abs(), 0, 0],
        ..step(SEND_AI_EVENT)
    };

    run(&mut fixture, send, npc, player);

    assert_eq!(
        fixture.map().sim.ai.get(&npc).map(|state| state.phase),
        Some(2),
        "the source's own row answered the event"
    );
}

/// An event script picks its uniqueness from who started it: a creature or gameobject SOURCE
/// makes it unique by source, else a creature or gameobject TARGET makes it unique by target, and
/// only a player-to-player start keeps the default pair. So two players using the same goober
/// (player source, goober target) share one run, while a gameobject driving the event (the
/// Eastern Plaguelands tower tick) runs once whoever stands in range.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `StartEvents_Event` (:3476-3482)
#[tokio::test]
async fn an_event_script_is_unique_by_its_world_object() {
    const EVENT: u32 = 9_002;
    let mut fixture = TestMap::new();
    fixture.map().sim.script_store = rp_script(dbscripts::ScriptKind::Event, EVENT);
    let goober = fixture.spawn_gameobject(|_| {});
    let first = fixture.spawn_player(|_| {});
    let second = fixture.spawn_player(|_| {});
    let now = Instant::now();
    // Each run's zero-delay step runs inside the start, so a run leaves its one 30 s step queued.

    // Two players use the same goober: unique by the goober (the target).
    for player in [first, second] {
        fixture
            .map()
            .start_event_dbscript(EVENT, player, goober, now);
    }
    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::Event, EVENT),
        1,
        "the second use of the goober starts nothing"
    );

    // The goober as the source, with a different player each time: unique by the goober.
    for player in [first, second] {
        fixture
            .map()
            .start_event_dbscript(EVENT, goober, player, now);
    }
    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::Event, EVENT),
        2,
        "one run with the goober as source, whichever player is the target"
    );

    // Player to player: the default pair.
    for target in [second, second, first] {
        fixture
            .map()
            .start_event_dbscript(EVENT, first, target, now);
    }
    assert_eq!(
        queued(&mut fixture, dbscripts::ScriptKind::Event, EVENT),
        4,
        "a player-sourced, player-targeted event is unique by the pair"
    );
}
