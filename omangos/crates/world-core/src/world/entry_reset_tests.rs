//! A creature's template state across lives and temporary factions: what `ResetEntry(true)` puts
//! back on respawn, and the `SetFactionTemporary` / `ClearTemporaryFaction` restore rules.

use tokio::time::Instant;

use super::harness::TestMap;
use crate::entities::Entity;

/// `UNIT_NPC_FLAG_GOSSIP | UNIT_NPC_FLAG_QUESTGIVER`.
const GOSSIP_AND_QUESTGIVER: u32 = 0x3;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`.
const IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// `UNIT_FLAG_SKINNABLE`.
const SKINNABLE: u32 = 0x0400_0000;
/// A friendly and a hostile faction template.
const FRIENDLY: u32 = 35;
const HOSTILE: u32 = 14;

/// `(npc_flags, faction, unit_flags)` of `creature`.
fn state(fixture: &mut TestMap, creature: shared::ObjectGuid) -> (u32, u32, u32) {
    match fixture.map().sim.map.get(creature) {
        Some(Entity::Creature(c)) => (c.npc_flags, c.faction, c.unit_flags),
        _ => (0, 0, 0),
    }
}

/// Gerenzo's Orders (1090) and the Gizelton Caravan (5821/5943) start scripts strip QUESTGIVER
/// (`MODIFY_NPC_FLAGS`), escorts zero their npc flags, and scripts write permanent factions. If
/// the NPC dies mid-event, upstream respawns it from its template — a questgiver again, in its own
/// faction. The port only reset health, so it came back with no quest marker.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetDeathState` (`JUST_ALIVED`,
/// :1911-1940) → `ResetEntry(true)` → `UpdateEntry` (:540-575)
#[tokio::test]
async fn a_respawn_restores_the_template_faction_and_flags() {
    let mut fixture = TestMap::new();
    let npc = fixture.spawn_creature(|creature| {
        creature.faction = FRIENDLY;
        creature.npc_flags = GOSSIP_AND_QUESTGIVER;
        creature.unit_flags = IMMUNE_TO_PLAYER;
    });
    // The event script's writes, then a death that leaves a skinnable corpse.
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(npc) {
        creature.npc_flags = 0;
        creature.faction = HOSTILE;
        creature.unit_flags = SKINNABLE;
        creature.health = 0;
    }

    fixture.map().respawn_creature(npc, Instant::now());

    let (npc_flags, faction, unit_flags) = state(&mut fixture, npc);
    assert_eq!(npc_flags, GOSSIP_AND_QUESTGIVER, "a questgiver again");
    assert_eq!(faction, FRIENDLY, "its own faction again");
    assert_eq!(
        unit_flags, IMMUNE_TO_PLAYER,
        "the template unit flags, and no skinnable bit"
    );
}

/// Runs `act` with a [`ScriptCtx`](super::ScriptCtx) for `me`, the way a native script sees it.
fn as_script(
    fixture: &mut TestMap,
    me: shared::ObjectGuid,
    act: impl FnOnce(&mut super::ScriptCtx<'_>),
) {
    let mut ctx = super::ScriptCtx {
        task: fixture.map(),
        me,
    };
    act(&mut ctx);
}

/// A dwarf of the Tomb of the Seven turns hostile for his fight and is himself again once a wipe
/// sends him home: `SetFactionTemporary(hostile, RESTORE_REACH_HOME | TOGGLE_IMMUNE_TO_PLAYER)`.
/// The swap lifts his `IMMUNE_TO_PLAYER` bit while it holds and the evade home puts the template
/// faction and the bit back. Scripts could only ask for a restore on RESPAWN before, so the port
/// wrote such factions permanently.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetFactionTemporary` (:2653-2670)
/// and `ClearTemporaryFaction` (:2672-2698)
#[tokio::test]
async fn a_scripted_temporary_faction_comes_off_when_its_restore_event_fires() {
    let mut fixture = TestMap::new();
    let dwarf = fixture.spawn_creature(|creature| {
        creature.faction = FRIENDLY;
        creature.unit_flags = IMMUNE_TO_PLAYER;
    });
    as_script(&mut fixture, dwarf, |ctx| {
        ctx.set_creature_faction_temporary(
            dwarf,
            HOSTILE,
            super::TEMPFACTION_RESTORE_REACH_HOME | super::TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER,
        );
    });
    let (_, faction, unit_flags) = state(&mut fixture, dwarf);
    assert_eq!(faction, HOSTILE);
    assert_eq!(
        unit_flags & IMMUNE_TO_PLAYER,
        0,
        "the toggle lifted the immunity"
    );

    if let Some(home) = fixture.map().sim.map.get(dwarf).map(Entity::position) {
        fixture.map().evade(dwarf, home);
    }
    // The run home's spline finishes: `HomeMovementGenerator::Finalize`.
    fixture.map().fire_reached_home(dwarf);

    let (_, faction, unit_flags) = state(&mut fixture, dwarf);
    assert_eq!(
        faction, FRIENDLY,
        "reaching home restored the template faction"
    );
    assert_eq!(
        unit_flags & IMMUNE_TO_PLAYER,
        IMMUNE_TO_PLAYER,
        "and the immunity"
    );
}

/// An evade is a combat stop: a swap made with `TEMPFACTION_RESTORE_COMBAT_STOP` alone (Private
/// Hendel turning on the questgiver, the Theramore sparring pair) comes off when the creature
/// evades. The port's evade ended the fight without the combat-stop restore, so only a
/// `RESTORE_REACH_HOME` swap came off.
///
/// upstream: classic/src/game/AI/BaseAI/UnitAI.cpp `UnitAI::EnterEvadeMode` → `Unit::CombatStop`
/// → `Creature::ClearTemporaryFaction` (`TEMPFACTION_RESTORE_COMBAT_STOP`)
#[tokio::test]
async fn an_evade_ends_a_combat_stop_temporary_faction() {
    let mut fixture = TestMap::new();
    let hendel = fixture.spawn_creature(|creature| creature.faction = FRIENDLY);
    as_script(&mut fixture, hendel, |ctx| {
        ctx.set_creature_faction_temporary(hendel, HOSTILE, super::TEMPFACTION_RESTORE_COMBAT_STOP);
    });
    assert_eq!(state(&mut fixture, hendel).1, HOSTILE);

    if let Some(home) = fixture.map().sim.map.get(hendel).map(Entity::position) {
        fixture.map().evade(hendel, home);
    }

    assert_eq!(state(&mut fixture, hendel).1, FRIENDLY);
}

/// A second `SetFactionTemporary` replaces the first one's mask (`m_temporaryFactionFlags =
/// tempFactionFlags`): a swap re-made with `TEMPFACTION_NONE` no longer comes off at combat stop.
/// The port kept the FIRST mask for good.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetFactionTemporary` (:2655)
#[tokio::test]
async fn a_second_temporary_faction_replaces_the_first_ones_restore_rules() {
    let mut fixture = TestMap::new();
    let npc = fixture.spawn_creature(|creature| creature.faction = FRIENDLY);
    as_script(&mut fixture, npc, |ctx| {
        ctx.set_creature_faction_temporary(npc, HOSTILE, super::TEMPFACTION_RESTORE_COMBAT_STOP);
        ctx.set_creature_faction_temporary(npc, HOSTILE, super::TEMPFACTION_NONE);
    });

    fixture.map().combat_stop(npc);

    assert_eq!(
        state(&mut fixture, npc).1,
        HOSTILE,
        "no restore trigger is armed any more"
    );
}

/// `ClearTemporaryFaction` puts back the TEMPLATE faction — not whatever the creature held when
/// the swap was made, which a permanent `setFaction` earlier in the script may have changed.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::ClearTemporaryFaction`
/// (`setFaction(GetCreatureInfo()->Faction)`, :2681)
#[tokio::test]
async fn clearing_a_temporary_faction_restores_the_template_faction() {
    const OTHER: u32 = 90;
    let mut fixture = TestMap::new();
    let npc = fixture.spawn_creature(|creature| creature.faction = FRIENDLY);
    as_script(&mut fixture, npc, |ctx| {
        ctx.set_creature_faction(npc, OTHER);
        ctx.set_creature_faction_temporary(npc, HOSTILE, super::TEMPFACTION_RESTORE_RESPAWN);
        ctx.clear_creature_temporary_faction(npc);
    });

    assert_eq!(state(&mut fixture, npc).1, FRIENDLY);
}

/// `UNIT_FLAG_SWIMMING`.
const SWIMMING: u32 = 0x0000_8000;

/// A `HeightMap` over a scratch tile whose ground is at `ground` under water at `surface`,
/// covering world (-20, -20).
fn watery(scratch: &str, ground: f32, surface: f32) -> terrain::HeightMap {
    let root = std::env::temp_dir().join(format!("omangos-swim-{scratch}-{}", std::process::id()));
    let dir = root.join("maps").join("0");
    std::fs::create_dir_all(&dir).expect("creating the scratch map directory");
    let tile = terrain::HeightTile::from_grids(
        vec![ground; 129 * 129],
        vec![ground; 128 * 128],
        vec![1; 16 * 16],
        terrain::LiquidGrids {
            kinds: vec![terrain::LIQUID_WATER; 16 * 16],
            show: vec![0xFF; 128 * 128 / 8],
            heights: vec![surface; 129 * 129],
        },
    )
    .expect("the grids are the documented lengths");
    let mut bytes = Vec::new();
    tile.write(&mut bytes).expect("serialising the tile");
    std::fs::write(dir.join("32_32.map"), &bytes).expect("writing the tile");
    terrain::HeightMap::new(root.join("maps"), 0)
}

/// A creature that can swim, spawned in water deep enough to swim in, is created with
/// `UNIT_FLAG_SWIMMING` (the swim animation), and a respawn's `ResetEntry` keeps it: `UpdateEntry`
/// re-derives it every time. A `CREATURE_EXTRA_FLAG_WALK_IN_WATER` crab walks the same water bed.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:437-442 the
/// `MOVEFLAG_SWIMMING` decision, :575-577 `unitFlags |= UNIT_FLAG_SWIMMING`)
#[tokio::test]
async fn a_creature_spawned_in_deep_water_swims_across_respawns() {
    /// `CREATURE_EXTRA_FLAG_WALK_IN_WATER`. upstream: Creature.h (:64).
    const WALK_IN_WATER: u32 = 0x0000_8000;
    let mut fixture = TestMap::new();
    fixture.map().sim.height = watery("deep", -20.0, 0.0);
    let place = |fixture: &mut TestMap, entry: u32, extra_flags: u32| {
        let mut creature = crate::entities::Creature::test_dummy();
        creature.entry = entry;
        creature.guid =
            shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, entry);
        creature.extra_flags = extra_flags;
        creature.position.x = -20.0;
        creature.position.y = -20.0;
        creature.position.z = -10.0;
        creature.capture_entry_defaults();
        let guid = creature.guid;
        fixture.map().place_creature(creature, Instant::now());
        guid
    };
    let shark = place(&mut fixture, 9401, 0);
    let crab = place(&mut fixture, 9402, WALK_IN_WATER);

    assert_ne!(
        state(&mut fixture, shark).2 & SWIMMING,
        0,
        "the shark swims"
    );
    assert_eq!(state(&mut fixture, crab).2 & SWIMMING, 0, "the crab walks");

    if let Some(Entity::Creature(c)) = fixture.map().sim.map.get_mut(shark) {
        c.reset_entry();
    }
    assert_ne!(
        state(&mut fixture, shark).2 & SWIMMING,
        0,
        "ResetEntry re-derives the swim flag"
    );
}

/// Whether the water at its spawn point is deep enough to swim in is measured against the
/// creature's own `GetCollisionHeight()`: its model's `CollisionHeight` at its scale. Three yards of
/// water float a creature of the default height but not a giant whose model stands 4.5 yards tall.
/// The port measured every creature by the default height.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:437-442,
/// `IsSwimmable(..., GetCollisionHeight())`) over classic/src/game/Entities/Unit.cpp
/// `Unit::GetCollisionHeight` (:11930-11958)
#[tokio::test]
async fn a_creature_too_tall_for_the_water_at_its_spawn_does_not_swim() {
    /// A model 4.5 yards tall.
    const TALL_DISPLAY: u32 = 9001;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_display_model(TALL_DISPLAY, 1.0, 1.0);
        if let Some(model) = dbc.creature_model_data.rows.last_mut() {
            model.collision_height = 4.5;
        }
    });
    fixture.map().sim.height = watery("shallow", -3.0, 0.0);
    let place = |fixture: &mut TestMap, entry: u32, display_id: u32| {
        let mut creature = crate::entities::Creature::test_dummy();
        creature.entry = entry;
        creature.guid =
            shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, entry);
        creature.display_id = display_id;
        creature.scale = 1.0;
        creature.position.x = -20.0;
        creature.position.y = -20.0;
        creature.position.z = -3.0;
        creature.capture_entry_defaults();
        let guid = creature.guid;
        fixture.map().place_creature(creature, Instant::now());
        guid
    };
    let fish = place(&mut fixture, 9403, 0);
    let giant = place(&mut fixture, 9404, TALL_DISPLAY);

    assert_ne!(
        state(&mut fixture, fish).2 & SWIMMING,
        0,
        "three yards of water float the default height"
    );
    assert_eq!(
        state(&mut fixture, giant).2 & SWIMMING,
        0,
        "but not a 4.5-yard model"
    );
}

