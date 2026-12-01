//! `Spell::FillTargetMap`'s per-effect unit lists as [`super::unit_target_lists`] builds them: the
//! `TARGET_TYPE_UNIT_DEST` fill from the spell's `Targets` flags, and the gameobject effects that
//! gather no unit at all and list their objects in `SMSG_SPELL_GO` instead.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:533-700),
//! `Spell::FillFromTargetFlags` (:7801-7835), `Spell::CheckTarget` (:6936-7076) and
//! `Spell::WriteSpellGoTargets` (:4064-4098)

use shared::ObjectGuid;

use super::harness::TestMap;
use super::unit_target_lists::{ListInputs, fill_unit_target_lists};
use crate::spells;

/// `SPELL_EFFECT_TELEPORT_UNITS` — a `TARGET_TYPE_UNIT_DEST` effect.
const EFFECT_TELEPORT_UNITS: i32 = 5;
/// `TARGET_LOCATION_DATABASE`.
const LOCATION_DATABASE: u32 = 17;
/// `TARGET_FLAG_UNIT`.
const TARGET_FLAG_UNIT: u32 = 0x0000_0002;
/// `TARGET_FLAG_UNIT_ALLY`.
const TARGET_FLAG_UNIT_ALLY: u32 = 0x0000_0100;
/// The players' shared faction template.
const PLAYER_TEMPLATE: u32 = 1;
/// A wall across the x = 5 plane, floor to well above any eye.
const WALL: [[(f32, f32, f32); 3]; 2] = [
    [(5.0, -10.0, -10.0), (5.0, 10.0, -10.0), (5.0, 10.0, 50.0)],
    [(5.0, -10.0, -10.0), (5.0, 10.0, 50.0), (5.0, -10.0, 50.0)],
];

/// Teleport to Molten Core DND (25139) as `spell_template` holds it: a `TELEPORT_UNITS` on
/// `TARGET_LOCATION_DATABASE` alone, with `targets` as its `Targets` flags (the row carries
/// `TARGET_FLAG_UNIT_ALLY`).
fn teleport(targets: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = 25_139;
    spell.effect = [EFFECT_TELEPORT_UNITS, 0, 0];
    spell.implicit_target_a = [LOCATION_DATABASE, 0, 0];
    spell.targets = targets;
    spell
}

/// A caster and a fellow player at `x` (a wall stands at x = 5), with `spell` in the store.
fn two_players(spell: &spells::SpellTemplate, x: f32) -> (TestMap, ObjectGuid, ObjectGuid) {
    let mut fixture = TestMap::new()
        .with_los_occluders(&WALL)
        .with_spells([spell.clone()])
        .with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
            dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0);
        });
    let caster = fixture.spawn_player(|player| player.race = 1);
    let friend = fixture.spawn_player(|player| {
        player.race = 1;
        player.position.x = x;
    });
    (fixture, caster, friend)
}

/// The units the cast's lists hold, aimed at `target`.
fn listed(
    fixture: &mut TestMap,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    target: ObjectGuid,
) -> Vec<(ObjectGuid, u8)> {
    let lists = fill_unit_target_lists(
        fixture.map(),
        caster,
        spell,
        &ListInputs {
            target,
            script_unit: target,
            magnet: None,
            triggered: false,
        },
    );
    lists
        .units
        .iter()
        .map(|&unit| (unit, lists.slot_mask(unit)))
        .collect()
}

/// A `TARGET_TYPE_UNIT_DEST` effect naming no unit mode at all still fills its A list from the
/// spell's `Targets` flags: Teleport to Molten Core's `TARGET_LOCATION_DATABASE` slot lists the
/// player it is cast on, carrying the effect — and that unit is held to `CheckTarget` with the A
/// mode's row, so behind a wall (`TARGET_LOS_CASTER`) an ally flag loses it while a neutral
/// `TARGET_FLAG_UNIT` fill (`neutralFlagFill`, a script target) keeps it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:592-594, "special case -
/// no unit target, but need to check for valid units") → `Spell::FillFromTargetFlags` (:7803-7809)
#[tokio::test]
async fn a_unit_dest_effect_with_no_unit_mode_fills_from_the_target_flags() {
    let ally = teleport(TARGET_FLAG_UNIT_ALLY);
    let (mut fixture, caster, friend) = two_players(&ally, 3.0);
    assert_eq!(
        listed(&mut fixture, caster, &ally, friend),
        vec![(friend, 0b001)],
        "the flag fill lists the cast's unit, carrying the teleport"
    );

    let (mut fixture, caster, friend) = two_players(&ally, 10.0);
    assert_eq!(
        listed(&mut fixture, caster, &ally, friend),
        Vec::new(),
        "an ally fill is line-of-sight tested from the caster"
    );

    let neutral = teleport(TARGET_FLAG_UNIT);
    let (mut fixture, caster, friend) = two_players(&neutral, 10.0);
    assert_eq!(
        listed(&mut fixture, caster, &neutral, friend),
        vec![(friend, 0b001)],
        "a neutral fill is a script target and skips the test"
    );
}

