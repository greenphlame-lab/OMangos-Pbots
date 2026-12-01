//! A `SPELL_EFFECT_PERSISTENT_AREA_AURA` cast spawns one ground object per persistent-area slot,
//! ONCE, through the cast's destination execution, however many units the cast swept up at that
//! destination — none, one or many — and those units are the cast's `executionless` targets:
//! listed in its `SMSG_SPELL_GO`, never struck by the effect. Each object applies its own slot
//! alone; a channeled one channels on its slot-0 object.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:604-610, the
//! `TARGET_TYPE_SPECIAL_DEST` arm), `Spell::AddUnitTarget` (`executionlessMask`, :902-957),
//! `Spell::AddDestExecution` (:1132-1161), `Spell::DoAllTargetlessEffects` (:1504-1520) and
//! `Spell::WriteSpellGoTargets` (:4068-4091)

use super::Outgoing;
use super::cast_state;
use super::harness::TestMap;
use crate::entities::Entity;
use crate::spells;
use shared::ObjectGuid;

/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
/// `SPELL_AURA_PERIODIC_DAMAGE`.
const AURA_PERIODIC_DAMAGE: u32 = 3;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
const ENEMY_AOE_AT_DEST: u32 = 16;
/// `TARGET_LOCATION_CASTER_DEST`.
const LOCATION_CASTER_DEST: u32 = 18;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DYNOBJ_LOC`.
const ENEMY_AOE_AT_DYNOBJ: u32 = 28;
/// A hostile creature faction.
const HOSTILE_FACTION: u32 = 21;
const RADIUS_INDEX: u32 = 13;
const DURATION_INDEX: u32 = 21;
/// Consecration (Rank 1): the area aura on `TARGET_LOCATION_CASTER_DEST` /
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
const CONSECRATION: u32 = 20_922;
/// The creature Blizzard: the area aura on `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC` alone.
const BLIZZARD_NPC: u32 = 8_364;
/// Blizzard (Rank 1): the area aura on `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DYNOBJ_LOC`.
const BLIZZARD: u32 = 10;
/// Flamestrike (Rank 1): school damage on mode 16, then the area aura on mode 28.
const FLAMESTRIKE: u32 = 2_120;
/// Where the ground-targeted casts aim.
const DEST: (f32, f32, f32) = (6.0, 0.0, 0.0);
/// Hurricane (Rank 1): a channeled ground spell whose two slots are both a persistent area aura —
/// periodic damage on the first, the attack-speed slow (`SPELL_AURA_MOD_HASTE` 138) on the second.
const HURRICANE: u32 = 16_914;
/// Frost Trap Aura: two persistent-area slots that both hold an aura — the snare
/// (`SPELL_AURA_MOD_DECREASE_SPEED` 33) and a periodic trigger (`SPELL_AURA_PERIODIC_TRIGGER_SPELL`
/// 23) — so the two ground objects share one holder on each unit they reach.
const FROST_TRAP_AURA: u32 = 13_810;
/// `SPELL_AURA_MOD_HASTE`.
const AURA_MOD_HASTE: u32 = 138;
/// `SPELL_AURA_MOD_DECREASE_SPEED` / `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
const AURA_MOD_DECREASE_SPEED: u32 = 33;
const AURA_PERIODIC_TRIGGER_SPELL: u32 = 23;
/// `UNIT_FIELD_CHANNEL_OBJECT`. upstream: UpdateFields.h.
const UNIT_FIELD_CHANNEL_OBJECT: u16 = 20;

/// A periodic-damage ground aura in `slot` on `(a, b)`, cast without avoidance so every swept unit
/// is a hit.
fn ground_spell(id: u32, slot: usize, a: u32, b: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.school = 1;
    spell.duration_index = DURATION_INDEX;
    spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    set(&mut spell.effect, slot, EFFECT_PERSISTENT_AREA_AURA);
    set(&mut spell.implicit_target_a, slot, a);
    set(&mut spell.implicit_target_b, slot, b);
    set(&mut spell.radius_index, slot, RADIUS_INDEX);
    set(&mut spell.apply_aura, slot, AURA_PERIODIC_DAMAGE);
    set(&mut spell.amplitude, slot, 1_000);
    set(&mut spell.base_points, slot, 9);
    set(&mut spell.base_dice, slot, 1);
    spell
}

/// Writes `value` into effect slot `slot` of a per-effect column.
fn set<T>(column: &mut [T; 3], slot: usize, value: T) {
    if let Some(cell) = column.get_mut(slot) {
        *cell = value;
    }
}

fn flamestrike() -> spells::SpellTemplate {
    let mut spell = ground_spell(FLAMESTRIKE, 1, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_PERSISTENT_AREA_AURA, 0];
    spell.implicit_target_a = [ENEMY_AOE_AT_DEST, ENEMY_AOE_AT_DYNOBJ, 0];
    spell.radius_index = [RADIUS_INDEX, RADIUS_INDEX, 0];
    spell.base_points = [49, 9, 0];
    spell.base_dice = [1, 1, 0];
    spell
}

/// Hurricane as 1.12 ships it: both slots a persistent area aura on mode 28, the damage slot on a
/// 1 s amplitude, the slow slot on none, and `attributesEx` 140 (`SPELL_ATTR_EX_IS_CHANNELED`).
fn hurricane() -> spells::SpellTemplate {
    let mut spell = ground_spell(HURRICANE, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.effect = [EFFECT_PERSISTENT_AREA_AURA, EFFECT_PERSISTENT_AREA_AURA, 0];
    spell.implicit_target_a = [ENEMY_AOE_AT_DYNOBJ, ENEMY_AOE_AT_DYNOBJ, 0];
    spell.radius_index = [RADIUS_INDEX, RADIUS_INDEX, 0];
    spell.apply_aura = [AURA_PERIODIC_DAMAGE, AURA_MOD_HASTE, 0];
    spell.amplitude = [1_000, 0, 0];
    spell.base_points = [69, -26, 0];
    spell.base_dice = [1, 1, 0];
    spell.attributes_ex = 140;
    spell
}

/// Frost Trap Aura as 1.12 ships it: the snare slot on no amplitude, the trigger slot on 2 s.
fn frost_trap_aura() -> spells::SpellTemplate {
    let mut spell = ground_spell(FROST_TRAP_AURA, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.effect = [EFFECT_PERSISTENT_AREA_AURA, EFFECT_PERSISTENT_AREA_AURA, 0];
    spell.implicit_target_a = [ENEMY_AOE_AT_DYNOBJ, ENEMY_AOE_AT_DYNOBJ, 0];
    spell.radius_index = [RADIUS_INDEX, RADIUS_INDEX, 0];
    spell.apply_aura = [AURA_MOD_DECREASE_SPEED, AURA_PERIODIC_TRIGGER_SPELL, 0];
    spell.amplitude = [0, 2_000, 0];
    spell.base_points = [-61, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell
}

fn fixture() -> TestMap {
    fixture_with(None)
}

/// The fixture's spells, plus `extra` when given.
fn fixture_with(extra: Option<spells::SpellTemplate>) -> TestMap {
    fixture_with_dbc(extra, |_| {})
}

/// [`fixture_with`], with `more` added to the fixture's DBC rows.
fn fixture_with_dbc(
    extra: Option<spells::SpellTemplate>,
    more: impl FnOnce(&mut dbc::Dbc),
) -> TestMap {
    TestMap::new()
        .with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_INDEX, 8.0);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                        DURATION_INDEX,
                    ),
                    duration: 8_000,
                    duration_per_level: 0,
                    max_duration: 8_000,
                },
            );
            more(dbc);
        })
        .with_spells(
            [
                ground_spell(CONSECRATION, 0, LOCATION_CASTER_DEST, ENEMY_AOE_AT_DEST),
                ground_spell(BLIZZARD_NPC, 0, ENEMY_AOE_AT_DEST, 0),
                ground_spell(BLIZZARD, 0, ENEMY_AOE_AT_DYNOBJ, 0),
                flamestrike(),
                hurricane(),
                frost_trap_aura(),
            ]
            .into_iter()
            .chain(extra),
        )
}

/// `count` hostile creatures standing around `at`, inside the 8 yd area.
fn enemies_at(fixture: &mut TestMap, count: usize, at: (f32, f32, f32)) -> Vec<ObjectGuid> {
    (0..count)
        .map(|index| {
            fixture.spawn_creature(|creature| {
                creature.level = 60;
                creature.faction = HOSTILE_FACTION;
                creature.max_health = 5_000;
                creature.health = 5_000;
                creature.combat_reach = 0.0;
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a handful of test creatures spaced a yard apart"
                )]
                let offset = index as f32;
                creature.position.x = at.0 + offset;
                creature.position.y = at.1 + 1.0;
                creature.position.z = at.2;
            })
        })
        .collect()
}

/// `unit`'s current health, `0` once it is gone.
fn health(fixture: &mut TestMap, unit: ObjectGuid) -> u32 {
    fixture.map().sim.map.get(unit).map_or(0, Entity::health)
}

