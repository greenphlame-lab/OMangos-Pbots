//! Content chains that run through several engine systems, driven end to end from the world
//! database's own rows: every link is the engine's production path, seeded with the rows the live
//! world loads. A chain that only works when each link is tested on its own fails here.

use std::sync::Arc;
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::harness::TestMap;
use crate::conditions::ConditionStore;
use crate::dbscripts::{ScriptKind, ScriptStore, Step};
use crate::entities::{Entity, Waypoint};
use crate::spells::{ScriptTarget, SpellStore, SpellTemplate};

/// A `dbscripts_on_*` row: `(delay, command, datalong, buddy_entry, search_radius, data_flags,
/// dataint)`, everything else zero — the columns the rows below carry.
fn row(delay: u32, command: u32, datalong: [u32; 3], buddy: (u32, u32, u32), dataint: i32) -> Step {
    let (buddy_entry, search_radius, data_flags) = buddy;
    Step {
        delay,
        condition_id: 0,
        speed: 0.0,
        command,
        datalong,
        buddy_entry,
        search_radius,
        data_flags,
        dataint: [dataint, 0, 0, 0],
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
    }
}

/// The current `GOState` of `object`, or `None` when it is gone.
fn go_state(fixture: &mut TestMap, object: ObjectGuid) -> Option<u8> {
    match fixture.map().sim.map.get(object) {
        Some(Entity::GameObject(go)) => Some(go.state),
        _ => None,
    }
}

// ── Zul'Farrak: Weegli Blastfuse blows the End Door ─────────────────────────────────────────────

/// Weegli Blastfuse (`creature_template` 7607, `GossipMenuId` 940, `NpcFlags` 1, faction 35).
const NPC_WEEGLI: u32 = 7607;
/// His gossip menu and its one option, "Will you blow up that door now?" (`gossip_menu_option`
/// 940/0: `option_id` 1, `npc_option_npcflag` 1, `action_script_id` 94001, `condition_id` 410).
const GOSSIP_MENU_WEEGLI: u32 = 940;
const GOSSIP_SCRIPT_BLOW_DOOR: u32 = 94_001;
/// `conditions` 410: `CONDITION_LAST_WAYPOINT` (33), value1 10 — "Source of Condition's Last
/// Waypoint == 10".
const CONDITION_AT_THE_DOOR_STOP: u32 = 410;
/// His `creature_movement_template` path 0 node scripts: point 10 pauses him and opens his gossip,
/// point 13 plants and fires the barrel.
const MOVEMENT_SCRIPT_WAIT_AT_DOOR: u32 = 760_710;
const MOVEMENT_SCRIPT_BLOW_DOOR: u32 = 760_713;
/// Create Weegli's Barrel: `SPELL_EFFECT_SUMMON_OBJECT_WILD` (76) of 141612 at
/// `TARGET_LOCATION_CASTER_DEST` (18), range index 2, duration index 21.
const SPELL_CREATE_BARREL: u32 = 10_772;
/// [PH] Weegli's Armed Barrel: `GAMEOBJECT_TYPE_TRAP` (6) whose `data3` trap spell is 11195.
const GO_ARMED_BARREL: u32 = 141_612;
/// Blow Zul'Farrak Door: `SPELL_EFFECT_ACTIVATE_OBJECT` (86), misc value 12
/// (`GameObjectActions::DESTROY`), `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER` (40), range index 13;
/// `spell_script_target` (11195, type 0, 146084).
const SPELL_BLOW_DOOR: u32 = 11_195;
/// The End Door (`gameobject` 2090055: map 209, 1854.526 1142.887 16.085), a `GAMEOBJECT_TYPE_DOOR`.
const GO_END_DOOR: u32 = 146_084;

