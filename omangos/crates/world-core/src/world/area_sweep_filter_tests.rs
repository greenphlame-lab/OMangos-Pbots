//! What an area enumerator's grid sweep admits before `Spell::CheckTarget` sees the list: the
//! notifier's own skips (`IsTaxiFlying` for every sweep, `IsAOEImmune` for an
//! `SPELL_TARGETS_AOE_ATTACKABLE` one), the script enumerators' `SPELL_TARGETS_ALL` fill narrowed by
//! `Spell::CheckSpellScriptTargets`, and the line-of-sight exemptions of `IsIgnoreLosSpellEffect`.
//!
//! upstream: classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`,
//! classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2317-2341, :2484-2510),
//! `Spell::CheckSpellScriptTargets` (:2923-2979) and `Spell::CheckTarget` (:6936-7076),
//! classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpell` (:1400-1414)

use tokio::time::Instant;

use shared::ObjectGuid;

use super::harness::TestMap;
use super::taxi_state::TaxiFlight;
use crate::entities;
use crate::spells;

/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_SRC_LOC`.
const SCRIPT_AOE_AT_SRC: u32 = 7;
/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC`.
const SCRIPT_AOE_AT_DEST: u32 = 8;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
const ENEMY_AOE_AT_SRC: u32 = 15;
/// `TARGET_LOCATION_CASTER_DEST`.
const LOCATION_CASTER_DEST: u32 = 18;
/// `TARGET_ENUM_UNITS_ENEMY_IN_CONE_24`.
const ENEMY_IN_CONE: u32 = 24;
/// `TARGET_ENUM_UNITS_SCRIPT_IN_CONE_60`.
const SCRIPT_IN_CONE: u32 = 60;
/// `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`. upstream: SpellDefines.h (:104).
const SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT: u32 = 0x0000_0004;
/// A `SpellRadius.dbc` row seeded at 20 yards.
const RADIUS_INDEX: u32 = 13;
/// The test spell's id.
const SPELL: u32 = 90_001;
/// A creature entry the script-target rows name.
const SCRIPTED_ENTRY: u32 = 4_242;
/// A wall across the x = 5 plane, floor to well above any eye.
const WALL: [[(f32, f32, f32); 3]; 2] = [
    [(5.0, -10.0, -10.0), (5.0, 10.0, -10.0), (5.0, 10.0, 50.0)],
    [(5.0, -10.0, -10.0), (5.0, 10.0, 50.0), (5.0, -10.0, 50.0)],
];

/// A one-slot spell of `effect` on `(a, b)` with the 20-yard radius.
fn area_spell(effect: i32, a: u32, b: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SPELL;
    spell.effect = [effect, 0, 0];
    spell.implicit_target_a = [a, 0, 0];
    spell.implicit_target_b = [b, 0, 0];
    spell.radius_index = [RADIUS_INDEX, 0, 0];
    spell
}

/// A fixture holding `spell` (with `rows` as its `spell_script_target` rows), its radius, a 90-degree
/// cone, and the wall.
fn fixture(spell: &spells::SpellTemplate, rows: &[spells::ScriptTarget]) -> TestMap {
    let mut fixture = TestMap::new()
        .with_los_occluders(&WALL)
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_INDEX, 20.0));
    let mut store = spells::SpellStore::from_templates([spell.clone()])
        .with_script_targets(rows.iter().map(|row| (spell.id, *row)));
    store.insert_cone_degrees(spell.id, 90);
    fixture.map().sim.spell_store = std::sync::Arc::new(store);
    fixture
}

/// A creature at `(x, y)` with `health`, zero combat reach so distances are exact.
fn creature_at(x: f32, y: f32, health: u32) -> impl FnOnce(&mut entities::Creature) {
    move |creature: &mut entities::Creature| {
        creature.health = health;
        creature.max_health = 500;
        creature.position.x = x;
        creature.position.y = y;
        creature.combat_reach = 0.0;
    }
}