/// The hit list of every `SMSG_SPELL_GO` for `spell` that reached `observer`, in send order.
fn spell_go_targets(fixture: &mut TestMap, observer: ObjectGuid, spell: u32) -> Vec<Vec<u64>> {
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == wire::opcodes::SMSG_SPELL_GO => {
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

/// Casts `spell` from a fresh level-60 caster at the origin with `enemies` hostiles in the area,
/// aimed at `dest` when it has one, and returns the fixture, the caster and the enemies.
fn cast_with(
    spell: u32,
    enemies: usize,
    dest: Option<(f32, f32, f32)>,
) -> (TestMap, ObjectGuid, Vec<ObjectGuid>) {
    let mut fixture = fixture();
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foes = enemies_at(&mut fixture, enemies, dest.unwrap_or((0.0, 0.0, 0.0)));
    if let Some(point) = dest {
        fixture.map().sim.cast.dests.insert(caster, point);
    }
    let _ = fixture.drain_packets(caster);
    cast_state::execute_cast(fixture.map(), caster, spell, caster, 0, None, None, false);
    (fixture, caster, foes)
}

/// Consecration and the creature Blizzard sweep enemies at their destination, but those enemies
/// are `executionless`: the ground object is spawned once by the destination execution, with no
/// enemy in the area as surely as with three.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::FillTargetMap` (:606-610) →
/// `Spell::AddDestExecution` (:1132) and `Spell::AddUnitTarget` (:953-957)
#[tokio::test]
async fn a_persistent_area_spawns_one_ground_object_per_cast_whatever_it_sweeps_up() {
    for (spell, dest) in [(CONSECRATION, None), (BLIZZARD_NPC, Some(DEST))] {
        for enemies in [3, 1, 0] {
            let (mut fixture, _, _) = cast_with(spell, enemies, dest);
            assert_eq!(
                fixture.map().sim.dynobj.persistent.len(),
                1,
                "spell {spell} with {enemies} enemies in its area spawns exactly one ground object"
            );
        }
    }
}

/// A spell that both strikes the swept enemies and lays a ground aura (Flamestrike) damages each
/// enemy once and still lays exactly one ground object — with no enemy there too.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:921-927 — the
/// executionless bit is stripped from a unit already listed by another effect)
#[tokio::test]
async fn a_striking_ground_spell_hits_each_enemy_and_lays_one_object() {
    for enemies in [3, 0] {
        let (mut fixture, _, foes) = cast_with(FLAMESTRIKE, enemies, Some(DEST));
        assert_eq!(
            fixture.map().sim.dynobj.persistent.len(),
            1,
            "Flamestrike with {enemies} enemies lays exactly one ground object"
        );
        for foe in foes {
            assert!(
                health(&mut fixture, foe) < 5_000,
                "the school-damage effect still lands on every swept enemy"
            );
        }
    }
}

/// The enemies a mode-28 Blizzard finds at its destination ride its `SMSG_SPELL_GO` hit list,
/// and nothing else does — not the caster, who is no unit target of a ground cast. None of them is
/// struck by the cast itself: the ground object deals the damage, a tick later.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets` (:4068-4091) and
/// `Spell::DoAllEffectOnTarget` (:1167, `target->effectMask == 0`)
#[tokio::test]
async fn the_executionless_enemies_ride_the_spell_go_and_take_nothing_from_the_cast() {
    for enemies in [3, 0] {
        let (mut fixture, caster, foes) = cast_with(BLIZZARD, enemies, Some(DEST));
        let gos = spell_go_targets(&mut fixture, caster, BLIZZARD);
        let mut expected: Vec<u64> = foes.iter().map(|foe| foe.raw()).collect();
        expected.sort_unstable();
        let mut hits = gos
            .first()
            .cloned()
            .expect("the cast sent its SMSG_SPELL_GO");
        hits.sort_unstable();
        assert_eq!(
            hits, expected,
            "the GO lists exactly the {enemies} enemies swept at the destination"
        );
        assert_eq!(
            fixture.map().sim.dynobj.persistent.len(),
            1,
            "and the cast still lays one ground object"
        );
        for foe in foes {
            assert_eq!(
                health(&mut fixture, foe),
                5_000,
                "an executionless target takes nothing from the cast itself"
            );
        }
    }
}

/// A projectile's ground aura waits for the flight to its destination: `distance / speed` from the
/// caster to the point, then the object appears there — once.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddDestExecution` (:1134-1154) →
/// `Spell::handle_delayed` (:3385-3391)
#[tokio::test]
async fn a_projectiles_ground_aura_lands_when_it_reaches_the_destination() {
    const LOBBED: u32 = 9_901;
    let mut lobbed = ground_spell(LOBBED, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    // 10 yd/s over 20 yd: a 2 s flight.
    lobbed.speed = 10.0;
    let mut fixture = fixture_with(Some(lobbed));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let _ = enemies_at(&mut fixture, 3, (20.0, 0.0, 0.0));
    fixture
        .map()
        .sim
        .cast
        .dests
        .insert(caster, (20.0, 0.0, 0.0));
    let cast_at = tokio::time::Instant::now();

    cast_state::execute_cast(fixture.map(), caster, LOBBED, caster, 0, None, None, false);

    assert!(
        fixture.map().sim.dynobj.persistent.is_empty(),
        "nothing lands while the projectile is in the air"
    );
    let lands_at = fixture
        .map()
        .sim
        .cast
        .dest_landings
        .first()
        .map(|landing| landing.lands_at)
        .expect("the destination execution is queued");
    let flight_ms = lands_at.saturating_duration_since(cast_at).as_millis();
    assert!(
        (1_990..=2_010).contains(&flight_ms),
        "the flight is the 20 yd to the point at 10 yd/s, got {flight_ms} ms"
    );
    fixture.map().land_traveling_spells(lands_at);
    let centres: Vec<f32> = fixture
        .map()
        .sim
        .dynobj
        .persistent
        .values()
        .map(|area| area.center.x)
        .collect();
    assert_eq!(centres, vec![20.0], "one ground object, at the destination");
    assert!(
        fixture.map().sim.cast.dest_landings.is_empty(),
        "the destination execution ran once and is gone"
    );
}

/// The ground objects `spell` laid, as `(effect slot, guid)` sorted by slot.
fn ground_objects(fixture: &mut TestMap, spell: u32) -> Vec<(usize, ObjectGuid)> {
    let mut objects: Vec<(usize, ObjectGuid)> = fixture
        .map()
        .sim
        .dynobj
        .persistent
        .iter()
        .filter(|(_, area)| area.spell == spell)
        .map(|(&guid, area)| (area.eff_index, guid))
        .collect();
    objects.sort_unstable_by_key(|&(slot, _)| slot);
    objects
}

/// The effect mask of `unit`'s holder of `spell`, if it holds one.
fn holder_mask(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> Option<u8> {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .find(|aura| aura.spell == spell)
        .map(|aura| aura.effect_mask)
}

/// Every persistent-area slot lays its OWN ground object carrying its own effect index, and each
/// object applies only its own slot. Hurricane's second slot is the attack-speed slow: one map
/// update after the cast, every enemy in the storm holds ONE Hurricane holder carrying both the
/// damage slot's periodic aura and slot 1's `SPELL_AURA_MOD_HASTE` modifier.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPersistentAA` (:2042-2073,
/// one `DynamicObject::Create(…, eff_idx, …)` per call), classic/src/game/Entities/DynamicObject.cpp
/// `DynamicObject::Update` (:122-151, a visit every update) and
/// classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper` (:267-293, one
/// `PersistentAreaAura` for `i_dynobject.GetEffIndex()`)
#[tokio::test]
async fn each_persistent_area_slot_lays_its_own_object_and_hurricane_slows() {
    let (mut fixture, _, foes) = cast_with(HURRICANE, 2, Some(DEST));
    let slots: Vec<usize> = ground_objects(&mut fixture, HURRICANE)
        .into_iter()
        .map(|(slot, _)| slot)
        .collect();
    assert_eq!(
        slots,
        vec![0, 1],
        "one ground object per persistent-area slot"
    );

    fixture
        .map()
        .tick_persistent_areas(tokio::time::Instant::now() + std::time::Duration::from_millis(100));

    for foe in foes {
        assert_eq!(
            holder_mask(&mut fixture, foe, HURRICANE),
            Some(0b11),
            "each slot's object added its own slot to the one shared holder"
        );
        assert!(
            fixture
                .map()
                .sim
                .aura
                .book
                .of(foe)
                .iter()
                .filter(|aura| aura.spell == HURRICANE)
                .any(|aura| aura
                    .modifiers
                    .iter()
                    .any(|&(kind, ..)| kind == AURA_MOD_HASTE)),
            "the attack-speed slow is on"
        );
    }
}

/// Two aura slots, two objects, ONE holder: the second object adds its slot to the holder the first
/// built (`GetSpellAuraHolder(spell, caster)` then `AddAura`), and a unit that walks out of the
/// field loses both slots, so the holder goes.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:267-285, "in case 2 dynobject overlap areas for same spell, same holder is selected") and
/// classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:636-664)
#[tokio::test]
async fn two_aura_slots_share_one_holder_that_goes_when_the_unit_leaves() {
    let (mut fixture, _, foes) = cast_with(FROST_TRAP_AURA, 1, Some(DEST));
    let foe = foes.first().copied().expect("one enemy");
    assert_eq!(ground_objects(&mut fixture, FROST_TRAP_AURA).len(), 2);
    let now = tokio::time::Instant::now();

    fixture
        .map()
        .tick_persistent_areas(now + std::time::Duration::from_millis(100));
    assert_eq!(
        holder_mask(&mut fixture, foe, FROST_TRAP_AURA),
        Some(0b11),
        "both slots sit on the one holder, from the first update on"
    );

    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
        creature.position.x = 60.0;
    }
    fixture
        .map()
        .tick_persistent_areas(now + std::time::Duration::from_millis(200));
    assert_eq!(
        holder_mask(&mut fixture, foe, FROST_TRAP_AURA),
        None,
        "out of the field, both slots and so the holder are gone"
    );
}

/// A channeled spell whose first effect is a persistent area aura channels on that slot's ground
/// object: `UNIT_FIELD_CHANNEL_OBJECT` names the dynobject, and the beam list opens with it, not
/// with the cast's unit target.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4206-4208 target
/// selection, :4274-4305 beam list and `SetChannelObject`), classic/src/game/Spells/SpellEffects.cpp
/// `Spell::EffectPersistentAA` (:2067-2072)
#[tokio::test]
async fn a_channeled_ground_spell_channels_on_its_first_slots_object() {
    let mut fixture = fixture();
    let caster = fixture.spawn_player(|player| player.level = 60);
    let onlooker = fixture.spawn_player(|player| player.position.x = 2.0);
    let foes = enemies_at(&mut fixture, 1, DEST);
    fixture.map().sim.cast.dests.insert(caster, DEST);
    let _ = fixture.drain_packets(caster);
    let _ = fixture.drain_packets(onlooker);

    cast_state::execute_cast(
        fixture.map(),
        caster,
        HURRICANE,
        caster,
        0,
        None,
        None,
        false,
    );

    let object = ground_objects(&mut fixture, HURRICANE)
        .first()
        .map(|&(_, guid)| guid)
        .expect("the slot-0 ground object");
    let sent = fixture.drain_packets(onlooker);
    let channel_words: Vec<(u16, u32)> = sent
        .iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if *opcode == wire::opcodes::SMSG_UPDATE_OBJECT => {
                match wire::messages::parse_server(opcode.get(), body) {
                    Ok(wire::messages::ServerPacket::UpdateObject { objects }) => Some(objects),
                    _ => None,
                }
            }
            _ => None,
        })
        .flatten()
        .filter_map(|update| match update {
            wire::messages::Object::Values { guid, mask } if guid == caster.raw() => Some(
                mask.raw_fields()
                    .filter(|&(index, _)| {
                        index == UNIT_FIELD_CHANNEL_OBJECT || index == UNIT_FIELD_CHANNEL_OBJECT + 1
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    let raw = object.raw();
    let low = u32::try_from(raw & 0xFFFF_FFFF).unwrap_or(0);
    let high = u32::try_from(raw >> 32).unwrap_or(0);
    assert_eq!(
        channel_words,
        vec![
            (UNIT_FIELD_CHANNEL_OBJECT, low),
            (UNIT_FIELD_CHANNEL_OBJECT + 1, high)
        ],
        "the channel object is the slot-0 ground object"
    );
    let beams: Vec<Vec<u8>> = sent
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body }
                if opcode == wire::opcodes::SMSG_SPELL_UPDATE_CHAIN_TARGETS =>
            {
                Some(body)
            }
            _ => None,
        })
        .collect();
    let mut expected = Vec::new();
    expected.extend(caster.raw().to_le_bytes());
    expected.extend(HURRICANE.to_le_bytes());
    expected.extend(2_u32.to_le_bytes());
    expected.extend(object.raw().to_le_bytes());
    expected.extend(foes.iter().flat_map(|foe| foe.raw().to_le_bytes()));
    assert_eq!(
        beams,
        vec![expected],
        "the beam list opens with the ground object, then the swept enemy"
    );
}

/// The damage slot is a `PersistentAreaAura` on each unit it reaches, ticking on that unit's OWN
/// clock: a unit that steps into Blizzard half a second in holds the slot's periodic-damage aura
/// from that update, for the time the object has left, and takes its first tick one amplitude after
/// its own entry — not on the object's schedule a second after the cast.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:286-293, `CreateSpellAuraHolder` + `PersistentAreaAura` + `SetAuraDuration(GetDuration())`)
/// and classic/src/game/Spells/SpellAuras.cpp `Aura::Update` (the holder's periodic timer)
#[tokio::test(start_paused = true)]
async fn a_unit_entering_the_damage_field_is_hit_one_amplitude_after_its_own_entry() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};
    let start = Instant::now();
    let (mut fixture, _, foes) = cast_with(BLIZZARD, 1, Some(DEST));
    let foe = foes.first().copied().expect("one enemy");
    let place = |fixture: &mut TestMap, x: f32| {
        if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
            creature.position.x = x;
        }
    };
    place(&mut fixture, 60.0);

    advance(Duration::from_millis(500)).await;
    place(&mut fixture, DEST.0);
    fixture.map().tick_persistent_areas(Instant::now());
    assert_eq!(
        holder_mask(&mut fixture, foe, BLIZZARD),
        Some(0b1),
        "the damage slot's aura sits on the unit from the update it stepped in"
    );
    let expires_at = fixture
        .map()
        .sim
        .aura
        .book
        .of(foe)
        .iter()
        .find(|aura| aura.spell == BLIZZARD)
        .and_then(|aura| aura.expires_at);
    assert_eq!(
        expires_at,
        Some((start + Duration::from_secs(8)).into_std()),
        "the holder lasts as long as the object has left"
    );

    for (step, struck) in [(500, false), (500, true)] {
        advance(Duration::from_millis(step)).await;
        let now = Instant::now();
        fixture.map().tick_persistent_areas(now);
        super::aura_state::process_auras(fixture.map(), now);
        assert_eq!(
            health(&mut fixture, foe) < 5_000,
            struck,
            "{} ms after the cast the unit is {}",
            now.saturating_duration_since(start).as_millis(),
            if struck {
                "struck, one amplitude after its own entry"
            } else {
                "untouched — the object's own schedule is not the unit's"
            }
        );
    }
}