/// The hit arrays of every `SMSG_SPELL_GO` for `spell` that `observer` was sent.
fn spell_go_hits(fixture: &mut TestMap, observer: ObjectGuid, spell: u32) -> Vec<Vec<u64>> {
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            super::Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
                match wire::messages::parse_server(opcode.get(), &body) {
                    Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == spell => {
                        Some(go.hits)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// A gameobject effect runs on the objects its slot gathers and on no unit: aimed at the enemy the
/// caster had selected, an `ACTIVATE_OBJECT` on `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER` lists the
/// object it found in `SMSG_SPELL_GO` — always a hit, after the units — and never the enemy, which
/// takes no hit roll. Neither does the caster for a gameobject slot naming him.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:638-681, the
/// `TARGET_TYPE_GAMEOBJECT` arm: `AddGOTarget`, no `FillUnitTargets`) + `Spell::WriteSpellGoTargets`
/// (:4064-4098, `m_UniqueGOTargetInfo` "Always hits")
#[tokio::test]
async fn a_gameobject_effect_lists_its_object_and_no_unit() {
    /// `SPELL_EFFECT_ACTIVATE_OBJECT`.
    const EFFECT_ACTIVATE_OBJECT: i32 = 86;
    /// `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER`.
    const GAMEOBJECT_SCRIPT_NEAR_CASTER: u32 = 40;
    /// A `SpellRange.dbc` row seeded at 30 yards.
    const RANGE_30: u32 = 4;
    const SPELL: u32 = 90_002;
    const OBJECT_ENTRY: u32 = 177_000;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SPELL;
    spell.effect = [EFFECT_ACTIVATE_OBJECT, 0, 0];
    spell.implicit_target_a = [GAMEOBJECT_SCRIPT_NEAR_CASTER, 0, 0];
    spell.range_index = RANGE_30;
    spell.spell_visual = 1;
    let row = spells::ScriptTarget {
        kind: 0,
        target_entry: OBJECT_ENTRY,
        inverse_effect_mask: 0,
    };
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_30, 0.0, 30.0));
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([spell]).with_script_targets([(SPELL, row)]),
    );
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.push(SPELL);
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 5.0;
    });
    let object = fixture.spawn_gameobject(|object| {
        object.entry = OBJECT_ENTRY;
        object.position.x = 4.0;
        object.position.y = 3.0;
    });
    let _ = fixture.drain_packets(caster);

    super::cast_state::execute_cast(fixture.map(), caster, SPELL, enemy, 0, None, None, true);

    assert_eq!(
        spell_go_hits(&mut fixture, caster, SPELL),
        vec![vec![object.raw()]],
        "the GO lists the object, not the selected enemy"
    );
}

/// A spell with a unit effect and a gameobject effect whose every unit avoided it still lists its
/// object in `SMSG_SPELL_GO` — always a hit — beside the unit's miss: `WriteSpellGoTargets` walks
/// `m_UniqueGOTargetInfo` whatever the units rolled.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4064-4098,
/// `m_UniqueGOTargetInfo` "Always hits"), `Spell::handle_immediate` (:3369-3370)
#[tokio::test]
async fn an_all_missed_cast_still_lists_its_gameobject_target() {
    /// `SPELL_EFFECT_ACTIVATE_OBJECT`.
    const EFFECT_ACTIVATE_OBJECT: i32 = 86;
    /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
    const EFFECT_SCHOOL_DAMAGE: i32 = 2;
    /// `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER`.
    const GAMEOBJECT_SCRIPT_NEAR_CASTER: u32 = 40;
    /// `TARGET_UNIT_ENEMY`.
    const UNIT_ENEMY: u32 = 6;
    /// A `SpellRange.dbc` row seeded at 30 yards.
    const RANGE_30: u32 = 4;
    const SPELL: u32 = 90_004;
    const OBJECT_ENTRY: u32 = 177_001;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SPELL;
    spell.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_ACTIVATE_OBJECT, 0];
    spell.implicit_target_a = [UNIT_ENEMY, GAMEOBJECT_SCRIPT_NEAR_CASTER, 0];
    spell.base_points = [99, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.range_index = RANGE_30;
    spell.spell_visual = 1;
    let row = spells::ScriptTarget {
        kind: 0,
        target_entry: OBJECT_ENTRY,
        inverse_effect_mask: 0,
    };
    let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_30, 0.0, 30.0));
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([spell]).with_script_targets([(SPELL, row)]),
    );
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.push(SPELL);
    });
    let enemy = fixture.spawn_creature(|creature| {
        creature.faction = 21;
        creature.level = 60;
        creature.max_health = 1000;
        creature.health = 1000;
        creature.position.x = 5.0;
    });
    fixture.map().sim.melee.evade_timer.insert(
        enemy,
        tokio::time::Instant::now() + std::time::Duration::from_secs(10),
    );
    let object = fixture.spawn_gameobject(|object| {
        object.entry = OBJECT_ENTRY;
        object.position.x = 4.0;
        object.position.y = 3.0;
    });
    let _ = fixture.drain_packets(caster);

    super::cast_state::execute_cast(fixture.map(), caster, SPELL, enemy, 0, None, None, true);

    assert_eq!(
        fixture
            .map()
            .sim
            .map
            .get(enemy)
            .map_or(0, crate::entities::Entity::health),
        1000,
        "the evading enemy took nothing"
    );
    assert_eq!(
        spell_go_hits(&mut fixture, caster, SPELL),
        vec![vec![object.raw()]],
        "the GO lists the object as a hit though every unit evaded"
    );
}