/// A static spawn whose `creature_spawn_data_template` row sets `SPAWN_FLAG_RUN_ON_SPAWN` runs as
/// its default walk mode, and again after a respawn: `SetDeathState(JUST_ALIVED)` resets the walk
/// mode (`SetWalk(true, true)`) and then `ResetEntry` → `UpdateEntry` re-applies the spawn flag.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:446-448) and
/// `Creature::SetDeathState` (`JUST_ALIVED`, :1918-1919)
#[tokio::test]
async fn a_run_on_spawn_static_spawn_runs_in_every_life() {
    let mut fixture = TestMap::new();
    let place = |fixture: &mut TestMap, entry: u32, runs: bool| {
        let mut creature = crate::entities::Creature::test_dummy();
        creature.entry = entry;
        creature.guid =
            shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, entry);
        creature.spawn_runs = runs;
        creature.capture_entry_defaults();
        let guid = creature.guid;
        fixture.map().place_creature(creature, Instant::now());
        guid
    };
    let runner = place(&mut fixture, 9411, true);
    let walker = place(&mut fixture, 9412, false);

    assert!(fixture.map().sim.creature_runs_ooc.contains(&runner));
    assert!(!fixture.map().sim.creature_runs_ooc.contains(&walker));

    if let Some(Entity::Creature(c)) = fixture.map().sim.map.get_mut(runner) {
        c.health = 0;
    }
    fixture.map().respawn_creature(runner, Instant::now());
    assert!(
        fixture.map().sim.creature_runs_ooc.contains(&runner),
        "the respawn runs again"
    );
}