/// A channel that is CANCELLED (interrupted, silenced, the client's cancel) takes the ground
/// objects of its spell with it: a broken Hurricane stops storming at once, both of its objects
/// gone and their visuals destroyed. A channel that runs its course leaves them to expire on their
/// own clock instead — `Spell::finish(true)` removes nothing.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3151-3156,
/// `m_caster->RemoveDynObject(m_spellInfo->Id)`) → classic/src/game/Entities/Unit.cpp
/// `Unit::RemoveDynObject` (:5638-5657)
#[tokio::test]
async fn a_cancelled_channel_takes_its_ground_objects_and_a_completed_one_does_not() {
    let (mut fixture, caster, _) = cast_with(HURRICANE, 1, Some(DEST));
    let objects = ground_objects(&mut fixture, HURRICANE);
    assert_eq!(objects.len(), 2, "Hurricane laid both slots' objects");
    assert!(
        fixture.map().sim.cast.channels.contains_key(&caster),
        "the cast opened its channel"
    );

    fixture.map().cancel_spell_channel(caster);

    assert!(
        ground_objects(&mut fixture, HURRICANE).is_empty(),
        "the cancelled channel removed its ground objects"
    );
    for (_, guid) in objects {
        assert!(
            fixture.map().sim.dynobj.objects.get(guid).is_none(),
            "and their client visuals"
        );
    }

    let (mut fixture, caster, _) = cast_with(HURRICANE, 1, Some(DEST));
    fixture
        .map()
        .stop_channel(caster, super::ChannelStop::Completed);
    assert_eq!(
        ground_objects(&mut fixture, HURRICANE).len(),
        2,
        "a channel that ran its course leaves its objects to their own expiry"
    );
}

/// `Spell::cancel` removes the caster's dynamic objects of the cancelled spell in every state, so an
/// interrupted cast bar takes the ground object an earlier cast of the same spell laid — and only
/// that spell's.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3151-3156, after the
/// `SPELL_STATE_CASTING` arm)
#[tokio::test]
async fn an_interrupted_cast_bar_takes_the_ground_objects_of_its_spell() {
    let (mut fixture, caster, _) = cast_with(FLAMESTRIKE, 1, Some(DEST));
    fixture.map().sim.cast.dests.insert(caster, DEST);
    cast_state::execute_cast(
        fixture.map(),
        caster,
        CONSECRATION,
        caster,
        0,
        None,
        None,
        false,
    );
    assert_eq!(ground_objects(&mut fixture, FLAMESTRIKE).len(), 1);
    assert_eq!(ground_objects(&mut fixture, CONSECRATION).len(), 1);
    let pending = cast_state::PendingCast {
        spell: FLAMESTRIKE,
        target: caster,
        cost: 0,
        complete_at: tokio::time::Instant::now() + std::time::Duration::from_secs(3),
        item: None,
        item_target: None,
        pushbacks: 0,
        cast_ms: 3_000,
        dest: Some(DEST),
        source: None,
        target_mask: 0,
        channel_only: false,
        pet_cast: false,
        do_not_proc: false,
        hide_in_combat_log: false,
        ignore_hit: false,
        ignore_costs: false,
        ignore_cooldowns: false,
        triggered_by: None,
    };
    fixture.map().sim.cast.pending.insert(caster, pending);

    fixture.map().interrupt_pending_cast(caster);

    assert!(
        ground_objects(&mut fixture, FLAMESTRIKE).is_empty(),
        "the interrupted Flamestrike took the earlier Flamestrike's fire"
    );
    assert_eq!(
        ground_objects(&mut fixture, CONSECRATION).len(),
        1,
        "another spell's ground object stays"
    );
}