/// Weegli's path 0, the 16 `creature_movement_template` rows of entry 7607 (point, x, y, z,
/// waittime, scriptid).
const WEEGLI_PATH: [(u32, f32, f32, f32, u32, u32); 16] = [
    (1, 1881.05, 1297.36, 48.419, 1000, 760_701),
    (2, 1881.74, 1295.99, 48.323, 1000, 760_702),
    (3, 1881.0, 1293.34, 47.627, 0, 0),
    (4, 1880.21, 1290.43, 45.97, 0, 0),
    (5, 1880.21, 1290.43, 45.97, 0, 0),
    (6, 1891.08, 1284.61, 43.58, 1000, 760_706),
    (7, 1883.29, 1263.76, 41.576, 2000, 760_707),
    (8, 1889.49, 1271.97, 41.626, 1000, 760_701),
    (9, 1895.36, 1227.6, 9.521, 0, 0),
    (
        10,
        1893.28,
        1206.29,
        8.877,
        1000,
        MOVEMENT_SCRIPT_WAIT_AT_DOOR,
    ),
    (11, 1891.67, 1181.69, 8.877, 0, 760_711),
    (12, 1876.01, 1161.77, 9.653, 0, 0),
    (
        13,
        1857.11,
        1145.69,
        15.4202,
        1000,
        MOVEMENT_SCRIPT_BLOW_DOOR,
    ),
    (14, 1877.11, 1148.82, 10.316, 0, 0),
    (15, 1886.31, 1137.95, 9.352, 0, 0),
    (16, 1869.98, 1092.89, 8.876, 1, 1),
];

/// The scripts of the chain, as `dbscripts_on_gossip` / `dbscripts_on_creature_movement` hold them.
fn zul_farrak_door_scripts() -> ScriptStore {
    ScriptStore::default()
        // dbscripts_on_gossip 94001.
        .with_steps(
            ScriptKind::Gossip,
            GOSSIP_SCRIPT_BLOW_DOOR,
            vec![
                // Say Start Door Bombing.
                row(0, 0, [0, 0, 0], (0, 0, 0), 3785),
                // Remove Gossip Flag.
                row(0, 29, [1, 0, 0], (0, 0, 0), 0),
                // Update Faction to Default.
                row(0, 22, [0, 0, 0], (0, 0, 0), 0),
                // Set Run On.
                row(0, 25, [1, 0, 0], (0, 0, 0), 0),
                // Start WP Movement.
                row(0, 32, [0, 0, 0], (0, 0, 0), 0),
            ],
        )
        // dbscripts_on_creature_movement 760710.
        .with_steps(
            ScriptKind::CreatureMovement,
            MOVEMENT_SCRIPT_WAIT_AT_DOOR,
            vec![
                // Pause Movement.
                row(0, 32, [1, 0, 0], (0, 0, 0), 0),
                // Enable Gossip.
                row(0, 29, [1, 1, 0], (0, 0, 0), 0),
            ],
        )
        // dbscripts_on_creature_movement 760713.
        .with_steps(
            ScriptKind::CreatureMovement,
            MOVEMENT_SCRIPT_BLOW_DOOR,
            vec![
                // Cast Create Weegli's Barrel.
                row(0, 15, [SPELL_CREATE_BARREL, 0, 0], (0, 0, 0), 0),
                // Use Weegli's Barrel: buddy 141612 within 20 yd, as the target.
                row(2_000, 13, [0, 0, 0], (GO_ARMED_BARREL, 20, 1), 0),
                // Despawn Weegli's Barrel.
                row(3_000, 40, [0, 0, 0], (GO_ARMED_BARREL, 20, 1), 0),
            ],
        )
}

/// `GO_STATE_READY` (a closed door) / `GO_STATE_ACTIVE_ALTERNATIVE` (blown open).
const GO_STATE_READY: u8 = 1;
const GO_STATE_ACTIVE_ALTERNATIVE: u8 = 2;
/// `UNIT_NPC_FLAG_GOSSIP`.
const NPC_FLAG_GOSSIP: u32 = 0x1;