/// An evading patrol runs home to the node it last stood at, not to the spot the caller handed in:
/// the home generator asks the default movement for its reset point before it falls back to the
/// combat start position.
///
/// upstream: classic/src/game/MotionGenerators/HomeMovementGenerator.cpp `_setTargetLocation`
/// (:46-51) over `WaypointMovementGenerator<Creature>::GetResetPosition` (:515-523)
#[tokio::test]
async fn an_evading_patrol_runs_home_to_the_node_it_last_stood_at() {
    use crate::motion::motion_master::{
        MotionCtx, MotionMaster, Transform, WaypointGenerator, WaypointNode, WaypointWrap,
    };
    use crate::motion::spline::Vec3;
    let mut fixture = TestMap::new();
    let guard = fixture.spawn_creature(|creature| creature.position.x = 30.0);
    let now = Instant::now();
    let node = |x: f32| WaypointNode {
        orientation: None,
        pos: Vec3::new(x, 0.0, 0.0),
        wait: std::time::Duration::from_millis(5_000),
    };
    let mut mm = MotionMaster::new(now);
    mm.set_primary(Box::new(WaypointGenerator::new(
        vec![node(0.0), node(10.0)],
        1,
        WaypointWrap::Cyclic,
        2.5,
        true,
    )));
    let ctx = |x: f32, o: f32| MotionCtx {
        now,
        owner: Transform {
            point: Vec3::new(x, 0.0, 0.0),
            orientation: o,
        },
        owner_is_player: false,
        owner_speed_rate: 1.0,
        owner_bounding_radius: 0.5,
        target_bounding_radius: 0.0,
        has_spline: false,
        spline_final: None,
        target: None,
        chase: None,
        flee: None,
        wander: None,
    };
    // Launch toward node 1, then arrive there facing 1.5 and pause.
    mm.decide(&ctx(0.0, 0.0));
    mm.decide(&ctx(10.0, 1.5));
    fixture.map().sim.motion_state.masters.insert(guard, mm);

    // Dragged off to x = 30 and sent home with that spot as the caller's anchor.
    let dragged = fixture
        .map()
        .sim
        .map
        .get(guard)
        .map(Entity::position)
        .expect("the guard is on the map");
    fixture.map().evade(guard, dragged);

    let dest = fixture
        .map()
        .sim
        .motion_state
        .masters
        .get(&guard)
        .and_then(MotionMaster::point_dest)
        .expect("the guard runs home");
    assert!(
        (dest.x - 10.0).abs() < 1e-3,
        "home is the node it last stood at, got {dest:?}"
    );
}