/// `Spell::cancel` ends on `RemoveGameObject(spellId, true)` and `RemoveCreature(spellId, true)`
/// beside `RemoveDynObject`: the objects the cancelled spell gave its caster (`AddGameObject` — an
/// object-slot trap, a summoning ritual's portal, a spellcaster object) are deleted, and the
/// creature a script tracked under the spell (`AddCreature`) is despawned. An object the caster
/// owns but never added (a trans-door chest), and another spell's, stay.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3151-3156) →
/// classic/src/game/Entities/Unit.cpp `Unit::RemoveGameObject(uint32, bool)` (:5797-5820),
/// `Unit::RemoveCreature` (:5834-5844)
#[tokio::test]
async fn an_interrupted_cast_takes_the_objects_and_creature_its_spell_gave_its_caster() {
    use crate::entities::go_type;
    let (mut fixture, caster, _) = cast_with(FLAMESTRIKE, 0, Some(DEST));
    let owned = |fixture: &mut TestMap, kind: u8, spell: u32| {
        let object = fixture.spawn_gameobject(|object| object.go_type = kind);
        fixture.map().sim.go_summoner.insert(object, caster);
        fixture.map().sim.go_spell.insert(object, spell);
        object
    };
    let trap = owned(&mut fixture, go_type::TRAP, FLAMESTRIKE);
    let portal = owned(&mut fixture, go_type::SUMMONING_RITUAL, FLAMESTRIKE);
    let well = owned(&mut fixture, go_type::SPELLCASTER, FLAMESTRIKE);
    let chest = owned(&mut fixture, go_type::CHEST, FLAMESTRIKE);
    let other = owned(&mut fixture, go_type::SPELLCASTER, CONSECRATION);
    fixture
        .map()
        .sim
        .object_slots
        .insert(caster, [Some(trap), None, None, None]);
    let spirit = fixture.spawn_creature(|_| {});
    fixture
        .map()
        .sim
        .scripts
        .tracked_summons
        .insert((caster, FLAMESTRIKE), spirit);
    let pending = cast_state::PendingCast {
        spell: FLAMESTRIKE,
        target: caster,
        cost: 0,
        complete_at: tokio::time::Instant::now() + std::time::Duration::from_secs(3),
        item: None,
        item_target: None,
        pushbacks: 0,
        cast_ms: 3_000,
        dest: Some(DEST),
        source: None,
        target_mask: 0,
        channel_only: false,
        pet_cast: false,
        do_not_proc: false,
        hide_in_combat_log: false,
        ignore_hit: false,
        ignore_costs: false,
        ignore_cooldowns: false,
        triggered_by: None,
    };
    fixture.map().sim.cast.pending.insert(caster, pending);

    // Act
    fixture.map().interrupt_pending_cast(caster);

    // Assert
    let present =
        |fixture: &mut TestMap, guid: ObjectGuid| fixture.map().sim.map.get(guid).is_some();
    assert!(!present(&mut fixture, trap), "the slot's trap is deleted");
    assert!(
        !present(&mut fixture, portal),
        "the ritual's portal is deleted"
    );
    assert!(
        !present(&mut fixture, well),
        "the spellcaster object is deleted"
    );
    assert!(
        present(&mut fixture, chest),
        "a trans-door chest was never the caster's to remove"
    );
    assert!(present(&mut fixture, other), "another spell's object stays");
    assert!(
        !present(&mut fixture, spirit),
        "the creature tracked under the spell is despawned"
    );
    assert!(
        !fixture
            .map()
            .sim
            .scripts
            .tracked_summons
            .contains_key(&(caster, FLAMESTRIKE)),
        "and no longer tracked"
    );
}

/// An object the cancelled spell conjured that is still loading off-task when the cast is
/// cancelled goes with the cast too: upstream's object was on the map the moment its effect ran,
/// so `RemoveGameObject(spellId, true)` reaches it. A slotted one frees its slot at once, and a
/// held type (a ritual portal) never lands; one the caster would not hold (a chest), and another
/// spell's, still land.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::cancel` (:3151-3156) →
/// classic/src/game/Entities/Unit.cpp `Unit::RemoveGameObject(uint32, bool)` (:5797-5820), over
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` / `EffectTransmitted`
/// (`map->Add(pGameObj)` in the effect itself)
#[tokio::test]
async fn an_interrupted_cast_takes_the_objects_its_spell_conjured_still_loading() {
    use crate::entities::go_type;
    let (mut fixture, caster, _) = cast_with(FLAMESTRIKE, 0, Some(DEST));
    // Each object is built, then taken back off the map: what the off-task load will hand over.
    let loading = |fixture: &mut TestMap, kind: u8, spell: u32| {
        let guid = fixture.spawn_gameobject(|object| object.go_type = kind);
        let Some(Entity::GameObject(object)) = fixture.map().sim.map.remove(guid) else {
            panic!("the object was just spawned");
        };
        fixture.map().book_loading_object(guid, Some(caster));
        fixture.map().sim.go_spell.insert(guid, spell);
        object
    };
    let trap = loading(&mut fixture, go_type::TRAP, FLAMESTRIKE);
    let portal = loading(&mut fixture, go_type::SUMMONING_RITUAL, FLAMESTRIKE);
    let chest = loading(&mut fixture, go_type::CHEST, FLAMESTRIKE);
    let other = loading(&mut fixture, go_type::SPELLCASTER, CONSECRATION);
    fixture
        .map()
        .sim
        .object_slots
        .insert(caster, [Some(trap.guid), None, None, None]);
    let pending = cast_state::PendingCast {
        spell: FLAMESTRIKE,
        target: caster,
        cost: 0,
        complete_at: tokio::time::Instant::now() + std::time::Duration::from_secs(3),
        item: None,
        item_target: None,
        pushbacks: 0,
        cast_ms: 3_000,
        dest: Some(DEST),
        source: None,
        target_mask: 0,
        channel_only: false,
        pet_cast: false,
        do_not_proc: false,
        hide_in_combat_log: false,
        ignore_hit: false,
        ignore_costs: false,
        ignore_cooldowns: false,
        triggered_by: None,
    };
    fixture.map().sim.cast.pending.insert(caster, pending);

    // Act — the cast is interrupted, then the loads land.
    fixture.map().interrupt_pending_cast(caster);
    assert_eq!(
        fixture.map().sim.object_slots.get(&caster).copied(),
        Some([None, None, None, None]),
        "the slot booked for the loading trap is freed at once"
    );
    let guids = [trap.guid, portal.guid, chest.guid, other.guid];
    for object in [trap, portal, chest, other] {
        fixture.map().finish_temp_object(object, None, Some(caster));
    }

    // Assert
    let present =
        |fixture: &mut TestMap, guid: ObjectGuid| fixture.map().sim.map.get(guid).is_some();
    let [trap, portal, chest, other] = guids;
    assert!(!present(&mut fixture, trap), "the slot's trap never lands");
    assert!(
        !present(&mut fixture, portal),
        "the ritual's portal never lands"
    );
    assert!(
        present(&mut fixture, chest),
        "a trans-door chest was never the caster's to remove"
    );
    assert!(present(&mut fixture, other), "another spell's object lands");
}

/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC`.
const SCRIPT_AOE_AT_DEST: u32 = 8;
/// A faction template the tests that need an ally give both the caster's race and the creature.
const FRIENDLY_FACTION: u32 = 35;

/// Lays every persistent-area slot of `spell` from `caster` at [`DEST`], straight through the
/// effect handler (no cast, so no cast-time target check stands in front of the object's own).
fn lay(fixture: &mut TestMap, caster: ObjectGuid, spell: u32) {
    let template = fixture
        .map()
        .sim
        .spell_store
        .get(spell)
        .cloned()
        .expect("the spell is loaded");
    let mut center = fixture
        .map()
        .sim
        .map
        .get(caster)
        .map(Entity::position)
        .expect("the caster is on the map");
    (center.x, center.y, center.z) = DEST;
    for slot in 0..spells::MAX_EFFECT_INDEX {
        if template.effect.get(slot).copied() == Some(EFFECT_PERSISTENT_AREA_AURA) {
            fixture
                .map()
                .spawn_persistent_area(caster, &template, caster, slot, center);
        }
    }
}

/// One map update of the ground objects, a moment after they were laid.
fn visit(fixture: &mut TestMap) {
    fixture
        .map()
        .tick_persistent_areas(tokio::time::Instant::now() + std::time::Duration::from_millis(100));
}

/// A creature of `entry` and `faction` standing at [`DEST`] (offset by `dx`), inside the area.
fn creature_at(fixture: &mut TestMap, entry: u32, faction: u32, dx: f32) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.entry = entry;
        creature.level = 60;
        creature.faction = faction;
        creature.max_health = 5_000;
        creature.health = 5_000;
        creature.combat_reach = 0.0;
        creature.position.x = DEST.0 + dx;
        creature.position.y = DEST.1 + 1.0;
        creature.position.z = DEST.2;
    })
}

/// A spell with `spell_script_target` rows reaches exactly the listed living entries, whatever
/// their relation to the caster — the rows replace the polarity check outright.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:210-251, the `sSpellScriptTargetStorage` arm and the `else if` polarity arm it replaces)
#[tokio::test]
async fn a_script_targeted_ground_aura_reaches_only_its_listed_entries() {
    const SCRIPTED: u32 = 9_910;
    const LISTED: u32 = 4_242;
    let scripted = ground_spell(SCRIPTED, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    let mut fixture = fixture_with_dbc(Some(scripted.clone()), |dbc| {
        dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
        dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
    });
    fixture.map().sim.spell_store = std::sync::Arc::new(
        spells::SpellStore::from_templates([scripted]).with_script_targets([(
            SCRIPTED,
            spells::ScriptTarget {
                kind: 1,
                target_entry: LISTED,
                inverse_effect_mask: 0,
            },
        )]),
    );
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
    });
    let listed_friend = creature_at(&mut fixture, LISTED, FRIENDLY_FACTION, 0.0);
    assert!(
        !fixture.map().can_attack_spell(caster, listed_friend, true),
        "the listed creature is the caster's ally"
    );
    let unlisted_foe = creature_at(&mut fixture, 4_243, HOSTILE_FACTION, 1.0);

    lay(&mut fixture, caster, SCRIPTED);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, listed_friend, SCRIPTED),
        Some(0b1),
        "the listed entry is reached, friendly or not"
    );
    assert_eq!(
        holder_mask(&mut fixture, unlisted_foe, SCRIPTED),
        None,
        "an enemy the rows do not list is not"
    );
}