/// A player caster at the origin facing +x.
fn player_caster(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.position.x = 0.0;
        player.position.y = 0.0;
        player.position.orientation = 0.0;
    })
}

/// A creature caster at the origin facing +x.
fn creature_caster(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.health = 500;
        creature.max_health = 500;
        creature.position.orientation = 0.0;
        creature.combat_reach = 0.0;
    })
}

/// A spell carrying `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT` reaches a unit behind a wall with its
/// grid sweep: `IsIgnoreLosSpellEffect` closes on `IsIgnoreLosSpell`, which returns the attribute
/// after its three by-id cases. Without the attribute the same unit is sheltered.
///
/// upstream: classic/src/game/Spells/SpellMgr.h `IsIgnoreLosSpell` (:1400-1414) +
/// `IsIgnoreLosSpellEffect` (:1421-1437)
#[tokio::test]
async fn a_line_of_sight_ignoring_spell_sweeps_behind_a_wall() {
    let sighted = area_spell(EFFECT_SCHOOL_DAMAGE, ENEMY_IN_CONE, 0);
    let mut ignoring = sighted.clone();
    ignoring.attributes_ex2 |= SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT;
    for (spell, reaches) in [(sighted, false), (ignoring, true)] {
        let mut fixture = fixture(&spell, &[]);
        let caster = player_caster(&mut fixture);
        let behind = fixture.spawn_creature(creature_at(10.0, 0.0, 500));
        let hit = fixture
            .map()
            .spell_area_targets_at(caster, &spell, caster, 0)
            .expect("the cone enumerator sweeps");
        assert_eq!(
            hit.contains(&behind),
            reaches,
            "attributes_ex2 {:#x}: the unit behind the wall",
            spell.attributes_ex2
        );
    }
}

/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_SRC_LOC` with no `spell_script_target` rows fills the real
/// target list with `SPELL_TARGETS_ALL`: every unit in the radius — the caster himself, a player, a
/// corpse and a unit behind a wall — since the mode is `TARGET_SCRIPT` and `CheckTarget` spares it
/// the line-of-sight and dead-target tests. A unit outside the radius is still left out.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2317-2329, "fill real
/// target list if no spell script target defined") + `Spell::CheckTarget` (:6952, `scriptTarget`)
#[tokio::test]
async fn a_script_aoe_without_rows_sweeps_every_unit_in_its_radius() {
    let spell = area_spell(EFFECT_DUMMY, SCRIPT_AOE_AT_SRC, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = creature_caster(&mut fixture);
    let player = fixture.spawn_player(|player| {
        player.position.x = -4.0;
        player.position.y = 0.0;
    });
    let corpse = fixture.spawn_creature(creature_at(0.0, 4.0, 0));
    let behind = fixture.spawn_creature(creature_at(10.0, 0.0, 500));
    let far = fixture.spawn_creature(creature_at(-30.0, 0.0, 500));

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("a script sweep with no rows still sweeps");
    for (unit, what) in [
        (caster, "the caster"),
        (player, "a player"),
        (corpse, "a corpse"),
        (behind, "a unit behind the wall"),
    ] {
        assert!(
            hit.contains(&unit),
            "{what} is in the SPELL_TARGETS_ALL fill"
        );
    }
    assert!(!hit.contains(&far), "a unit outside the radius is not");
}

/// With rows, the script sweep keeps what `CheckSpellScriptTargets` admits — and nothing more: a
/// creature named by spawn guid (`SPELL_TARGET_TYPE_CREATURE_GUID`) is kept dead or alive, a living
/// one behind a wall is kept (no line-of-sight test for a script mode), the caster is kept when his
/// own entry is named, and a player never (only `TYPEID_UNIT` is matched).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckSpellScriptTargets` (:2923-2979)
#[tokio::test]
async fn a_script_aoe_keeps_what_its_rows_name_dead_or_sighted_or_not() {
    let spell = area_spell(EFFECT_DUMMY, SCRIPT_AOE_AT_SRC, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = fixture.spawn_creature(|creature| {
        creature.entry = SCRIPTED_ENTRY;
        creature.health = 500;
        creature.max_health = 500;
        creature.combat_reach = 0.0;
    });
    let behind = fixture.spawn_creature(|creature| {
        creature_at(10.0, 0.0, 500)(creature);
        creature.entry = SCRIPTED_ENTRY;
    });
    let player = fixture.spawn_player(|player| player.position.x = -4.0);
    let by_guid = fixture.spawn_creature(creature_at(0.0, 4.0, 0));
    let rows = [
        spells::ScriptTarget {
            kind: 1,
            target_entry: SCRIPTED_ENTRY,
            inverse_effect_mask: 0,
        },
        spells::ScriptTarget {
            kind: 3,
            target_entry: by_guid.counter(),
            inverse_effect_mask: 0,
        },
    ];
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([spell.clone()])
            .with_script_targets(rows.map(|row| (SPELL, row))),
    );
    let unnamed = fixture.spawn_creature(creature_at(0.0, -4.0, 500));

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("a script sweep");
    assert!(hit.contains(&caster), "the caster's own entry is named");
    assert!(
        hit.contains(&behind),
        "no line-of-sight test for a script mode"
    );
    assert!(hit.contains(&by_guid), "a guid row takes its creature dead");
    assert!(!hit.contains(&player), "only creatures match a row");
    assert!(
        !hit.contains(&unnamed),
        "an unnamed creature is filtered out"
    );
}