/// A creature told to evade without ever having fought has no combat start position, so it runs
/// home to its respawn point rather than stopping where it stands.
///
/// upstream: classic/src/game/MotionGenerators/HomeMovementGenerator.cpp `_setTargetLocation`
/// (:48-51) — `if (pos.IsEmpty()) owner.GetRespawnCoord(...)`
#[tokio::test]
async fn an_evade_with_no_fight_behind_it_runs_home_to_the_spawn_point() {
    let mut fixture = TestMap::new();
    let npc = fixture.spawn_creature(|creature| creature.position.x = 30.0);
    let spawn = crate::entities::Position {
        x: 5.0,
        ..fixture
            .map()
            .sim
            .map
            .get(npc)
            .map(Entity::position)
            .expect("the npc is on the map")
    };
    fixture.map().sim.spawn_origins.insert(npc.counter(), spawn);

    super::ScriptCtx {
        task: fixture.map(),
        me: npc,
    }
    .enter_evade();

    let dest = fixture
        .map()
        .sim
        .motion_state
        .masters
        .get(&npc)
        .and_then(crate::motion::motion_master::MotionMaster::point_dest)
        .expect("the npc runs home");
    assert!(
        (dest.x - 5.0).abs() < 1e-3,
        "home is the spawn point, got {dest:?}"
    );
}