/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC` has no polarity: a harmful ground aura on it reaches a
/// friendly creature too, where the same aura on an enemy enumerator spares it.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:237-251, "This condition is only needed due to missing neutral spell type")
#[tokio::test]
async fn a_script_aoe_ground_aura_skips_the_polarity_check() {
    const NEUTRAL: u32 = 9_912;
    // The caster's race and the creature share one faction template, so they are allies.
    let mut fixture = fixture_with_dbc(
        Some(ground_spell(NEUTRAL, 0, SCRIPT_AOE_AT_DEST, 0)),
        |dbc| {
            dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
            dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
        },
    );
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
    });
    let friend = creature_at(&mut fixture, 4_242, FRIENDLY_FACTION, 0.0);

    lay(&mut fixture, caster, NEUTRAL);
    lay(&mut fixture, caster, BLIZZARD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, friend, NEUTRAL),
        Some(0b1),
        "the neutral enumerator reaches the friendly creature"
    );
    assert_eq!(
        holder_mask(&mut fixture, friend, BLIZZARD),
        None,
        "an enemy enumerator spares it"
    );
}

/// `SPELL_ATTR_EX3_ONLY_ON_PLAYER` keeps a ground aura off every creature.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:256-257)
#[tokio::test]
async fn a_players_only_ground_aura_spares_creatures() {
    const PLAYERS_ONLY: u32 = 9_911;
    /// `SPELL_ATTR_EX3_ONLY_ON_PLAYER`. upstream: SpellDefines.h:146.
    const ONLY_ON_PLAYER: u32 = 0x0000_0100;
    let mut spell = ground_spell(PLAYERS_ONLY, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.attributes_ex3 |= ONLY_ON_PLAYER;
    let mut fixture = fixture_with(Some(spell));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);

    lay(&mut fixture, caster, PLAYERS_ONLY);
    lay(&mut fixture, caster, BLIZZARD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, foe, PLAYERS_ONLY),
        None,
        "a players-only ground aura spares the creature"
    );
    assert_eq!(
        holder_mask(&mut fixture, foe, BLIZZARD),
        Some(0b1),
        "which an ordinary one reaches"
    );
}

/// A wall between the ground point and a unit shelters it, unless the spell is
/// `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:264-265)
#[tokio::test]
async fn a_line_of_sight_ignoring_ground_aura_reaches_behind_a_wall() {
    const SEES_THROUGH: u32 = 9_913;
    /// `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`. upstream: SpellDefines.h:104.
    const IGNORE_LINE_OF_SIGHT: u32 = 0x0000_0004;
    // A wall in the x = 9 plane, between the ground point at x = 6 and the creature at x = 12.
    const WALL: [[(f32, f32, f32); 3]; 2] = [
        [(9.0, -5.0, -5.0), (9.0, 5.0, -5.0), (9.0, 5.0, 10.0)],
        [(9.0, -5.0, -5.0), (9.0, 5.0, 10.0), (9.0, -5.0, 10.0)],
    ];
    let mut spell = ground_spell(SEES_THROUGH, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.attributes_ex2 |= IGNORE_LINE_OF_SIGHT;
    let mut fixture = fixture_with(Some(spell)).with_los_occluders(&WALL);
    let caster = fixture.spawn_player(|player| player.level = 60);
    let sheltered = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 6.0);

    lay(&mut fixture, caster, SEES_THROUGH);
    lay(&mut fixture, caster, BLIZZARD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, sheltered, BLIZZARD),
        None,
        "the wall shelters the creature from an ordinary ground aura"
    );
    assert_eq!(
        holder_mask(&mut fixture, sheltered, SEES_THROUGH),
        Some(0b1),
        "but not from one that ignores line of sight"
    );
}

/// Immunity is judged per slot: a unit immune to Frost Trap Aura's snare (a state immunity to
/// `SPELL_AURA_MOD_DECREASE_SPEED`) is refused by the snare's object alone, and still takes the
/// trigger slot from the other.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:259-262, `IsImmuneToSpell(spellInfo, false, 1 << eff_index, caster) ||
/// IsImmuneToSpellEffect(spellInfo, eff_index, false)`)
#[tokio::test]
async fn an_immunity_to_one_slot_refuses_that_slots_object_alone() {
    const STATE_IMMUNE: u32 = 9_914;
    /// `SPELL_EFFECT_APPLY_AURA`.
    const EFFECT_APPLY_AURA: i32 = 6;
    /// `SPELL_AURA_STATE_IMMUNITY`.
    const AURA_STATE_IMMUNITY: u32 = 38;
    let mut immunity = spells::SpellTemplate::test_zeroed();
    immunity.id = STATE_IMMUNE;
    immunity.duration_index = DURATION_INDEX;
    immunity.effect = [EFFECT_APPLY_AURA, 0, 0];
    immunity.apply_aura = [AURA_STATE_IMMUNITY, 0, 0];
    immunity.misc_value = [
        i32::try_from(AURA_MOD_DECREASE_SPEED).expect("a small aura id"),
        0,
        0,
    ];
    immunity.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = fixture_with(Some(immunity.clone()));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    super::aura_state::apply_spell_auras(fixture.map(), foe, foe, &immunity, 0, 0b1);

    lay(&mut fixture, caster, FROST_TRAP_AURA);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, foe, FROST_TRAP_AURA),
        Some(0b10),
        "the snare slot is refused, the trigger slot still lands"
    );
}

/// The caster is a unit like any other to its own ground object: a friendly field it stands in
/// reaches it.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (no caster exclusion; the `target != i_check` term only spares the caster the GM skip)
#[tokio::test]
async fn a_friendly_ground_aura_reaches_its_own_caster() {
    const FIELD: u32 = 9_915;
    /// `SPELL_AURA_MOD_STAT`.
    const AURA_MOD_STAT: u32 = 29;
    let mut field = ground_spell(FIELD, 0, LOCATION_CASTER_DEST, 0);
    field.apply_aura = [AURA_MOD_STAT, 0, 0];
    field.amplitude = [0, 0, 0];
    assert!(
        spells::is_positive_effect_index(&field, 0),
        "the fixture field is a friendly slot"
    );
    let mut fixture = fixture_with(Some(field));
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        (player.position.x, player.position.y, player.position.z) = DEST;
    });

    lay(&mut fixture, caster, FIELD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, caster, FIELD),
        Some(0b1),
        "the caster standing in its own field holds it"
    );
}

/// A holder whose time is shorter than what a ground object of the same spell and slot has left is
/// stretched to the object's: a second Blizzard laid while the first still runs keeps a unit's
/// chill going for the second's full length — and the first one's end does not strip it, because
/// the second still affects the unit.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:280-284, `holder->SetAuraDuration(i_dynobject.GetDuration())`) and
/// classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:643-655,
/// `GetDynObject(GetId(), GetEffIndex(), GetTarget())` finding ANY such object)
#[tokio::test(start_paused = true)]
async fn a_later_ground_object_stretches_the_holder_and_keeps_it_past_the_first() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};
    let mut fixture = fixture();
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    let expiry = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .find(|aura| aura.spell == BLIZZARD)
            .and_then(|aura| aura.expires_at)
    };

    let start = Instant::now();
    lay(&mut fixture, caster, BLIZZARD);
    fixture.map().tick_persistent_areas(Instant::now());
    assert_eq!(
        expiry(&mut fixture),
        Some((start + Duration::from_secs(8)).into_std())
    );

    advance(Duration::from_secs(4)).await;
    let second = Instant::now();
    lay(&mut fixture, caster, BLIZZARD);
    fixture.map().tick_persistent_areas(Instant::now());
    assert_eq!(
        expiry(&mut fixture),
        Some((second + Duration::from_secs(8)).into_std()),
        "the second object stretched the holder to its own remaining time"
    );

    advance(Duration::from_secs(4)).await;
    fixture.map().tick_persistent_areas(Instant::now());
    assert_eq!(
        ground_objects(&mut fixture, BLIZZARD).len(),
        1,
        "the first object has expired"
    );
    assert_eq!(
        holder_mask(&mut fixture, foe, BLIZZARD),
        Some(0b1),
        "the second object still affects the unit, so it keeps the aura"
    );
}

/// A friendly `SPELL_AURA_MOD_STAT` field in slot 0 on `TARGET_LOCATION_CASTER_DEST`, school 1.
fn friendly_field(id: u32) -> spells::SpellTemplate {
    /// `SPELL_AURA_MOD_STAT`.
    const AURA_MOD_STAT: u32 = 29;
    let mut field = ground_spell(id, 0, LOCATION_CASTER_DEST, 0);
    field.apply_aura = [AURA_MOD_STAT, 0, 0];
    field.amplitude = [0, 0, 0];
    field
}

/// Registers `thrall` as charmed by `master`.
fn charm(fixture: &mut TestMap, master: ObjectGuid, thrall: ObjectGuid) {
    use crate::pets;
    let now = tokio::time::Instant::now();
    fixture.map().sim.controlled.insert(
        thrall,
        pets::Controlled {
            owner: master,
            command: pets::COMMAND_FOLLOW,
            react: pets::REACT_DEFENSIVE,
            spells: Vec::new(),
            autocast: Vec::new(),
            teach: Vec::new(),
            spells_disabled_until: now,
            next_follow_at: now,
            next_happiness_at: now,
            next_loyalty_at: now,
            next_focus_at: now,
            last_attack_command_at: None,
            stay_pos: None,
            mode_flags: pets::mode::DEFAULT,
            name_timestamp: 0,
            aspect: pets::Aspect::Charmed(pets::Charmed {
                original_faction: FRIENDLY_FACTION,
                possess: false,
                advertised: true,
                start_position: None,
            }),
        },
    );
}

/// The dynobject's `i_check` is its caster's OWNER (`GetOwner`, the creator field), never a
/// charmer: a creature a GM-mode player has charmed lays a friendly field, and the GM standing in
/// it is NOT spared the GM-mode skip, because the creature — not the player — is the object's
/// owner.
///
/// upstream: classic/src/game/Grids/GridNotifiers.h `DynamicObjectUpdater::DynamicObjectUpdater`
/// (:156-162, `i_check = caster->GetOwner()` else `caster`) and classic/src/game/Grids/
/// GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper` (:203-205, the GM skip)
#[tokio::test]
async fn a_charmed_casters_field_skips_its_gm_charmer() {
    const FIELD: u32 = 9_916;
    let mut fixture = fixture_with_dbc(Some(friendly_field(FIELD)), |dbc| {
        dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
        dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
    });
    let gm = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        (player.position.x, player.position.y, player.position.z) = DEST;
    });
    let thrall = creature_at(&mut fixture, 4_242, FRIENDLY_FACTION, 1.0);
    charm(&mut fixture, gm, thrall);
    fixture.map().sim.gm.mode.insert(gm);

    lay(&mut fixture, thrall, FIELD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, thrall, FIELD),
        Some(0b1),
        "the field reaches its caster"
    );
    assert_eq!(
        holder_mask(&mut fixture, gm, FIELD),
        None,
        "the GM-mode charmer is not the object's owner, so the GM skip applies to him"
    );
}