/// Zul'Farrak with the chain's spells, scripts, condition and gossip menu as the world loads them,
/// the closed End Door, and Weegli setting off on his path: `(map, door, weegli)`.
fn zul_farrak_door_map() -> (TestMap, ObjectGuid, ObjectGuid) {
    let mut create_barrel = SpellTemplate::test_zeroed();
    create_barrel.id = SPELL_CREATE_BARREL;
    create_barrel.effect = [76, 0, 0];
    create_barrel.implicit_target_a = [18, 0, 0];
    create_barrel.misc_value = [141_612, 0, 0];
    create_barrel.range_index = 2;
    create_barrel.duration_index = 21;
    let mut blow_door = SpellTemplate::test_zeroed();
    blow_door.id = SPELL_BLOW_DOOR;
    blow_door.effect = [86, 0, 0];
    blow_door.implicit_target_a = [40, 0, 0];
    blow_door.misc_value = [12, 0, 0];
    blow_door.range_index = 13;
    blow_door.attributes_ex2 = 4;
    let mut fixture = TestMap::new()
        .with_map_id(209, 1)
        .with_gossip_menu_options([(
            GOSSIP_MENU_WEEGLI,
            vec![crate::npc::GossipOption {
                id: 0,
                text: crate::locales::LocaleText::new("Will you blow up that door now?".to_owned()),
                option_id: crate::npc::option::GOSSIP,
                npc_flag: NPC_FLAG_GOSSIP,
                action_script_id: GOSSIP_SCRIPT_BLOW_DOOR,
                condition_id: CONDITION_AT_THE_DOOR_STOP,
                ..crate::npc::GossipOption::default()
            }],
        )]);
    fixture.map().sim.spell_store = Arc::new(
        SpellStore::from_templates([create_barrel, blow_door]).with_script_targets([(
            SPELL_BLOW_DOOR,
            ScriptTarget {
                kind: 0,
                target_entry: GO_END_DOOR,
                inverse_effect_mask: 0,
            },
        )]),
    );
    fixture.map().sim.script_store = Arc::new(zul_farrak_door_scripts());
    fixture.map().sim.condition_store = Arc::new(ConditionStore::from_rows(&[(
        CONDITION_AT_THE_DOOR_STOP,
        33,
        10,
        0,
        0,
        0,
    )]));
    let door = fixture.spawn_gameobject(|object| {
        object.entry = GO_END_DOOR;
        object.go_type = 0;
        object.state = GO_STATE_READY;
        object.position.x = 1854.526;
        object.position.y = 1142.887;
        object.position.z = 16.085;
    });
    let path: Vec<Waypoint> = WEEGLI_PATH
        .iter()
        .map(|&(point_id, x, y, z, wait_ms, script_id)| Waypoint {
            x,
            y,
            z,
            orientation: None,
            point_id,
            script_id,
            wait_ms,
        })
        .collect();
    let (start_x, start_y, start_z) = (1881.046, 1297.355, 48.419);
    let weegli = fixture.spawn_creature(|creature| {
        creature.entry = NPC_WEEGLI;
        creature.faction = 35;
        creature.npc_flags = NPC_FLAG_GOSSIP;
        creature.gossip_menu_id = GOSSIP_MENU_WEEGLI;
        creature.position.x = start_x;
        creature.position.y = start_y;
        creature.position.z = start_z;
    });
    super::motion_state::start_patrol(fixture.map(), weegli, path, Instant::now());
    (fixture, door, weegli)
}