/// A scripted `SetFacingTo` on a creature that is walking a leg stops it where its spline has
/// carried it and turns it there: the in-place facing launch replaces the moving spline.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFacingTo` (:4433-4444) over
/// Movement/MoveSplineInit.cpp `MoveSplineInit::Launch` (`real_position =
/// move_spline.ComputePosition()`, an empty path → `MoveTo(real_position)`)
#[tokio::test]
async fn a_scripted_facing_stops_a_walking_creature_where_it_stands() {
    use crate::motion::motion_master::MotionMaster;
    use crate::motion::move_spline::{Facing, MoveSpline};
    use crate::motion::spline::{EvaluationMode, Vec3};
    let mut fixture = TestMap::new();
    let walker = fixture.spawn_creature(|_| {});
    let start = Instant::now() - std::time::Duration::from_secs(2);
    let mut mm = MotionMaster::new(start);
    mm.set_spline(
        MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            2.5,
            Facing::Tangent,
            true,
        ),
        start,
    );
    fixture.map().sim.motion_state.masters.insert(walker, mm);

    as_script(&mut fixture, walker, |ctx| ctx.set_facing(1.0));

    assert!(
        !fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&walker)
            .is_some_and(MotionMaster::has_spline),
        "the facing launch replaced the walking spline"
    );
    let at = fixture
        .map()
        .sim
        .map
        .get(walker)
        .map(Entity::position)
        .expect("the walker is on the map");
    assert!(
        (at.x - 5.0).abs() < 0.5,
        "it stops where two seconds at 2.5 yd/s carried it, got {at:?}"
    );
    assert!((at.orientation - 1.0).abs() < 1e-5, "and faces 1.0");
}