/// The dynobject judges immunity with `castOnSelf = false` whoever it reaches, so a creature whose
/// template is immune to a school is refused its OWN ground field of that school.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:259-262, `IsImmuneToSpell(spellInfo, false, …) || IsImmuneToSpellEffect(spellInfo, eff_index,
/// false)`) → classic/src/game/Entities/Creature.cpp `Creature::IsImmuneToSpell` (:1988-1995)
#[tokio::test]
async fn a_school_immune_creature_is_refused_its_own_ground_field() {
    const FIELD: u32 = 9_917;
    const ENTRY: u32 = 4_244;
    let mut fixture = fixture_with(Some(friendly_field(FIELD)));
    let caster = creature_at(&mut fixture, ENTRY, HOSTILE_FACTION, 0.0);
    fixture.map().sim.school_immunities =
        std::sync::Arc::new([(ENTRY, 1_u32 << 1)].into_iter().collect());

    lay(&mut fixture, caster, FIELD);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, caster, FIELD),
        None,
        "its template's holy immunity refuses its own holy field"
    );
}

/// Lays every persistent-area slot of `spell` from `caster` at `at`.
fn lay_at(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, at: (f32, f32, f32)) {
    let template = fixture
        .map()
        .sim
        .spell_store
        .get(spell)
        .cloned()
        .expect("the spell is loaded");
    let mut center = fixture
        .map()
        .sim
        .map
        .get(caster)
        .map(Entity::position)
        .expect("the caster is on the map");
    (center.x, center.y, center.z) = at;
    for slot in 0..spells::MAX_EFFECT_INDEX {
        if template.effect.get(slot).copied() == Some(EFFECT_PERSISTENT_AREA_AURA) {
            fixture
                .map()
                .spawn_persistent_area(caster, &template, caster, slot, center);
        }
    }
}

/// The per-tick amount of `unit`'s `spell` periodic aura from `caster`.
fn periodic_amount(
    fixture: &mut TestMap,
    unit: ObjectGuid,
    spell: u32,
    caster: ObjectGuid,
) -> Option<u32> {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .find(|aura| aura.spell == spell && aura.caster == caster)
        .and_then(|aura| aura.periodic.first().map(|&(_, value, ..)| value))
}

/// The cast rolls its effect value ONCE (`damage`), and the ground object hands that one value to
/// every unit it reaches: a ground damage aura with a wide die gives every enemy in one field the
/// same per-tick amount.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPersistentAA` (:2057,
/// `DynamicObject::Create(…, damage, m_currentBasePoints[eff_idx])`) and
/// classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper` (:274/:288,
/// `new PersistentAreaAura(…, &i_dynobject.GetDamage(), &i_dynobject.GetBasePoints(), …)`)
#[tokio::test]
async fn every_unit_in_one_field_takes_the_casts_one_roll() {
    const WIDE_DIE: u32 = 9_918;
    let mut spell = ground_spell(WIDE_DIE, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    spell.base_points = [0, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.die_sides = [100_000, 0, 0];
    let mut fixture = fixture_with(Some(spell));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foes = enemies_at(&mut fixture, 4, DEST);

    lay(&mut fixture, caster, WIDE_DIE);
    visit(&mut fixture);

    let amounts: Vec<Option<u32>> = foes
        .iter()
        .map(|&foe| periodic_amount(&mut fixture, foe, WIDE_DIE, caster))
        .collect();
    assert!(
        amounts.iter().all(Option::is_some),
        "every enemy holds the periodic damage: {amounts:?}"
    );
    assert!(
        amounts.windows(2).all(|pair| pair.first() == pair.get(1)),
        "one roll for the whole field: {amounts:?}"
    );
}

/// An object releasing a unit takes ITS slot off the shared holder and leaves the sibling slot's
/// aura on for the sibling's own object to release.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:636-664,
/// `RemoveSingleAuraFromSpellAuraHolder(GetHolder(), GetEffIndex(), …)`)
#[tokio::test]
async fn releasing_one_slots_object_leaves_the_siblings_slot_on() {
    let mut fixture = fixture();
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    lay(&mut fixture, caster, FROST_TRAP_AURA);
    visit(&mut fixture);
    assert_eq!(holder_mask(&mut fixture, foe, FROST_TRAP_AURA), Some(0b11));

    let snare = ground_objects(&mut fixture, FROST_TRAP_AURA)
        .into_iter()
        .find(|&(slot, _)| slot == 0)
        .map(|(_, guid)| guid)
        .expect("the snare slot's object");
    fixture.map().teardown_persistent_area(snare);

    assert_eq!(
        holder_mask(&mut fixture, foe, FROST_TRAP_AURA),
        Some(0b10),
        "the snare slot came off, the trigger slot stays"
    );
    assert!(
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .filter(|aura| aura.spell == FROST_TRAP_AURA)
            .all(|aura| !aura
                .modifiers
                .iter()
                .any(|&(kind, ..)| kind == AURA_MOD_DECREASE_SPEED)),
        "the snare's modifier is gone with its slot"
    );
}

/// Leaving one caster's field takes off only THAT caster's holder: a second mage's Blizzard the
/// unit still stands in keeps running on its own clock.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:636-664, the
/// removal is of the aura's own holder) over classic/src/game/Entities/Unit.cpp
/// `Unit::RemoveSingleAuraFromSpellAuraHolder`
#[tokio::test(start_paused = true)]
async fn leaving_one_casters_field_leaves_another_casters_holder_alone() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};
    let mut fixture = fixture();
    let first = fixture.spawn_player(|player| player.level = 60);
    let second = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 4.0);
    let applied_at = |fixture: &mut TestMap, caster: ObjectGuid| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .find(|aura| aura.spell == BLIZZARD && aura.caster == caster)
            .map(|aura| aura.applied_at)
    };

    lay_at(&mut fixture, first, BLIZZARD, DEST);
    lay_at(
        &mut fixture,
        second,
        BLIZZARD,
        (DEST.0 + 8.0, DEST.1, DEST.2),
    );
    fixture.map().tick_persistent_areas(Instant::now());
    let second_since = applied_at(&mut fixture, second);
    assert!(applied_at(&mut fixture, first).is_some());
    assert!(second_since.is_some());

    advance(Duration::from_secs(1)).await;
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
        creature.position.x = DEST.0 + 11.0;
    }
    fixture.map().tick_persistent_areas(Instant::now());

    assert_eq!(
        applied_at(&mut fixture, first),
        None,
        "out of the first field, its Blizzard is gone"
    );
    assert_eq!(
        applied_at(&mut fixture, second),
        second_since,
        "the second caster's Blizzard is the same holder, never dropped or rebuilt"
    );
}

/// A unit leaves a field only by walking out of its radius: one still standing in it that the
/// object's filter now refuses (a player turning GM) keeps the aura it holds.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:643-655, the
/// only `RemoveAffected` is on `GetDistance(dynObj, true, DIST_CALC_COMBAT_REACH) > GetRadius()`)
/// and classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper` (a refused
/// unit is merely not re-applied)
#[tokio::test]
async fn a_unit_refused_while_still_in_the_radius_keeps_its_aura() {
    const FIELD: u32 = 9_919;
    let mut fixture = fixture_with_dbc(Some(friendly_field(FIELD)), |dbc| {
        dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
        dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
    });
    let caster = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
    });
    let ally = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        (player.position.x, player.position.y, player.position.z) = DEST;
    });
    lay(&mut fixture, caster, FIELD);
    visit(&mut fixture);
    assert_eq!(holder_mask(&mut fixture, ally, FIELD), Some(0b1));

    fixture.map().sim.gm.mode.insert(ally);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, ally, FIELD),
        Some(0b1),
        "still inside the radius, the GM keeps the aura he already holds"
    );
}

/// Whom `unit` is swinging at, if anyone.
fn swinging_at(fixture: &mut TestMap, unit: ObjectGuid) -> Option<ObjectGuid> {
    fixture
        .map()
        .sim
        .melee
        .state
        .get(&unit)
        .map(|state| state.target)
}

/// A unit stepping into a hostile ground field is hit by the caster's spell on that first visit:
/// a seated creature stands up and turns on the caster, as any hostile spell hit makes it.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:295-299, `CasterHitTargetWithSpell(caster, target, spellInfo, false)` on the first visit) →
/// classic/src/game/Entities/Unit.cpp `Unit::CasterHitTargetWithSpell` (:6006-6042)
#[tokio::test]
async fn a_creature_entering_a_hostile_field_stands_and_engages_its_caster() {
    let mut fixture = fixture();
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
        creature.stand_state = 1;
    }

    lay(&mut fixture, caster, FROST_TRAP_AURA);
    visit(&mut fixture);

    assert_eq!(
        swinging_at(&mut fixture, foe),
        Some(caster),
        "the creature turns on the field's caster"
    );
    // The caster enters combat but his own auto-attack is his client's to start: the entry
    // engagement is `SetInCombatWithVictim`, never `Attack`. upstream: `CasterHitTargetWithSpell`.
    assert_eq!(
        swinging_at(&mut fixture, caster),
        None,
        "the caster does not start swinging"
    );
    assert!(
        matches!(
            fixture.map().sim.map.get(foe),
            Some(Entity::Creature(creature)) if creature.stand_state == 0
        ),
        "the seated creature stood up"
    );
}