/// A gameobject effect naming the caster (`TARGET_UNIT_CASTER` in A) still reaches no unit: the
/// caster is never listed as a unit target for it, and the cast's `SMSG_SPELL_GO` lists the object
/// it was aimed at. `SetTargetMap` pushes the caster into the slot's unit list, but a
/// `TARGET_TYPE_GAMEOBJECT` effect never hands that list to `FillUnitTargets`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:585-590, :638-681)
#[tokio::test]
async fn a_gameobject_effect_naming_the_caster_lists_no_caster() {
    /// `SPELL_EFFECT_ACTIVATE_OBJECT`.
    const EFFECT_ACTIVATE_OBJECT: i32 = 86;
    /// `TARGET_UNIT_CASTER`.
    const UNIT_CASTER: u32 = 1;
    const SPELL: u32 = 90_003;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SPELL;
    spell.effect = [EFFECT_ACTIVATE_OBJECT, 0, 0];
    spell.implicit_target_a = [UNIT_CASTER, 0, 0];
    spell.spell_visual = 1;
    let mut fixture = TestMap::new().with_spells([spell.clone()]);
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.push(SPELL);
    });
    let object = fixture.spawn_gameobject(|object| object.position.x = 3.0);
    let _ = fixture.drain_packets(caster);

    let lists = fill_unit_target_lists(
        fixture.map(),
        caster,
        &spell,
        &ListInputs {
            target: object,
            script_unit: object,
            magnet: None,
            triggered: false,
        },
    );
    assert_eq!(
        lists.caster_mask, 0,
        "the caster's own entry carries nothing"
    );
    assert!(lists.units.is_empty(), "and no unit list holds anyone");
    super::cast_state::execute_cast(fixture.map(), caster, SPELL, object, 0, None, None, true);
    assert_eq!(
        spell_go_hits(&mut fixture, caster, SPELL),
        vec![vec![object.raw()]],
        "the GO lists the object alone"
    );
}

/// A `TARGET_UNIT_FRIEND` / `TARGET_UNIT_RAID` slot lists the cast's explicit unit only when the
/// true caster may assist it with the spell: a heal aimed at a hostile creature lists nobody, while
/// aimed at a fellow player it lists him. `SetTargetMap` gates the push itself on `CanAssistSpell`,
/// ahead of `CheckTarget`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (:2397-2405)
#[tokio::test]
async fn a_friendly_unit_slot_lists_only_a_unit_the_caster_may_assist() {
    /// `SPELL_EFFECT_HEAL`.
    const EFFECT_HEAL: i32 = 10;
    /// `TARGET_UNIT_FRIEND` and `TARGET_UNIT_RAID`.
    const UNIT_FRIEND: u32 = 21;
    const UNIT_RAID: u32 = 57;
    for mode in [UNIT_FRIEND, UNIT_RAID] {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = 90_010;
        spell.effect = [EFFECT_HEAL, 0, 0];
        spell.implicit_target_a = [mode, 0, 0];
        spell.base_points = [99, 0, 0];
        spell.base_dice = [1, 0, 0];
        let (mut fixture, caster, friend) = two_players(&spell, 3.0);
        let hostile = fixture.spawn_creature(|creature| {
            creature.faction = 21;
            creature.level = 60;
            creature.max_health = 1000;
            creature.health = 1000;
            creature.position.x = 2.0;
        });
        assert_eq!(
            listed(&mut fixture, caster, &spell, hostile),
            Vec::new(),
            "mode {mode}: a hostile creature is not assistable, so the slot lists nobody"
        );
        assert_eq!(
            listed(&mut fixture, caster, &spell, friend),
            vec![(friend, 0b001)],
            "mode {mode}: a fellow player is listed, carrying the heal"
        );
    }
}