/// `EvadeCreatureIfEngaged` sends a creature home only while it has a victim; one standing idle is
/// left alone. upstream: `instance_dire_maul.cpp` `TYPE_KING_GORDOK` — `if (pOgre->GetVictim())
/// pOgre->AI()->EnterEvadeMode();`
#[tokio::test]
async fn a_conditional_evade_only_touches_a_fighting_creature() {
    use crate::motion::motion_master::{GeneratorKind, MotionMaster};
    let mut fixture = TestMap::new();
    let player = fixture.spawn_player(|_| {});
    let ogre = fixture.spawn_creature(|creature| creature.faction = HOSTILE);
    let runs_home = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&ogre)
            .map(MotionMaster::top_kind)
            == Some(GeneratorKind::Home)
    };

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::EvadeCreatureIfEngaged(
            ogre,
        )]);
    assert!(!runs_home(&mut fixture), "an idle ogre is left alone");

    fixture.map().begin_attack(ogre, player, Instant::now());
    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::EvadeCreatureIfEngaged(
            ogre,
        )]);
    assert!(runs_home(&mut fixture), "a fighting ogre goes home");
}

/// `MapEffect::SetCreatureEmoteState` with `0` stops a creature's looping emote — the Grim Guzzler
/// patrons dropping their drinks as the bar riots. upstream: `Unit::HandleEmote(EMOTE_ONESHOT_NONE)`
/// → `HandleEmoteState(0)`.
#[tokio::test]
async fn a_map_effect_clears_a_creatures_emote_state() {
    let mut fixture = TestMap::new();
    let patron = fixture.spawn_creature(|creature| creature.emote_state = Some(1));

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::SetCreatureEmoteState {
            guid: patron,
            emote_state: 0,
        }]);

    let state = match fixture.map().sim.map.get(patron) {
        Some(Entity::Creature(c)) => c.emote_state,
        _ => None,
    };
    assert_eq!(state, Some(0));
}