/// A `SPELL_ATTR_EX2_NO_INITIAL_THREAT` ground field engages nobody on entry.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CasterHitTargetWithSpell` (:6010-6011)
#[tokio::test]
async fn a_no_initial_threat_field_engages_nobody_on_entry() {
    const QUIET: u32 = 9_920;
    let mut quiet = ground_spell(QUIET, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    quiet.attributes_ex2 |= spells::SPELL_ATTR_EX2_NO_INITIAL_THREAT;
    let mut fixture = fixture_with(Some(quiet));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);

    lay(&mut fixture, caster, QUIET);
    visit(&mut fixture);

    assert_eq!(holder_mask(&mut fixture, foe, QUIET), Some(0b1));
    assert_eq!(
        swinging_at(&mut fixture, foe),
        None,
        "the field's aura lands but its entry engages nobody"
    );
}

/// A channel's pushback shortens its ground objects and the auras they hold: a damaged
/// Hurricane-style channel's two objects each lose the pushback, and the one holder they share on
/// a unit loses it ONCE, both slots still on.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DelayedChannel` (:6875-6880) →
/// classic/src/game/Entities/DynamicObject.cpp `DynamicObject::Delay` (:159-195), with the
/// single-delay fix `docs/porting/UPSTREAM_BUGS.md` records
// UPSTREAM_BUGS.md (A pushed-back ground object drops its units instead of delaying their auras)
#[tokio::test(start_paused = true)]
async fn a_pushed_back_channel_shortens_its_ground_objects_and_their_holder_once() {
    use std::time::Duration;
    use tokio::time::Instant;
    /// `AURA_INTERRUPT_FLAG_DAMAGE_CHANNEL_DURATION`. upstream: SpellDefines.h.
    const DAMAGE_CHANNEL_DURATION: u32 = 0x4000;
    /// The first pushback's length. upstream: `Spell::GetNextDelayAtDamageMsTime` (1000 − 0×200).
    const FIRST_PUSHBACK: Duration = Duration::from_millis(1_000);
    const STORM: u32 = 9_921;
    let mut storm = hurricane();
    storm.id = STORM;
    storm.channel_interrupt_flags |= DAMAGE_CHANNEL_DURATION;
    let mut fixture = fixture_with(Some(storm));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    fixture.map().sim.cast.dests.insert(caster, DEST);
    cast_state::execute_cast(fixture.map(), caster, STORM, caster, 0, None, None, false);
    assert!(fixture.map().sim.cast.channels.contains_key(&caster));
    fixture.map().tick_persistent_areas(Instant::now());
    let holder_expiry = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .find(|aura| aura.spell == STORM)
            .and_then(|aura| aura.expires_at)
    };
    let objects_end = |fixture: &mut TestMap| -> Vec<Instant> {
        let mut ends: Vec<(usize, Instant)> = fixture
            .map()
            .sim
            .dynobj
            .persistent
            .values()
            .filter(|area| area.spell == STORM)
            .map(|area| (area.eff_index, area.ends_at))
            .collect();
        ends.sort_unstable_by_key(|&(slot, _)| slot);
        ends.into_iter().map(|(_, end)| end).collect()
    };
    let expiry_before = holder_expiry(&mut fixture).expect("the storm holds the foe");
    let ends_before = objects_end(&mut fixture);
    assert_eq!(ends_before.len(), 2);

    fixture
        .map()
        .spell_pushback(caster, foe, super::DamageKind::Direct, Instant::now());

    assert_eq!(
        objects_end(&mut fixture),
        ends_before
            .iter()
            .filter_map(|&end| end.checked_sub(FIRST_PUSHBACK))
            .collect::<Vec<_>>(),
        "each ground object lost the pushback"
    );
    assert_eq!(
        holder_expiry(&mut fixture),
        expiry_before.checked_sub(FIRST_PUSHBACK),
        "the shared holder lost it once"
    );
    assert_eq!(holder_mask(&mut fixture, foe, STORM), Some(0b11));
    assert!(
        fixture
            .map()
            .sim
            .dynobj
            .persistent
            .values()
            .filter(|area| area.spell == STORM)
            .all(|area| area.affected.contains(&foe)),
        "the unit stays affected by both objects"
    );
}

/// A channel's pushback shortens the holder it put on each unit it struck by the time the channel
/// lost: a damaged Drain-Life-style channel's periodic holder on its victim ends a pushback sooner.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::DelayedChannel` (:6866-6873, the
/// `m_UniqueTargetInfo` walk) → classic/src/game/Entities/Unit.cpp `Unit::DelaySpellAuraHolder`
/// (:5491-5510)
#[tokio::test(start_paused = true)]
async fn a_pushed_back_channel_shortens_the_holder_on_its_struck_unit() {
    use std::time::Duration;
    use tokio::time::Instant;
    /// `AURA_INTERRUPT_FLAG_DAMAGE_CHANNEL_DURATION`. upstream: SpellDefines.h.
    const DAMAGE_CHANNEL_DURATION: u32 = 0x4000;
    /// `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_ENEMY`.
    const EFFECT_APPLY_AURA: i32 = 6;
    const UNIT_ENEMY: u32 = 6;
    /// The first pushback's length. upstream: `Spell::GetNextDelayAtDamageMsTime` (1000 − 0×200).
    const FIRST_PUSHBACK: Duration = Duration::from_millis(1_000);
    const DRAIN: u32 = 9_922;
    let mut drain = spells::SpellTemplate::test_zeroed();
    drain.id = DRAIN;
    drain.school = 5;
    drain.duration_index = DURATION_INDEX;
    drain.attributes_ex = 0x4 | 0x4000;
    drain.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    drain.channel_interrupt_flags = DAMAGE_CHANNEL_DURATION;
    drain.effect = [EFFECT_APPLY_AURA, 0, 0];
    drain.implicit_target_a = [UNIT_ENEMY, 0, 0];
    drain.apply_aura = [AURA_PERIODIC_DAMAGE, 0, 0];
    drain.amplitude = [1_000, 0, 0];
    drain.base_points = [9, 0, 0];
    drain.base_dice = [1, 0, 0];
    let mut fixture = fixture_with(Some(drain));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    cast_state::execute_cast(fixture.map(), caster, DRAIN, foe, 0, None, None, false);
    assert!(fixture.map().sim.cast.channels.contains_key(&caster));
    let holder_expiry = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(foe)
            .iter()
            .find(|aura| aura.spell == DRAIN && aura.caster == caster)
            .and_then(|aura| aura.expires_at)
    };
    let expiry_before = holder_expiry(&mut fixture).expect("the drain holds the foe");

    fixture
        .map()
        .spell_pushback(caster, foe, super::DamageKind::Direct, Instant::now());

    assert_eq!(
        holder_expiry(&mut fixture),
        expiry_before.checked_sub(FIRST_PUSHBACK),
        "the victim's holder lost the time the channel lost"
    );
}