/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC` sweeps around the cast's destination, never falling
/// back on the explicit unit target: the unit at the ground point is gathered, the explicit target
/// standing beside the caster is not.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2331-2341, `PUSH_DEST_CENTER`,
/// `SPELL_TARGETS_ALL`)
#[tokio::test]
async fn a_script_aoe_at_dest_sweeps_the_ground_point() {
    let spell = area_spell(
        EFFECT_SCHOOL_DAMAGE,
        LOCATION_CASTER_DEST,
        SCRIPT_AOE_AT_DEST,
    );
    let mut fixture = fixture(&spell, &[]);
    let caster = creature_caster(&mut fixture);
    let explicit = fixture.spawn_creature(creature_at(-2.0, 0.0, 500));
    let at_dest = fixture.spawn_creature(creature_at(-60.0, 0.0, 500));
    fixture
        .map()
        .sim
        .cast
        .dests
        .insert(caster, (-60.0, 0.0, 0.0));

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, explicit, 0)
        .expect("mode 8 is an area enumerator");
    assert!(hit.contains(&at_dest), "the unit at the ground point");
    assert!(!hit.contains(&explicit), "the sweep is centred on the dest");
}

/// The `PUSH_SRC_CENTER` spheres (`…_SCRIPT_AOE_AT_SRC_LOC` 7, `…_ENEMY_AOE_AT_SRC_LOC` 15,
/// `…_FRIEND_AOE_AT_SRC_LOC` 30) stay on the cast's source — the casting object, which
/// `TARGET_LOCATION_CASTER_SRC` sets — whatever destination the cast also carries: the unit beside
/// the caster is gathered, the unit at the ground point is not.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer` (`PUSH_SRC_CENTER`
/// reads `m_targets.getSource`, never `getDestination`), classic/src/game/Spells/Spell.cpp
/// `Spell::SetTargetMap` (`TARGET_LOCATION_CASTER_SRC`, :2407-2413)
#[tokio::test]
async fn a_source_sphere_stays_on_the_caster_when_the_cast_carries_a_dest() {
    /// `TARGET_LOCATION_CASTER_SRC`.
    const LOCATION_CASTER_SRC: u32 = 22;
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
    const FRIEND_AOE_AT_SRC: u32 = 30;
    for (mode, effect) in [
        (SCRIPT_AOE_AT_SRC, EFFECT_DUMMY),
        (ENEMY_AOE_AT_SRC, EFFECT_SCHOOL_DAMAGE),
        (FRIEND_AOE_AT_SRC, EFFECT_DUMMY),
    ] {
        /// The players' shared faction template.
        const PLAYER_TEMPLATE: u32 = 1;
        let spell = area_spell(effect, LOCATION_CASTER_SRC, mode);
        let mut fixture = fixture(&spell, &[]).with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
            dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
        });
        // A player sweeps for the hostile and friendly modes: the faction-14 creatures are his
        // enemies, his fellow players his friends.
        let caster = if mode == SCRIPT_AOE_AT_SRC {
            creature_caster(&mut fixture)
        } else {
            fixture.spawn_player(|player| player.race = 1)
        };
        let (beside, at_dest) = if mode == FRIEND_AOE_AT_SRC {
            let friend = |x: f32| {
                move |player: &mut entities::Player| {
                    player.race = 1;
                    player.position.x = x;
                    player.position.y = 0.0;
                }
            };
            (
                fixture.spawn_player(friend(-2.0)),
                fixture.spawn_player(friend(-60.0)),
            )
        } else if mode == SCRIPT_AOE_AT_SRC {
            (
                fixture.spawn_creature(creature_at(-2.0, 0.0, 500)),
                fixture.spawn_creature(creature_at(-60.0, 0.0, 500)),
            )
        } else {
            let hostile = |x: f32| {
                move |creature: &mut entities::Creature| {
                    creature_at(x, 0.0, 500)(creature);
                    creature.faction = 14;
                }
            };
            (
                fixture.spawn_creature(hostile(-2.0)),
                fixture.spawn_creature(hostile(-60.0)),
            )
        };
        fixture
            .map()
            .sim
            .cast
            .dests
            .insert(caster, (-60.0, 0.0, 0.0));

        let hit = fixture
            .map()
            .spell_area_targets_at(caster, &spell, caster, 0)
            .expect("a source sphere is an area enumerator");
        assert!(
            hit.contains(&beside),
            "mode {mode}: the unit beside the caster"
        );
        assert!(
            !hit.contains(&at_dest),
            "mode {mode}: the sweep stays off the ground point"
        );
    }
}