/// `Respawn` on a living creature does nothing: a Tomb of the Seven dwarf evading home when the
/// gauntlet FAILs is not healed, teleported to its spawn and reset on the spot — it keeps walking
/// home, and its faction comes back when it gets there. Only a corpse stands back up.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::Respawn` (:1948-1960), reached from
/// `instance_blackrock_depths.cpp` `SetData(TYPE_TOMB_OF_SEVEN, FAIL)` (`if (!pDwarf->IsAlive())
/// pDwarf->Respawn();`, :264-271)
#[tokio::test]
async fn a_respawn_leaves_a_living_creature_alone() {
    let mut fixture = TestMap::new();
    let dwarf = fixture.spawn_creature(|creature| {
        creature.faction = FRIENDLY;
        creature.position.x = 40.0;
    });
    let spawn = crate::entities::Position {
        x: 0.0,
        ..fixture
            .map()
            .sim
            .map
            .get(dwarf)
            .map(Entity::position)
            .expect("the dwarf is on the map")
    };
    fixture
        .map()
        .sim
        .spawn_origins
        .insert(dwarf.counter(), spawn);
    if let Some(Entity::Creature(c)) = fixture.map().sim.map.get_mut(dwarf) {
        c.faction = HOSTILE;
        c.health = 40;
    }

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::RespawnCreature(dwarf)]);

    let (x, health, faction) = match fixture.map().sim.map.get(dwarf) {
        Some(Entity::Creature(c)) => (c.position.x, c.health, c.faction),
        _ => (0.0, 0, 0),
    };
    assert!((x - 40.0).abs() < 1e-3, "not snapped back to its spawn");
    assert_eq!(health, 40, "not healed");
    assert_eq!(faction, HOSTILE, "not reset");

    // A corpse does stand back up, at its spawn.
    if let Some(Entity::Creature(c)) = fixture.map().sim.map.get_mut(dwarf) {
        c.health = 0;
    }
    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::RespawnCreature(dwarf)]);
    let (x, health) = match fixture.map().sim.map.get(dwarf) {
        Some(Entity::Creature(c)) => (c.position.x, c.health),
        _ => (40.0, 0),
    };
    assert!(
        x.abs() < 1e-3 && health > 0,
        "the corpse respawns at its spawn"
    );
}

/// A creature's run home makes it an active object until it arrives. A run cut short by a
/// re-aggro, followed by a second evade that does reach home, must leave it inactive again:
/// upstream's second `HomeMovementGenerator` reads the first one's activation as `wasActive` and
/// never clears it, an upstream bug fixed here (`UPSTREAM_BUGS.md` (A run home cut short leaves the
/// creature an active object)).
///
/// upstream: classic/src/game/MotionGenerators/HomeMovementGenerator.cpp `Initialize` (:26-31) /
/// `Finalize` (:106-107)
#[tokio::test]
async fn an_interrupted_run_home_does_not_leave_the_creature_active() {
    let mut fixture = TestMap::new();
    let player = fixture.spawn_player(|_| {});
    let npc = fixture.spawn_creature(|creature| creature.faction = HOSTILE);
    let now = Instant::now();

    // A first evade starts the run home (active) …
    fixture.map().begin_attack(npc, player, now);
    fixture.map().evade_creature_home(npc);
    assert!(fixture.map().sim.active_objects.contains_key(&npc));
    // … the creature re-aggroes before it arrives, then evades again and reaches home.
    fixture.map().begin_attack(npc, player, now);
    fixture.map().evade_creature_home(npc);
    fixture.map().fire_reached_home(npc);

    assert!(
        !fixture.map().sim.active_objects.contains_key(&npc),
        "the creature is left an active object"
    );
}

/// `MapEffect::SummonCreatureAtOocOrDead` summons at its point under
/// `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` with the given out-of-combat clock — the Rookery adds the
/// Father Flame sends. upstream: `SummonCreature(…, TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 300000)`.
#[tokio::test]
async fn a_map_effect_summons_an_ooc_or_dead_despawn_creature() {
    use super::summon_state::TempSpawnType;
    use crate::entities::Position;

    let mut fixture = TestMap::new();
    let at = Position {
        map: 0,
        zone: 0,
        x: 51.1,
        y: -266.0,
        z: 92.9,
        orientation: 0.0,
    };

    fixture
        .map()
        .apply_map_effects(vec![crate::scripts::MapEffect::SummonCreatureAtOocOrDead {
            entry: 10_683,
            position: at,
            despawn_ms: 300_000,
        }]);

    let requests = fixture.map().sim.summons.requested.clone();
    let request = requests
        .iter()
        .find(|r| r.entry == 10_683)
        .expect("the add is summoned");
    assert_eq!(request.spawn.kind, TempSpawnType::TimedOocOrDeadDespawn);
    assert_eq!(request.spawn.lifetime_ms, 300_000);
    assert_eq!((request.position.x, request.position.y), (at.x, at.y));
}