/// An aura script probe for the ground-object hooks: refuses the unit whose raw guid it holds and
/// counts the objects that ran out.
struct GroundProbe {
    refused: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ended: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl crate::scripts::AuraScript for GroundProbe {
    fn on_persistent_area_aura_end(&self, _ctx: &mut super::ScriptCtx<'_>, _object: ObjectGuid) {
        self.ended
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn on_persistent_area_aura_check_target(
        &self,
        _ctx: &mut super::ScriptCtx<'_>,
        _object: ObjectGuid,
        target: ObjectGuid,
    ) -> bool {
        target.raw() != self.refused.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A probed ground spell's fixture: the spell, its probe bound, and the probe's two readings.
fn probed_fixture(
    id: u32,
) -> (
    TestMap,
    std::sync::Arc<std::sync::atomic::AtomicU64>,
    std::sync::Arc<std::sync::atomic::AtomicU32>,
) {
    let refused = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let ended = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let fixture = fixture_with(Some(ground_spell(id, 0, ENEMY_AOE_AT_DYNOBJ, 0)))
        .with_aura_scripts([(
            id,
            Box::new(GroundProbe {
                refused: std::sync::Arc::clone(&refused),
                ended: std::sync::Arc::clone(&ended),
            }) as Box<dyn crate::scripts::AuraScript>,
        )]);
    (fixture, refused, ended)
}

/// A bound aura script decides, per unit, whether the spell's ground object may reach it.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:253-254, `if (!i_dynobject.OnPersistentAreaAuraCheckTarget(target)) return;`) →
/// classic/src/game/Entities/DynamicObject.cpp `DynamicObject::OnPersistentAreaAuraCheckTarget`
#[tokio::test]
async fn an_aura_script_can_keep_a_unit_out_of_a_ground_field() {
    const SCRIPTED: u32 = 9_922;
    let (mut fixture, refused, _) = probed_fixture(SCRIPTED);
    let caster = fixture.spawn_player(|player| player.level = 60);
    let [spared, struck] =
        <[ObjectGuid; 2]>::try_from(enemies_at(&mut fixture, 2, DEST)).expect("two enemies");
    refused.store(spared.raw(), std::sync::atomic::Ordering::Relaxed);

    lay(&mut fixture, caster, SCRIPTED);
    visit(&mut fixture);

    assert_eq!(
        holder_mask(&mut fixture, spared, SCRIPTED),
        None,
        "the script refused this unit"
    );
    assert_eq!(holder_mask(&mut fixture, struck, SCRIPTED), Some(0b1));
}

/// A bound aura script hears its ground object run out — once, on the object's own expiry, and not
/// when a cancel removes it.
///
/// upstream: classic/src/game/Entities/DynamicObject.cpp `DynamicObject::Update` (:145-150, the
/// `deleteThis` arm's `OnPersistentAreaAuraEnd()`), against `Unit::RemoveDynObject` (no hook)
#[tokio::test(start_paused = true)]
async fn an_aura_script_hears_its_ground_object_expire_but_not_a_cancel() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};
    const SCRIPTED: u32 = 9_923;
    let (mut fixture, _, ended) = probed_fixture(SCRIPTED);
    let caster = fixture.spawn_player(|player| player.level = 60);

    lay(&mut fixture, caster, SCRIPTED);
    fixture.map().remove_dyn_objects(caster, SCRIPTED);
    assert_eq!(
        ended.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "a cancelled object is not an expiry"
    );

    lay(&mut fixture, caster, SCRIPTED);
    advance(Duration::from_secs(9)).await;
    fixture.map().tick_persistent_areas(Instant::now());
    fixture.map().tick_persistent_areas(Instant::now());
    assert_eq!(
        ended.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "the expired object told its script once"
    );
}

/// What a [`SlotHookProbe`] heard: `Ok(())` per `on_apply`, `Err(mode)` per `on_remove`.
type SlotHookLog =
    std::sync::Arc<parking_lot::Mutex<Vec<Result<(), crate::scripts::AuraRemoveMode>>>>;

/// An aura script probe that logs every apply and removal its aura hears.
struct SlotHookProbe {
    log: SlotHookLog,
}

impl crate::scripts::AuraScript for SlotHookProbe {
    fn on_apply(&self, _ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        self.log.lock().push(Ok(()));
    }

    fn on_remove(
        &self,
        _ctx: &mut super::ScriptCtx<'_>,
        _caster: ObjectGuid,
        mode: crate::scripts::AuraRemoveMode,
        _eff_index: usize,
    ) {
        self.log.lock().push(Err(mode));
    }
}

/// Frost Trap Aura with a [`SlotHookProbe`] bound, a caster and a foe standing in the trap, the
/// trap laid and visited once.
fn probed_frost_trap() -> (TestMap, ObjectGuid, SlotHookLog) {
    let log: SlotHookLog = std::sync::Arc::default();
    let mut fixture = fixture().with_aura_scripts([(
        FROST_TRAP_AURA,
        Box::new(SlotHookProbe {
            log: std::sync::Arc::clone(&log),
        }) as Box<dyn crate::scripts::AuraScript>,
    )]);
    let caster = fixture.spawn_player(|player| player.level = 60);
    let foe = creature_at(&mut fixture, 4_242, HOSTILE_FACTION, 0.0);
    lay(&mut fixture, caster, FROST_TRAP_AURA);
    visit(&mut fixture);
    assert_eq!(holder_mask(&mut fixture, foe, FROST_TRAP_AURA), Some(0b11));
    (fixture, foe, log)
}

/// Each `Aura` a ground object puts on a shared holder is applied — and, as each object lets go,
/// removed — through its own `OnApply`: Frost Trap Aura's two objects raise two applies on the
/// one holder, and tearing them down one at a time raises one `EXPIRE` removal each, the first
/// while the holder still stands.
///
/// upstream: classic/src/game/Grids/GridNotifiersImpl.h `DynamicObjectUpdater::VisitHelper`
/// (:272-278, `Aur->ApplyModifier(true, true)`) and classic/src/game/Spells/SpellAuras.cpp
/// `PersistentAreaAura::Update` (:636-664, `AURA_REMOVE_BY_EXPIRE` once the object is gone) →
/// `Unit::RemoveSingleAuraFromSpellAuraHolder` → `Aura::ApplyModifier` (:676-691, `OnApply`)
#[tokio::test]
async fn each_ground_slot_on_a_shared_holder_runs_its_own_apply_and_remove_hooks() {
    use crate::scripts::AuraRemoveMode;
    let (mut fixture, foe, log) = probed_frost_trap();
    assert_eq!(
        *log.lock(),
        vec![Ok(()), Ok(())],
        "both slots' auras were applied"
    );

    let objects = ground_objects(&mut fixture, FROST_TRAP_AURA);
    for (_, object) in objects {
        fixture.map().teardown_persistent_area(object);
    }

    assert_eq!(holder_mask(&mut fixture, foe, FROST_TRAP_AURA), None);
    assert_eq!(
        *log.lock(),
        vec![
            Ok(()),
            Ok(()),
            Err(AuraRemoveMode::Expire),
            Err(AuraRemoveMode::Expire)
        ],
        "each slot's aura was removed once, as its object ran out"
    );
}

/// A unit walking out of a field loses each slot's aura with `AURA_REMOVE_BY_DEFAULT`.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `PersistentAreaAura::Update` (:647-650,
/// `removeMode = AURA_REMOVE_BY_DEFAULT` for a target out of range)
#[tokio::test]
async fn a_unit_leaving_a_field_hears_each_slot_removed_by_default() {
    use crate::scripts::AuraRemoveMode;
    let (mut fixture, foe, log) = probed_frost_trap();
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(foe) {
        creature.position.x = DEST.0 + 100.0;
    }

    visit(&mut fixture);

    assert_eq!(holder_mask(&mut fixture, foe, FROST_TRAP_AURA), None);
    assert_eq!(
        *log.lock(),
        vec![
            Ok(()),
            Ok(()),
            Err(AuraRemoveMode::Default),
            Err(AuraRemoveMode::Default)
        ],
        "each slot's aura was removed once, by default"
    );
}

/// A 100% fire reflector on `holder`.
fn hold_fire_reflector(fixture: &mut TestMap, holder: ObjectGuid) {
    let mut reflector = spells::SpellTemplate::test_zeroed();
    reflector.id = 23_097;
    reflector.effect = [6, 0, 0];
    reflector.apply_aura = [crate::auras::AURA_REFLECT_SPELLS_SCHOOL, 0, 0];
    reflector.misc_value = [1 << 2, 0, 0];
    fixture.map().sim.aura.book.apply(
        &crate::auras::Application {
            effect_mask: spells::ALL_EFFECTS,
            target: holder,
            caster: holder,
            spell: &reflector,
            positive: true,
            duration_ms: 60_000,
            rolled: [
                (crate::auras::AURA_REFLECT_SPELLS_SCHOOL, 100),
                (0, 0),
                (0, 0),
            ],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        std::time::Instant::now(),
    );
}

/// How long after `cast_at` the landing queued for `unit` is due, in milliseconds.
fn landing_ms(fixture: &mut TestMap, unit: ObjectGuid, cast_at: tokio::time::Instant) -> u128 {
    fixture
        .map()
        .sim
        .cast
        .landings
        .iter()
        .find(|landing| landing.struck == unit)
        .map(|landing| landing.lands_at)
        .expect("the entry is in the air")
        .saturating_duration_since(cast_at)
        .as_millis()
}

/// An executionless entry that rolled a reflect turns round like any other: `AddUnitTarget` set its
/// `procReflect`, so `handle_delayed` gives it half its flight again, and the cast's finish waits
/// for that. Its neighbour, which rolled a hit, is due after its flight alone.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:1007-1009, with the
/// executionless strip of :953-957 leaving the entry in place), `Spell::handle_delayed`
/// (:3400-3406); `UPSTREAM_BUGS.md` (A reflected projectile comes back instantly)
#[tokio::test]
async fn an_executionless_reflector_holds_the_finish_for_the_return_flight() {
    const LOBBED: u32 = 9_902;
    let mut lobbed = ground_spell(LOBBED, 0, ENEMY_AOE_AT_DYNOBJ, 0);
    lobbed.school = 2;
    lobbed.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    lobbed.speed = 10.0;
    let mut fixture = fixture_with(Some(lobbed));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let [reflector, plain]: [ObjectGuid; 2] = enemies_at(&mut fixture, 2, (20.0, 0.0, 0.0))
        .try_into()
        .expect("two enemies");
    hold_fire_reflector(&mut fixture, reflector);
    fixture
        .map()
        .sim
        .cast
        .dests
        .insert(caster, (20.0, 0.0, 0.0));
    let cast_at = tokio::time::Instant::now();

    cast_state::execute_cast(fixture.map(), caster, LOBBED, caster, 0, None, None, false);

    let out_and_back = landing_ms(&mut fixture, reflector, cast_at);
    assert!(
        (2_990..=3_020).contains(&out_and_back),
        "20 yd out at 10 yd/s, then half that again, got {out_and_back} ms"
    );
    let flight = landing_ms(&mut fixture, plain, cast_at);
    assert!(
        (2_090..=2_120).contains(&flight),
        "the neighbour is due after its flight, got {flight} ms"
    );
}

/// A projectile-speed channel-only cast's masked-out entry turns round at a reflector as well: only
/// a spell ignoring the caster and target restrictions reaches the reflect roll with no effect
/// left, and its finish then waits for the return flight.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:900, :1007-1009),
/// `Spell::handle_delayed` (:3400-3406), classic/src/game/Entities/Unit.cpp
/// `Unit::SpellHitResult` (:2913-2922)
#[tokio::test]
async fn a_channel_only_entry_that_reflected_flies_back() {
    const RITE: u32 = 9_903;
    /// `SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS`.
    const IGNORE_RESTRICTIONS: u32 = 0x1000_0000;
    let mut rite = spells::SpellTemplate::test_zeroed();
    rite.id = RITE;
    rite.school = 2;
    rite.dmg_class = spells::DAMAGE_CLASS_MAGIC;
    rite.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    rite.implicit_target_a = [6, 0, 0];
    rite.attributes_ex3 = IGNORE_RESTRICTIONS | spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    rite.speed = 10.0;
    let mut fixture = fixture_with(Some(rite));
    let caster = fixture.spawn_player(|player| player.level = 60);
    let [reflector]: [ObjectGuid; 1] = enemies_at(&mut fixture, 1, (20.0, 0.0, 0.0))
        .try_into()
        .expect("one enemy");
    hold_fire_reflector(&mut fixture, reflector);
    fixture.map().sim.cast.next_channel_only = true;
    cast_state::mark_next_cast_at_unit(fixture.map());
    let cast_at = tokio::time::Instant::now();

    cast_state::execute_cast(fixture.map(), caster, RITE, reflector, 0, None, None, true);

    let out_and_back = landing_ms(&mut fixture, reflector, cast_at);
    assert!(
        (2_990..=3_020).contains(&out_and_back),
        "20 yd out at 10 yd/s, then half that again, got {out_and_back} ms"
    );
}