/// Weegli walks the End Door open: his stop at waypoint 10 offers the gossip, the gossip sends him
/// on to waypoint 13, whose script plants his barrel and springs it, and the barrel's trap spell
/// blows the door (`GameObjectActions::DESTROY`). Every link is the production path, seeded with
/// the live rows; only the barrel's off-task template load is stood in for.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::OnGossipSelect` (`ScriptsStart`) →
/// classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_WAYPOINTS` (32) /
/// `SCRIPT_COMMAND_CAST_SPELL` (15) / `SCRIPT_COMMAND_ACTIVATE_OBJECT` (13) →
/// classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`) →
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectActivateObject` (`DESTROY`)
#[tokio::test]
async fn weeglis_barrel_blows_the_zul_farrak_end_door() {
    // Arrange
    let (mut fixture, door, weegli) = zul_farrak_door_map();
    let now = Instant::now();

    let at_stop = WEEGLI_PATH[9];
    let player = fixture.spawn_player(|player| {
        player.position.x = at_stop.1 + 2.0;
        player.position.y = at_stop.2;
        player.position.z = at_stop.3;
    });
    let offered = |fixture: &mut TestMap| {
        super::gossip_state::close_gossip(fixture.map(), player);
        super::gossip_state::gossip_hello(fixture.map(), player, weegli);
        fixture
            .map()
            .sim
            .gossip
            .menus
            .get(&player)
            .map_or(0, |menu| menu.options.len())
    };

    // Act / Assert — before his stop by the door the option is hidden.
    place(&mut fixture, weegli, at_stop.1, at_stop.2, at_stop.3);
    assert_eq!(
        offered(&mut fixture),
        0,
        "condition 410 fails off waypoint 10"
    );

    // Act / Assert — he stops at waypoint 10: paused, and now offering the option.
    super::motion_state::fire_patrol_arrival(fixture.map(), weegli, 9, now);
    fixture.map().tick_dbscripts(now);
    assert!(fixture.map().sim.escort.paused.contains(&weegli));
    assert_eq!(
        offered(&mut fixture),
        1,
        "condition 410 holds at waypoint 10"
    );

    // Act / Assert — the option sends him on.
    super::gossip_state::gossip_select(fixture.map(), player, weegli, 0);
    fixture.map().tick_dbscripts(now);
    assert!(
        !fixture.map().sim.escort.paused.contains(&weegli),
        "94001's WAYPOINTS resumes his walk"
    );

    // Act — he reaches waypoint 13 and plants the barrel.
    let at_door = WEEGLI_PATH[12];
    place(&mut fixture, weegli, at_door.1, at_door.2, at_door.3);
    let before = fixture.map().sim.next_summon_counter;
    super::motion_state::fire_patrol_arrival(fixture.map(), weegli, 12, now);
    fixture.map().tick_dbscripts(now);
    assert_ne!(
        fixture.map().sim.next_summon_counter,
        before,
        "Create Weegli's Barrel summons the barrel"
    );
    // The barrel's template loads off-task; it lands where the summon put it, at Weegli's feet.
    let barrel = fixture.summon_gameobject(|object| {
        object.entry = GO_ARMED_BARREL;
        object.go_type = 6;
        object.faction = 0;
        object.data[3] = SPELL_BLOW_DOOR;
        object.position.x = at_door.1;
        object.position.y = at_door.2;
        object.position.z = at_door.3;
    });
    assert_eq!(go_state(&mut fixture, door), Some(GO_STATE_READY));

    // Act — two seconds on he springs it.
    fixture
        .map()
        .tick_dbscripts(now + Duration::from_millis(2_000));

    // Assert — the door is blown open, and the barrel goes a second later.
    assert_eq!(
        go_state(&mut fixture, door),
        Some(GO_STATE_ACTIVE_ALTERNATIVE),
        "Blow Zul'Farrak Door destroys the End Door"
    );
    fixture
        .map()
        .tick_dbscripts(now + Duration::from_millis(3_000));
    let barrel_leaving = go_state(&mut fixture, barrel).is_none()
        || fixture
            .map()
            .sim
            .respawn
            .pending_go_despawns
            .iter()
            .any(|&(_, object)| object == barrel);
    assert!(barrel_leaving, "the spent barrel is despawned");
}

/// Puts `who` at `(x, y, z)` — standing in for the spline that walked it there.
fn place(fixture: &mut TestMap, who: ObjectGuid, x: f32, y: f32, z: f32) {
    if let Some(entity) = fixture.map().sim.map.get(who) {
        let mut at = entity.position();
        at.x = x;
        at.y = y;
        at.z = z;
        fixture.map().sim.map.update_position(who, at);
    }
}

// ── Scourge Invasion: a dying minion zaps its Necrotic Shard ───────────────────────────────────

/// Skeletal Shocktrooper (`creature_template` 16299, faction 1630), one of the six minions whose
/// `creature_ai_scripts` row zaps the shard on death.
const NPC_SKELETAL_SHOCKTROOPER: u32 = 16_299;
/// The Necrotic Shard (`creature_template` 16136, faction 1630).
const NPC_NECROTIC_SHARD: u32 = 16_136;
/// The minions' and the shard's shared faction template.
const FACTION_SCOURGE_INVADERS: u32 = 1630;
/// Zap Crystal: `SPELL_EFFECT_SCHOOL_DAMAGE` (2), base points 14 + 1d1, aimed at
/// `TARGET_UNIT_SCRIPT_NEAR_CASTER` (38) — `spell_script_target` (28032, type 1, 16136) — range
/// index 6, `Attributes` 0x20000000 (`SPELL_ATTR_CASTABLE_WHILE_DEAD`).
const SPELL_ZAP_CRYSTAL: u32 = 28_032;

/// A Scourge minion's death zaps the nearest Necrotic Shard for 15: the `creature_ai_scripts` row
/// 1629901 (`EVENT_T_DEATH`, `ACTION_T_CAST` 28032, `TARGET_T_NONE`, `CAST_TRIGGERED`) has the
/// DEAD minion cast Zap Crystal, which resolves its target through `spell_script_target` and
/// lands on the shard. Each link is the production path, seeded with the live rows. A dead
/// creature is never refused its cast — upstream's `SPELL_FAILED_CASTER_DEAD` gate is for player
/// casters only — so the attribute rides along unread, as it does upstream.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `JustDied` (`EVENT_T_DEATH`) →
/// `ACTION_T_CAST` → classic/src/game/Spells/Spell.cpp `TARGET_UNIT_SCRIPT_NEAR_CASTER` +
/// `Spell::CheckCast` (:4694, the player-only dead-caster gate) → `Spell::EffectSchoolDMG`
#[tokio::test]
async fn a_dying_minion_zaps_its_necrotic_shard() {
    /// `TARGET_T_NONE` / `CAST_TRIGGERED`. upstream: CreatureEventAI.h, UnitAI.h.
    const TARGET_T_NONE: i32 = 15;
    const CAST_TRIGGERED: i32 = 0x02;
    /// `SpellRange.dbc` row 6 ("Vision", 100 yd).
    const RANGE_VISION: u32 = 6;
    const SHARD_HEALTH: u32 = 1_000;

    // Arrange — Zap Crystal, its script target and the minion's death row as the world loads them.
    let mut zap = SpellTemplate::test_zeroed();
    zap.id = SPELL_ZAP_CRYSTAL;
    zap.effect = [2, 0, 0];
    zap.implicit_target_a = [38, 0, 0];
    zap.base_points = [14, 0, 0];
    zap.base_dice = [1, 0, 0];
    zap.die_sides = [1, 0, 0];
    zap.range_index = RANGE_VISION;
    zap.attributes = 0x2000_0000;
    zap.attributes_ex3 |= crate::spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_spell_range(RANGE_VISION, 0.0, 100.0);
    });
    fixture.map().sim.spell_store =
        Arc::new(SpellStore::from_templates([zap]).with_script_targets([(
            SPELL_ZAP_CRYSTAL,
            ScriptTarget {
                kind: 1,
                target_entry: NPC_NECROTIC_SHARD,
                inverse_effect_mask: 0,
            },
        )]));
    let death_row = crate::ai::AiEvent {
        event_type: crate::ai::event::DEATH,
        inverse_phase_mask: 0,
        chance: 100,
        flags: 0,
        params: [0; 6],
        actions: [
            crate::ai::AiAction {
                kind: crate::ai::action::CAST,
                params: [
                    i32::try_from(SPELL_ZAP_CRYSTAL).unwrap_or(0),
                    TARGET_T_NONE,
                    CAST_TRIGGERED,
                ],
            },
            crate::ai::AiAction::default(),
            crate::ai::AiAction::default(),
        ],
    };
    fixture.map().sim.ai_store = Arc::new(crate::ai::AiStore::for_test(
        NPC_SKELETAL_SHOCKTROOPER,
        vec![death_row],
    ));
    let shard = fixture.spawn_creature(|creature| {
        creature.entry = NPC_NECROTIC_SHARD;
        creature.faction = FACTION_SCOURGE_INVADERS;
        creature.max_health = SHARD_HEALTH;
        creature.health = SHARD_HEALTH;
        creature.position.x = 20.0;
    });
    let minion = fixture.spawn_creature(|creature| {
        creature.entry = NPC_SKELETAL_SHOCKTROOPER;
        creature.faction = FACTION_SCOURGE_INVADERS;
        creature.max_health = 100;
        creature.health = 100;
    });
    let events = fixture
        .map()
        .sim
        .ai_store
        .events(NPC_SKELETAL_SHOCKTROOPER)
        .to_vec();
    let state = crate::ai::AiState::new(&events, Instant::now().into_std(), &mut rand::rng());
    fixture.map().sim.ai.insert(minion, state);
    let player = fixture.spawn_player(|player| player.position.x = 2.0);

    // Act — the raid kills the minion.
    if let Some(Entity::Creature(victim)) = fixture.map().sim.map.get_mut(minion) {
        victim.health = 0;
    }
    fixture.map().kill_creature(minion, player, Instant::now());

    // Assert — the dead minion's Zap Crystal took 15 off the shard.
    let shard_health = match fixture.map().sim.map.get(shard) {
        Some(Entity::Creature(creature)) => creature.health,
        _ => 0,
    };
    assert_eq!(
        shard_health,
        SHARD_HEALTH - 15,
        "Zap Crystal (14 + 1d1) lands on the shard from the minion's death"
    );
}