/// `TARGET_ENUM_UNITS_SCRIPT_IN_CONE_60` is a `TARGET_SCRIPT` row too: with no rows its cone keeps
/// a corpse and a unit behind a wall.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2484-2510) +
/// `Spell::CheckTarget` (:6952)
#[tokio::test]
async fn a_script_cone_keeps_corpses_and_units_out_of_sight() {
    let spell = area_spell(EFFECT_DUMMY, SCRIPT_IN_CONE, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = creature_caster(&mut fixture);
    let corpse = fixture.spawn_creature(creature_at(3.0, 0.0, 0));
    let behind = fixture.spawn_creature(creature_at(10.0, 0.0, 500));

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("the script cone sweeps");
    assert!(hit.contains(&corpse), "a corpse in the cone");
    assert!(hit.contains(&behind), "a unit behind the wall");
}

/// The notifier skips an AoE-immune unit (a totem) for a `SPELL_TARGETS_AOE_ATTACKABLE` sweep:
/// Arcane Explosion passes the enemy's totem by while it strikes the creature beside it.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`
/// (`case SPELL_TARGETS_AOE_ATTACKABLE: if (IsAOEImmune()) continue;`) over
/// classic/src/game/Entities/Totem.cpp `Totem::Totem` (`SetAOEImmune(true)`)
#[tokio::test]
async fn a_hostile_sweep_passes_an_aoe_immune_totem_by() {
    let spell = area_spell(EFFECT_SCHOOL_DAMAGE, ENEMY_AOE_AT_SRC, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = player_caster(&mut fixture);
    let shaman = fixture.spawn_creature(creature_at(-30.0, 0.0, 500));
    let totem = fixture.spawn_creature(creature_at(-3.0, 0.0, 500));
    let beside = fixture.spawn_creature(creature_at(-3.0, 2.0, 500));
    fixture.map().sim.totem_owner.insert(totem, shaman);

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("a hostile sweep");
    assert!(
        hit.contains(&beside),
        "the creature beside the totem is struck"
    );
    assert!(!hit.contains(&totem), "the totem is AoE immune");
}

/// The notifier skips a taxi-flying unit for every sweep — here a `SPELL_TARGETS_ALL` script one
/// that would otherwise take any unit.
///
/// upstream: classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`
/// (`if (!IsInMap(i_originalCaster) || IsTaxiFlying()) continue;`)
#[tokio::test]
async fn a_sweep_passes_a_taxi_flying_unit_by() {
    let spell = area_spell(EFFECT_DUMMY, SCRIPT_AOE_AT_SRC, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = creature_caster(&mut fixture);
    let grounded = fixture.spawn_player(|player| player.position.x = -4.0);
    let flying = fixture.spawn_player(|player| player.position.x = -5.0);
    fixture.map().sim.transport.taxi_flights.insert(
        flying,
        TaxiFlight {
            routes: Vec::new(),
            spline: Vec::new(),
            arrivals: Vec::new(),
            location_index: 0,
            launched: Instant::now(),
        },
    );

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("a script sweep");
    assert!(hit.contains(&grounded), "the grounded player is swept");
    assert!(!hit.contains(&flying), "the flying one is not");
}

/// The target cap runs on the list `Spell::CheckTarget` left, never on the raw sweep: Poison Bolt
/// Volley's `SCHEME_CLOSEST` cap of one, swept over a dead ally nearer than a living one, keeps the
/// living ally — the corpse, struck off by `CheckTarget`, never held the one place.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillUnitTargets` (:749-757, `CheckTarget`
/// then `FilterTargetMap`)
#[tokio::test]
async fn the_target_cap_counts_only_the_units_check_target_kept() {
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`.
    const FRIEND_AOE_AT_SRC: u32 = 30;
    /// Poison Bolt Volley: one of upstream's two `SCHEME_CLOSEST` spells.
    const POISON_BOLT_VOLLEY: u32 = 26_052;
    /// The players' shared faction template.
    const PLAYER_TEMPLATE: u32 = 1;
    let mut spell = area_spell(EFFECT_DUMMY, FRIEND_AOE_AT_SRC, 0);
    spell.id = POISON_BOLT_VOLLEY;
    spell.max_affected_targets = 1;
    // The caster himself is the nearest unit of all, so the exclude-caster flag keeps him off.
    spell.attributes_ex |= spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    let mut fixture = TestMap::new().with_spells([spell.clone()]).with_dbc(|dbc| {
        dbc.push_spell_radius(RADIUS_INDEX, 20.0);
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
    });
    let caster = fixture.spawn_player(|player| player.race = 1);
    let corpse = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 2.0;
        player.health = 0;
    });
    let living = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = 6.0;
    });

    let listed = super::unit_target_lists::fill_unit_target_lists(
        fixture.map(),
        caster,
        &spell,
        &super::unit_target_lists::ListInputs {
            target: caster,
            script_unit: caster,
            magnet: None,
            triggered: false,
        },
    )
    .units;
    assert!(
        !listed.contains(&corpse),
        "CheckTarget strikes the corpse off"
    );
    assert_eq!(
        listed,
        vec![living],
        "the cap's one place goes to the living ally"
    );
}

/// A script sweep with two string-id rows takes the creatures carrying EITHER tag. Upstream's
/// `CheckSpellScriptTargets` gives a string-id row no identity test, so its first string-id row
/// decides every creature and the second row's tag is never reached; the port matches each row by
/// its own tag. See `UPSTREAM_BUGS.md` (A second string-id script target is never reached).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckSpellScriptTargets` (:2944-2976)
#[tokio::test]
async fn a_script_sweep_takes_the_creatures_of_every_string_id_row() {
    /// Two string ids the rows name.
    const FIRST_TAG: u32 = 5_001;
    const SECOND_TAG: u32 = 5_002;
    let spell = area_spell(EFFECT_DUMMY, SCRIPT_AOE_AT_SRC, 0);
    let row = |tag| spells::ScriptTarget {
        kind: 5,
        target_entry: tag,
        inverse_effect_mask: 0,
    };
    let mut fixture = fixture(&spell, &[row(FIRST_TAG), row(SECOND_TAG)]);
    let caster = creature_caster(&mut fixture);
    let first = fixture.spawn_creature(|creature| {
        creature_at(-3.0, 0.0, 500)(creature);
        creature.spawn_string_id = FIRST_TAG;
    });
    let second = fixture.spawn_creature(|creature| {
        creature_at(-4.0, 0.0, 500)(creature);
        creature.spawn_string_id = SECOND_TAG;
    });

    let hit = fixture
        .map()
        .spell_area_targets_at(caster, &spell, caster, 0)
        .expect("a script sweep");
    assert!(hit.contains(&first), "the first row's creature");
    assert!(hit.contains(&second), "the second row's creature");
    assert!(!hit.contains(&caster), "the untagged caster is not named");
}

/// The units the cast's lists hold for `spell` cast by `caster` with no unit of its own (the cast's
/// unit is the caster himself, as a self-cast leaves it).
fn landed_without_a_unit(
    fixture: &mut TestMap,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
) -> Vec<ObjectGuid> {
    super::unit_target_lists::fill_unit_target_lists(
        fixture.map(),
        caster,
        spell,
        &super::unit_target_lists::ListInputs {
            target: caster,
            script_unit: caster,
            magnet: None,
            triggered: false,
        },
    )
    .units
}

/// `TARGET_UNIT_ENEMY_NEAR_CASTER` (Wandering Plague) never lands on the cast's own unit: its arm
/// clears the target mask and sweeps a sphere of the effect's radius around the casting object
/// with `SPELL_TARGETS_CHAIN_ATTACKABLE` — every attackable unit but a chain-immune one (a critter)
/// — and, being a chain row, leaves the line of sight to `FilterTargetMap`'s walk, so a unit behind
/// a wall is kept. Cast with no unit, the enemies around the caster take the effect and the caster
/// does not.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2162-2198) over
/// classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer::Visit`
/// (`SPELL_TARGETS_CHAIN_ATTACKABLE`: `IsChainImmune`) and `Spell::CheckTarget` (`TARGET_LOS_CASTER`
/// skips a `TARGET_ENUMERATOR_CHAIN` row)
#[tokio::test]
async fn an_enemy_near_caster_side_sweeps_the_enemies_around_the_caster() {
    /// `TARGET_UNIT_ENEMY_NEAR_CASTER`.
    const ENEMY_NEAR_CASTER: u32 = 2;
    let spell = area_spell(EFFECT_DUMMY, ENEMY_NEAR_CASTER, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = player_caster(&mut fixture);
    let near = fixture.spawn_creature(creature_at(-3.0, 0.0, 500));
    let beside = fixture.spawn_creature(creature_at(-3.0, 4.0, 500));
    let behind = fixture.spawn_creature(creature_at(10.0, 0.0, 500));
    let far = fixture.spawn_creature(creature_at(-30.0, 0.0, 500));
    let critter = fixture.spawn_creature(|creature| {
        creature_at(-4.0, -2.0, 500)(creature);
        creature.creature_type = 8;
    });

    let landed = landed_without_a_unit(&mut fixture, caster, &spell);
    for (unit, what) in [
        (near, "the enemy beside the caster"),
        (beside, "a second enemy in the radius"),
        (
            behind,
            "an enemy behind the wall (a chain row is not sighted here)",
        ),
    ] {
        assert!(landed.contains(&unit), "{what} takes the effect");
    }
    for (unit, what) in [
        (caster, "the caster"),
        (far, "an enemy outside the radius"),
        (critter, "a chain-immune critter"),
    ] {
        assert!(!landed.contains(&unit), "{what} does not");
    }
}

/// `TARGET_UNIT_FRIEND_NEAR_CASTER` sweeps `SPELL_TARGETS_ASSISTABLE` around the caster, which
/// takes the caster himself and his allies but no enemy; `TARGET_UNIT_NEAR_CASTER` sweeps
/// `SPELL_TARGETS_ALL`, narrowed by the spell's `spell_script_target` rows when it has any — as
/// all three arms are.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2162-2198,
/// `CheckSpellScriptTargets` when the spell has rows)
#[tokio::test]
async fn the_friend_and_neutral_near_caster_sides_sweep_around_the_caster() {
    /// `TARGET_UNIT_FRIEND_NEAR_CASTER`.
    const FRIEND_NEAR_CASTER: u32 = 3;
    /// `TARGET_UNIT_NEAR_CASTER`.
    const NEAR_CASTER: u32 = 4;
    /// The players' shared faction template.
    const PLAYER_TEMPLATE: u32 = 1;
    let friendly = area_spell(EFFECT_DUMMY, FRIEND_NEAR_CASTER, 0);
    let mut players = TestMap::new()
        .with_spells([friendly.clone()])
        .with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_INDEX, 20.0);
            dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
            dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
        });
    let caster = players.spawn_player(|player| player.race = 1);
    let ally = players.spawn_player(|player| {
        player.race = 1;
        player.position.x = 4.0;
    });
    let enemy = players.spawn_creature(creature_at(-3.0, 0.0, 500));
    let landed = landed_without_a_unit(&mut players, caster, &friendly);
    assert!(landed.contains(&caster), "the caster assists himself");
    assert!(landed.contains(&ally), "the ally beside him");
    assert!(!landed.contains(&enemy), "an enemy is no friend");

    let neutral = area_spell(EFFECT_DUMMY, NEAR_CASTER, 0);
    let row = spells::ScriptTarget {
        kind: 1,
        target_entry: SCRIPTED_ENTRY,
        inverse_effect_mask: 0,
    };
    let mut scripted = fixture(&neutral, &[row]);
    let caster = creature_caster(&mut scripted);
    let named = scripted.spawn_creature(|creature| {
        creature_at(-3.0, 0.0, 500)(creature);
        creature.entry = SCRIPTED_ENTRY;
    });
    let unnamed = scripted.spawn_creature(creature_at(3.0, 3.0, 500));
    let landed = landed_without_a_unit(&mut scripted, caster, &neutral);
    assert_eq!(
        landed,
        vec![named],
        "the rows narrow the SPELL_TARGETS_ALL sweep to the creature they name"
    );
    assert!(
        !landed.contains(&unnamed),
        "the unnamed creature is passed by"
    );
}

/// A `TARGET_UNIT_ENEMY` chain (Chain Lightning, Multi-Shot) fills its jumps with
/// `SPELL_TARGETS_CHAIN_ATTACKABLE`, whose notifier passes a chain-immune unit by: a critter beside
/// the primary target is never a link, and the chain jumps on to the enemy beyond it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2280,
/// `FillAreaTargets(…, SPELL_TARGETS_CHAIN_ATTACKABLE)`) over classic/src/game/Spells/Spell.h
/// `SpellNotifierCreatureAndPlayer::Visit` (`IsChainImmune`), classic/src/game/Entities/Creature.cpp
/// `Creature::UpdateEntry` (`if (IsCritter()) SetChainImmune(true)`)
#[tokio::test]
async fn a_hostile_chain_never_jumps_to_a_chain_immune_critter() {
    let spell = area_spell(EFFECT_DUMMY, 6, 0);
    let mut fixture = fixture(&spell, &[]);
    let caster = player_caster(&mut fixture);
    let primary = fixture.spawn_creature(creature_at(-3.0, 0.0, 500));
    let critter = fixture.spawn_creature(|creature| {
        creature_at(-4.0, -1.0, 500)(creature);
        creature.creature_type = 8;
    });
    let enemy = fixture.spawn_creature(creature_at(-3.0, 6.0, 500));

    assert_eq!(
        fixture.map().hostile_chain_targets(caster, primary, 3),
        Some(vec![primary, enemy]),
        "the critter is passed by; the enemy beyond it is the next link"
    );
    assert!(fixture.map().sim.map.get(critter).is_some());
}
