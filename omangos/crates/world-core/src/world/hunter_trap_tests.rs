//! Hunter traps: a summoned `GAMEOBJECT_TYPE_TRAP` springs on any unit its OWNER can attack — a
//! creature as surely as a player — and its trap spell is cast through the owner as the unit
//! caster with the trap object as the casting object. The owner's level, bonuses, hit roll,
//! threat, combat and procs ride the cast; the trap's spot is where its source-location sweep is
//! centred and its line of sight is drawn from; a ground (dest) effect lands on the unit that
//! sprang it.
//!
//! The templates are the 1.12 `spell_template` / `gameobject_template` rows (Freezing Trap 2561 →
//! 3355, Immolation Trap 164638 → 13797, Explosive Trap 164839 → 13812, Frost Trap 164639 →
//! 13810), each with `SPELL_ATTR_EX3_NO_AVOIDANCE` added so a magic hit roll cannot make a pin
//! flaky.
//!
//! upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_READY` trap arm,
//! :432-509), `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`, :1576-1611), `GameObject::CastSpell`
//! (:2628-2665) over classic/src/game/Spells/Spell.cpp `Spell::SetFakeCaster`,
//! `Spell::GetCastingObject` (:7387-7397) and `Spell::PrepareMasksForProcSystem` (:869-872)

use super::harness::TestMap;
use super::{cast_state, prepare_masks_for_proc_system};
use crate::entities::{self, Entity, Position};
use crate::spells;
use shared::ObjectGuid;
use tokio::time::Instant;

/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_PERSISTENT_AREA_AURA`.
const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `TARGET_UNIT_ENEMY`.
const TARGET_UNIT_ENEMY: u32 = 6;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
const ENEMY_AOE_AT_SRC_LOC: u32 = 15;
/// `TARGET_LOCATION_CASTER_SRC`.
const LOCATION_CASTER_SRC: u32 = 22;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DYNOBJ_LOC`.
const ENEMY_AOE_AT_DYNOBJ_LOC: u32 = 28;
/// `TARGET_FLAG_DEST_LOCATION`.
const TARGET_FLAG_DEST_LOCATION: u32 = 0x40;
/// `SpellRadius.dbc` 13: 10 yards.
const RADIUS_10_YD: u32 = 13;
/// A `SpellDuration.dbc` row the fixture registers for every trap spell.
const DURATION_INDEX: u32 = 8;
/// `SpellFamilyName` `SPELLFAMILY_HUNTER`.
const FAMILY_HUNTER: u32 = 9;
/// `SPELL_DAMAGE_CLASS_MAGIC`.
const DMG_CLASS_MAGIC: u8 = 1;

/// `gameobject_template` entries.
const GO_FREEZING_TRAP: u32 = 2_561;
const GO_IMMOLATION_TRAP: u32 = 164_638;
const GO_FROST_TRAP: u32 = 164_639;
const GO_EXPLOSIVE_TRAP: u32 = 164_839;

/// Trap effect spells.
const FREEZING_TRAP_EFFECT: u32 = 3_355;
const IMMOLATION_TRAP_EFFECT: u32 = 13_797;
const FROST_TRAP_AURA: u32 = 13_810;
const EXPLOSIVE_TRAP_EFFECT: u32 = 13_812;
/// Entrapment (Rank 3) and the root it procs.
const ENTRAPMENT: u32 = 19_388;
const ENTRAPMENT_ROOT: u32 = 19_185;

/// A hostile creature faction.
const HOSTILE_FACTION: u32 = 21;
/// A faction template friendly to the human hunter's own.
const FRIENDLY_FACTION: u32 = 35;

/// Basic Campfire (31442): a TRAP whose `triggerOn` (`CustomData1`) is 1 — it springs on a unit
/// it may assist — casting Cozy Fire (7353) within its 10 yd diameter.
const GO_BASIC_CAMPFIRE: u32 = 31_442;
const COZY_FIRE: u32 = 7_353;

/// Writes the effect columns of one slot.
fn slot(spell: &mut spells::SpellTemplate, index: usize, effect: i32, a: u32, b: u32) {
    if let Some(cell) = spell.effect.get_mut(index) {
        *cell = effect;
    }
    if let Some(cell) = spell.implicit_target_a.get_mut(index) {
        *cell = a;
    }
    if let Some(cell) = spell.implicit_target_b.get_mut(index) {
        *cell = b;
    }
}

/// The shared columns of a hunter trap-effect row.
fn trap_effect(id: u32, school: u8, family_flags: u64) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.school = school;
    spell.family_name = FAMILY_HUNTER;
    spell.family_flags = family_flags;
    spell.dmg_class = DMG_CLASS_MAGIC;
    spell.duration_index = DURATION_INDEX;
    spell.proc_chance = 101;
    spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    spell
}

/// Freezing Trap Effect (3355): a stun on the unit that sprang it.
fn freezing_trap_effect() -> spells::SpellTemplate {
    let mut spell = trap_effect(FREEZING_TRAP_EFFECT, 4, 0x8);
    spell.attributes = 0x4000_0000;
    spell.attributes_ex = 0x0004_0000;
    spell.range_index = 7;
    spell.mechanic = 13;
    slot(&mut spell, 0, EFFECT_APPLY_AURA, TARGET_UNIT_ENEMY, 0);
    spell.apply_aura = [12, 0, 0];
    spell.base_points = [-1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.die_sides = [1, 0, 0];
    spell
}

/// Immolation Trap Effect (13797): a 3 s fire `DoT` on the unit that sprang it.
fn immolation_trap_effect() -> spells::SpellTemplate {
    let mut spell = trap_effect(IMMOLATION_TRAP_EFFECT, 2, 0x4);
    spell.range_index = 7;
    slot(&mut spell, 0, EFFECT_APPLY_AURA, TARGET_UNIT_ENEMY, 0);
    spell.apply_aura = [3, 0, 0];
    spell.base_points = [20, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.die_sides = [1, 0, 0];
    spell.amplitude = [3_000, 0, 0];
    spell
}

/// Explosive Trap Effect (13812): fire damage swept around the trap (`TARGET_LOCATION_CASTER_SRC`
/// / `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`), and a burning ground aura at the destination.
fn explosive_trap_effect() -> spells::SpellTemplate {
    let mut spell = trap_effect(EXPLOSIVE_TRAP_EFFECT, 2, 0x4);
    spell.attributes_ex = 136;
    spell.attributes_ex3 |= 64;
    spell.targets = TARGET_FLAG_DEST_LOCATION;
    spell.range_index = 1;
    slot(
        &mut spell,
        0,
        EFFECT_SCHOOL_DAMAGE,
        LOCATION_CASTER_SRC,
        ENEMY_AOE_AT_SRC_LOC,
    );
    slot(
        &mut spell,
        1,
        EFFECT_PERSISTENT_AREA_AURA,
        ENEMY_AOE_AT_DYNOBJ_LOC,
        0,
    );
    spell.radius_index = [RADIUS_10_YD, RADIUS_10_YD, 0];
    spell.apply_aura = [0, 3, 0];
    spell.base_points = [99, 14, 0];
    spell.base_dice = [1, 1, 0];
    spell.die_sides = [31, 1, 0];
    spell.amplitude = [0, 2_000, 0];
    spell
}

/// Frost Trap Aura (13810): the snare and its trigger, two ground auras at the destination.
fn frost_trap_aura() -> spells::SpellTemplate {
    let mut spell = trap_effect(FROST_TRAP_AURA, 4, 0x10);
    spell.attributes_ex = 136;
    spell.attributes_ex2 = 0x1000_0000;
    spell.targets = TARGET_FLAG_DEST_LOCATION;
    spell.range_index = 1;
    spell.mechanic = 11;
    slot(
        &mut spell,
        0,
        EFFECT_PERSISTENT_AREA_AURA,
        ENEMY_AOE_AT_DYNOBJ_LOC,
        0,
    );
    slot(
        &mut spell,
        1,
        EFFECT_PERSISTENT_AREA_AURA,
        ENEMY_AOE_AT_DYNOBJ_LOC,
        0,
    );
    spell.radius_index = [RADIUS_10_YD, RADIUS_10_YD, 0];
    spell.apply_aura = [33, 23, 0];
    spell.base_points = [-61, 0, 0];
    spell.base_dice = [1, 1, 0];
    spell.die_sides = [1, 0, 0];
    spell.amplitude = [0, 2_000, 0];
    spell.effect_trigger_spell = [0, 18_350, 0];
    spell
}

/// Entrapment (Rank 3, 19388): a passive `SPELL_AURA_PROC_TRIGGER_SPELL` keyed on
/// `PROC_FLAG_ON_TRAP_ACTIVATION` alone, triggering the root. Its 15% chance is made certain here
/// so the pin is deterministic.
fn entrapment() -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = ENTRAPMENT;
    spell.attributes = 464;
    spell.family_name = FAMILY_HUNTER;
    spell.duration_index = 0;
    spell.proc_flags = 0x0020_0000;
    spell.proc_chance = 100;
    slot(&mut spell, 0, EFFECT_APPLY_AURA, TARGET_UNIT_CASTER, 0);
    spell.apply_aura = [42, 0, 0];
    spell.base_points = [-1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.die_sides = [1, 0, 0];
    spell.effect_trigger_spell = [ENTRAPMENT_ROOT, 0, 0];
    spell
}

/// Entrapment's root (19185).
fn entrapment_root() -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = ENTRAPMENT_ROOT;
    spell.attributes_ex = 136;
    spell.dmg_class = DMG_CLASS_MAGIC;
    spell.range_index = 13;
    spell.duration_index = DURATION_INDEX;
    spell.mechanic = 7;
    spell.proc_chance = 101;
    spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    slot(&mut spell, 0, EFFECT_APPLY_AURA, TARGET_UNIT_ENEMY, 0);
    spell.apply_aura = [26, 0, 0];
    spell
}

/// Cozy Fire (7353): +4 Spirit for the owner's friends around the campfire
/// (`TARGET_LOCATION_CASTER_SRC` / `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC`, 10 yd).
fn cozy_fire() -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = COZY_FIRE;
    spell.attributes = 256;
    spell.attributes_ex = 3_072;
    spell.range_index = 1;
    spell.duration_index = DURATION_INDEX;
    slot(&mut spell, 0, EFFECT_APPLY_AURA, LOCATION_CASTER_SRC, 30);
    spell.radius_index = [RADIUS_10_YD, 0, 0];
    spell.apply_aura = [29, 0, 0];
    spell.misc_value = [4, 0, 0];
    spell.base_points = [3, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.die_sides = [1, 0, 0];
    spell
}

fn fixture() -> TestMap {
    fixture_with_dbc(|_| {})
}

/// [`fixture`], with `more` added to its DBC rows.
fn fixture_with_dbc(more: impl FnOnce(&mut dbc::Dbc)) -> TestMap {
    TestMap::new()
        .with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_10_YD, 10.0);
            dbc.spell_durations.rows.push(
                wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                    id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(
                        DURATION_INDEX,
                    ),
                    duration: 15_000,
                    duration_per_level: 0,
                    max_duration: 15_000,
                },
            );
            more(dbc);
        })
        .with_spells([
            freezing_trap_effect(),
            immolation_trap_effect(),
            explosive_trap_effect(),
            frost_trap_aura(),
            entrapment(),
            entrapment_root(),
            cozy_fire(),
        ])
}

/// A level-60 hunter standing at `(x, 0, 0)`.
fn hunter_at(fixture: &mut TestMap, x: f32) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.class = 3;
        player.unit_flags |= entities::UNIT_FLAG_PVP;
        player.position.x = x;
    })
}

/// A hostile level-50 creature standing at `(x, 0, 0)`.
fn creature_at(fixture: &mut TestMap, x: f32) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.level = 50;
        creature.faction = HOSTILE_FACTION;
        creature.max_health = 50_000;
        creature.health = 50_000;
        creature.combat_reach = 0.0;
        creature.position.x = x;
    })
}

/// The hunter's summoned trap of `entry` at the origin, casting `spell`: the 1.12 trap row —
/// `lockId` 12 (so the 5 yd diameter is the radius), one charge, no cooldown.
fn lay_trap(fixture: &mut TestMap, hunter: ObjectGuid, entry: u32, spell: u32) -> ObjectGuid {
    let trap = fixture.summon_gameobject(|object| {
        object.entry = entry;
        object.go_type = entities::go_type::TRAP;
        object.faction = 2;
        object.data[0] = 12;
        object.data[2] = 5;
        object.data[3] = spell;
        object.data[4] = 1;
        object.data[9] = 1;
    });
    fixture.map().sim.go_summoner.insert(trap, hunter);
    trap
}

/// The caster of `unit`'s `spell` aura, if it holds one.
fn aura_caster(fixture: &mut TestMap, unit: ObjectGuid, spell: u32) -> Option<ObjectGuid> {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .find(|aura| aura.spell == spell)
        .map(|aura| aura.caster)
}

fn health(fixture: &mut TestMap, unit: ObjectGuid) -> u32 {
    fixture.map().sim.map.get(unit).map_or(0, Entity::health)
}

/// A hunter's Freezing Trap laid against mobs springs on the creature that walks into it, and
/// the stun is the HUNTER's: the trap's owner is the unit caster of the trap spell. Before this,
/// the scan walked player sessions only, so a trap never fired on a creature at all.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_READY` trap arm,
/// `AnyUnfriendlyUnitInObjectRangeCheck` over every unit) → `GameObject::Use` (`TRAP`, the
/// `owner ? owner : user` caster)
#[tokio::test]
async fn a_hunters_freezing_trap_springs_on_a_creature_and_stuns_it_as_the_hunter() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let trap = lay_trap(&mut fixture, hunter, GO_FREEZING_TRAP, FREEZING_TRAP_EFFECT);
    let mob = creature_at(&mut fixture, 1.0);

    fixture.map().process_traps(Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, mob, FREEZING_TRAP_EFFECT),
        Some(hunter),
        "the creature that sprang the trap holds the hunter's Freezing Trap stun"
    );
    assert!(
        fixture.map().sim.map.get(trap).is_none()
            || fixture
                .map()
                .sim
                .respawn
                .pending_go_despawns
                .iter()
                .any(|&(_, object)| object == trap),
        "the one-charge trap is spent"
    );
}

/// A creature outside the trap's 5 yd radius does not spring it, nor does one the hunter
/// cannot attack.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`lockId == 12` → the
/// diameter as radius) over `AnyUnfriendlyUnitInObjectRangeCheck` (`CanAttackSpell` via
/// `GameObject::CanAttackSpell` → the owner's)
#[tokio::test]
async fn a_hunters_trap_ignores_units_out_of_reach_or_not_attackable() {
    let mut fixture = fixture_with_dbc(|dbc| {
        dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
        dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
    });
    let hunter = hunter_at(&mut fixture, 20.0);
    let trap = lay_trap(&mut fixture, hunter, GO_FREEZING_TRAP, FREEZING_TRAP_EFFECT);
    let far = creature_at(&mut fixture, 7.0);
    let friend = fixture.spawn_creature(|creature| {
        creature.faction = FRIENDLY_FACTION;
        creature.combat_reach = 0.0;
        creature.position.x = 1.0;
    });
    assert!(
        !fixture.map().can_attack_spell(hunter, friend, false),
        "control: the hunter may not attack his ally"
    );

    fixture.map().process_traps(Instant::now());

    assert_eq!(aura_caster(&mut fixture, far, FREEZING_TRAP_EFFECT), None);
    assert_eq!(
        aura_caster(&mut fixture, friend, FREEZING_TRAP_EFFECT),
        None
    );
    assert!(
        !fixture.map().sim.trap_ready.contains_key(&trap),
        "the trap never fired"
    );
}

/// The trap springs on an enemy PLAYER the hunter may attack too, and the stun is still the
/// hunter's — never a cast the victim makes on himself.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP`) →
/// `GameObject::CastSpell(owner, user, …)`
#[tokio::test]
async fn a_hunters_freezing_trap_springs_on_an_enemy_player_as_the_hunter() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let _trap = lay_trap(&mut fixture, hunter, GO_FREEZING_TRAP, FREEZING_TRAP_EFFECT);
    let enemy = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 2;
        player.unit_flags |= entities::UNIT_FLAG_PVP;
        player.position.x = 1.0;
    });

    fixture.map().process_traps(Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, enemy, FREEZING_TRAP_EFFECT),
        Some(hunter),
        "the enemy player holds the hunter's stun"
    );
}

/// Immolation Trap's burn is the hunter's: the `DoT` names him as its caster, so its ticks are his
/// damage — never a burn the creature lays on itself.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP`) →
/// `GameObject::CastSpell(owner, user, …)` → `Spell::SetFakeCaster`
#[tokio::test]
async fn immolation_trap_burns_the_creature_as_the_hunter() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let _trap = lay_trap(
        &mut fixture,
        hunter,
        GO_IMMOLATION_TRAP,
        IMMOLATION_TRAP_EFFECT,
    );
    let mob = creature_at(&mut fixture, 1.0);

    fixture.map().process_traps(Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, mob, IMMOLATION_TRAP_EFFECT),
        Some(hunter),
        "the burn is the hunter's"
    );
}

/// Explosive Trap's blast is swept around the TRAP, not around the hunter twenty yards away: the
/// creature at the trap takes the fire, and the burning ground is laid on the unit that sprang it,
/// owned by the hunter.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap` (`TARGET_LOCATION_CASTER_SRC`:
/// `GetCastingObject()`'s position) + classic/src/game/Entities/GameObject.cpp
/// `GameObject::CastSpell` (`TARGET_FLAG_DEST_LOCATION` → the victim's position) +
/// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPersistentAA` (the affective caster owns
/// the dynobject)
#[tokio::test]
async fn explosive_trap_blasts_around_the_trap_and_burns_the_ground_where_it_sprang() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let _trap = lay_trap(
        &mut fixture,
        hunter,
        GO_EXPLOSIVE_TRAP,
        EXPLOSIVE_TRAP_EFFECT,
    );
    let mob = creature_at(&mut fixture, 1.0);
    let bystander = creature_at(&mut fixture, 22.0);

    fixture.map().process_traps(Instant::now());

    assert!(
        health(&mut fixture, mob) < 50_000,
        "the creature at the trap is caught in the blast"
    );
    assert_eq!(
        health(&mut fixture, bystander),
        50_000,
        "a creature by the hunter, far from the trap, is not"
    );
    let areas: Vec<(ObjectGuid, Position)> = fixture
        .map()
        .sim
        .dynobj
        .persistent
        .values()
        .filter(|area| area.spell == EXPLOSIVE_TRAP_EFFECT)
        .map(|area| (area.caster, area.center))
        .collect();
    assert_eq!(areas.len(), 1, "one burning ground object");
    let (owner, center) = areas.first().copied().expect("one area");
    assert_eq!(owner, hunter, "the burning ground is the hunter's");
    assert!(
        (center.x - 1.0).abs() < 0.01,
        "the burning ground is laid where the creature sprang the trap, got {center:?}"
    );
}

/// Frost Trap's ice field is laid where the creature sprang the trap, owned by the hunter.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CastSpell` (the victim's
/// position as the destination) + classic/src/game/Spells/SpellEffects.cpp
/// `Spell::EffectPersistentAA`
#[tokio::test]
async fn frost_trap_lays_its_ice_where_it_sprang_owned_by_the_hunter() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let _trap = lay_trap(&mut fixture, hunter, GO_FROST_TRAP, FROST_TRAP_AURA);
    let _mob = creature_at(&mut fixture, 2.0);

    fixture.map().process_traps(Instant::now());

    let areas: Vec<(ObjectGuid, Position)> = fixture
        .map()
        .sim
        .dynobj
        .persistent
        .values()
        .filter(|area| area.spell == FROST_TRAP_AURA)
        .map(|area| (area.caster, area.center))
        .collect();
    assert_eq!(areas.len(), 2, "the snare and its trigger, one object each");
    for (owner, center) in areas {
        assert_eq!(owner, hunter, "the ice is the hunter's");
        assert!(
            (center.x - 2.0).abs() < 0.01,
            "the ice is laid where the creature sprang the trap, got {center:?}"
        );
    }
}

/// Every hunter trap-effect spell raises `PROC_FLAG_ON_TRAP_ACTIVATION` on its caster's side; the
/// trap-LAYING spell (family flag 0x80) and a foreign family never do.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::PrepareMasksForProcSystem` (:869-872)
#[test]
fn hunter_trap_effects_raise_the_trap_activation_proc_flag() {
    const PROC_FLAG_ON_TRAP_ACTIVATION: u32 = 0x0020_0000;
    for spell in [
        freezing_trap_effect(),
        immolation_trap_effect(),
        explosive_trap_effect(),
        frost_trap_aura(),
    ] {
        let (attacker, victim) =
            prepare_masks_for_proc_system(&spell, spells::is_positive_spell(&spell));
        assert_ne!(
            attacker & PROC_FLAG_ON_TRAP_ACTIVATION,
            0,
            "spell {} raises the trap-activation flag",
            spell.id
        );
        assert_eq!(victim & PROC_FLAG_ON_TRAP_ACTIVATION, 0);
    }
    let mut laying = trap_effect(1_499, 4, 0x80);
    laying.dmg_class = 0;
    let (attacker, _) = prepare_masks_for_proc_system(&laying, false);
    assert_eq!(attacker & PROC_FLAG_ON_TRAP_ACTIVATION, 0, "laying a trap");
    let mut foreign = immolation_trap_effect();
    foreign.family_name = 3;
    let (attacker, _) = prepare_masks_for_proc_system(&foreign, false);
    assert_eq!(attacker & PROC_FLAG_ON_TRAP_ACTIVATION, 0, "a mage spell");
}

/// The hunter's Entrapment procs off his Immolation Trap springing: the trap spell is HIS cast, so
/// its `PROC_FLAG_ON_TRAP_ACTIVATION` reaches his Entrapment aura, which roots the creature that
/// sprang it — with the hunter as the root's caster.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::PrepareMasksForProcSystem` (:869-872) →
/// `Unit::ProcDamageAndSpell` → classic/src/game/Spells/UnitAuraProcHandler.cpp
/// `Unit::HandleProcTriggerSpellAuraProc`
#[tokio::test]
async fn entrapment_procs_off_a_trap_springing_and_roots_its_victim() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    cast_state::execute_cast(
        fixture.map(),
        hunter,
        ENTRAPMENT,
        hunter,
        0,
        None,
        None,
        true,
    );
    assert_eq!(aura_caster(&mut fixture, hunter, ENTRAPMENT), Some(hunter));
    let _trap = lay_trap(
        &mut fixture,
        hunter,
        GO_IMMOLATION_TRAP,
        IMMOLATION_TRAP_EFFECT,
    );
    let mob = creature_at(&mut fixture, 1.0);

    fixture.map().process_traps(Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, mob, ENTRAPMENT_ROOT),
        Some(hunter),
        "Entrapment roots the creature that sprang the trap"
    );
}

/// A world trap with no owner is cast through the unit that sprang it — still from the trap's own
/// spot: its source-location blast is centred on the object.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP`, `caster = owner ?
/// owner : user`) + `Spell::GetCastingObject`
#[tokio::test]
async fn an_ownerless_trap_blasts_around_itself_through_the_unit_that_sprang_it() {
    let mut fixture = fixture();
    let _player = fixture.spawn_player(|player| {
        player.level = 60;
        player.max_health = 50_000;
        player.health = 50_000;
        player.position.x = 2.9;
    });
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = 900_001;
        object.go_type = entities::go_type::TRAP;
        object.faction = 14;
        object.data[2] = 6;
        object.data[3] = EXPLOSIVE_TRAP_EFFECT;
    });
    let neighbour = creature_at(&mut fixture, -8.0);

    fixture.map().process_traps(Instant::now());

    assert!(
        fixture.map().sim.trap_ready.contains_key(&trap),
        "the trap fired on the player"
    );
    assert!(
        health(&mut fixture, neighbour) < 50_000,
        "the creature 8 yd from the trap — 10.9 yd from the player who sprang it — is in the blast"
    );
}

/// The campfire a player laid, standing in the fixture's friendly-faction world.
fn campfire_fixture() -> (TestMap, ObjectGuid, ObjectGuid) {
    let mut fixture = fixture_with_dbc(|dbc| {
        dbc.push_race(1, 49, 50, FRIENDLY_FACTION);
        dbc.push_faction_template(FRIENDLY_FACTION, 10, 0b01, 0b01, 0);
    });
    let camper = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.position.x = 30.0;
    });
    let campfire = fixture.summon_gameobject(|object| {
        object.entry = GO_BASIC_CAMPFIRE;
        object.go_type = entities::go_type::TRAP;
        object.faction = FRIENDLY_FACTION;
        object.data[2] = 10;
        object.data[3] = COZY_FIRE;
    });
    fixture.map().sim.go_summoner.insert(campfire, camper);
    fixture
        .map()
        .sim
        .trap_trigger_on
        .insert(GO_BASIC_CAMPFIRE, 1);
    (fixture, camper, campfire)
}

/// A campfire (`triggerOn` 1) springs on a unit its owner may ASSIST: a friend by the fire is
/// warmed by Cozy Fire, cast by the campfire's owner.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`trapCustom.triggerOn`
/// case 1, `AnySpellAssistableUnitInObjectRangeCheck`)
#[tokio::test]
async fn a_campfire_springs_on_a_friend_by_the_fire() {
    let (mut fixture, camper, campfire) = campfire_fixture();
    let friend = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.position.x = 2.0;
    });

    fixture.map().process_traps(Instant::now());

    assert!(
        fixture.map().sim.trap_ready.contains_key(&campfire),
        "the campfire sprang"
    );
    assert_eq!(
        aura_caster(&mut fixture, friend, COZY_FIRE),
        Some(camper),
        "the friend by the fire is warmed by the camper's Cozy Fire"
    );
}

/// The same campfire never springs on a creature its owner could ATTACK — the default unfriendly
/// search is not the one a `triggerOn` 1 trap runs.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`trapCustom.triggerOn`)
#[tokio::test]
async fn a_campfire_does_not_spring_on_a_hostile_creature() {
    let (mut fixture, _camper, campfire) = campfire_fixture();
    let _mob = creature_at(&mut fixture, 1.0);

    fixture.map().process_traps(Instant::now());

    assert!(
        !fixture.map().sim.trap_ready.contains_key(&campfire),
        "a hostile creature by the fire does not set it off"
    );
}

/// A `triggerOn` 2 trap springs on ANY unit in reach — a creature its owner could attack as much
/// as a friend — but passes an unselectable one by ("do not trigger on hostile traps if not
/// selectable").
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`trapCustom.triggerOn`
/// case 2, `AnyUnitInObjectRangeCheck`, and the `UNIT_FLAG_UNINTERACTIBLE` gate, :496)
#[tokio::test]
async fn an_any_unit_trap_springs_on_anyone_selectable() {
    /// `UNIT_FLAG_UNINTERACTIBLE`.
    const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
    let (mut fixture, _camper, campfire) = campfire_fixture();
    fixture
        .map()
        .sim
        .trap_trigger_on
        .insert(GO_BASIC_CAMPFIRE, 2);
    let mob = creature_at(&mut fixture, 1.0);
    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(mob) {
        creature.unit_flags |= UNIT_FLAG_UNINTERACTIBLE;
    }

    fixture.map().process_traps(Instant::now());
    assert!(
        !fixture.map().sim.trap_ready.contains_key(&campfire),
        "an unselectable creature does not set it off"
    );

    if let Some(Entity::Creature(creature)) = fixture.map().sim.map.get_mut(mob) {
        creature.unit_flags &= !UNIT_FLAG_UNINTERACTIBLE;
    }
    fixture.map().process_traps(Instant::now());
    assert!(
        fixture.map().sim.trap_ready.contains_key(&campfire),
        "a selectable hostile creature does"
    );
}

/// A trap laid by an owner who is fighting stays unarmed for its `trap.startDelay` (`data7`)
/// seconds; laid out of combat it is armed at once.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_NOT_READY`,
/// `GAMEOBJECT_TYPE_TRAP`, :321-329)
#[tokio::test]
async fn a_trap_laid_in_combat_waits_out_its_start_delay() {
    for in_combat in [false, true] {
        let mut fixture = fixture();
        let hunter = hunter_at(&mut fixture, 20.0);
        if in_combat {
            fixture
                .map()
                .sim
                .player_combat_until
                .insert(hunter, Instant::now() + std::time::Duration::from_secs(5));
        }
        assert_eq!(fixture.map().sim.unit_in_combat(hunter.raw()), in_combat);
        let staged = fixture.summon_gameobject(|object| {
            object.go_type = entities::go_type::TRAP;
            object.data[2] = 5;
            object.data[3] = FREEZING_TRAP_EFFECT;
            object.data[7] = 10;
        });
        let Some(Entity::GameObject(object)) = fixture.map().sim.map.remove(staged) else {
            panic!("the staged trap");
        };
        let at = Instant::now();
        fixture.map().finish_temp_object(
            object,
            Some(at + std::time::Duration::from_secs(60)),
            Some(hunter),
        );
        let mob = creature_at(&mut fixture, 1.0);

        fixture.map().process_traps(Instant::now());

        assert_eq!(
            aura_caster(&mut fixture, mob, FREEZING_TRAP_EFFECT).is_some(),
            !in_combat,
            "laid in combat ({in_combat}), the trap waits out its ten-second arming"
        );
    }
}

/// A trap used through the scripted path (`SCRIPT_COMMAND_ACTIVATE_OBJECT`, a GO-AI self-use)
/// whose spell does not go off is not armed: only a cast that returned `SPELL_CAST_OK` starts the
/// trap's own cooldown. A template cooldown, though, is taken at the head of `GameObject::Use`,
/// before anything is cast.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (the template-cooldown
/// head, :1478-1485, and the `GAMEOBJECT_TYPE_TRAP` arm, :1588-1592 — `if (CastSpell(…) !=
/// SPELL_CAST_OK) return;` before `m_cooldownTime = …`)
#[tokio::test]
async fn a_scripted_trap_use_arms_its_cooldown_only_once_the_cast_goes_off() {
    /// A spell no store knows: its cast never goes off.
    const UNKNOWN_SPELL: u32 = 999_999;
    let mut fixture = fixture();
    let mob = creature_at(&mut fixture, 1.0);
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = 900_011;
        object.go_type = entities::go_type::TRAP;
        object.faction = 14;
        object.data[3] = UNKNOWN_SPELL;
    });
    let templated = fixture.spawn_gameobject(|object| {
        object.entry = 900_012;
        object.go_type = entities::go_type::TRAP;
        object.faction = 14;
        object.data[3] = UNKNOWN_SPELL;
        object.data[5] = 5;
    });

    fixture.map().gameobject_self_use(trap, mob);
    fixture.map().gameobject_self_use(templated, mob);

    assert!(
        !fixture.map().sim.trap_ready.contains_key(&trap),
        "a trap whose spell failed is not put on its four-second cooldown"
    );
    assert!(
        fixture.map().sim.trap_ready.contains_key(&templated),
        "a template cooldown is taken at the head of the use, cast or no cast"
    );
}

/// A trap sprung by a spell (`SPELL_EFFECT_ACTIVATE_OBJECT`) casts through its OWNER, like every
/// other trap use: the hunter's Freezing Trap a creature activates stuns it as the hunter, not as
/// the trap object.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectActivateObject` →
/// `Use(m_caster)` → classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP`,
/// `caster = owner ? owner : user`) → `GameObject::CastSpell` (`SetFakeCaster`)
#[tokio::test]
async fn a_spell_activated_trap_casts_through_its_owner() {
    let mut fixture = fixture();
    let hunter = hunter_at(&mut fixture, 20.0);
    let trap = lay_trap(&mut fixture, hunter, GO_FREEZING_TRAP, FREEZING_TRAP_EFFECT);
    let mob = creature_at(&mut fixture, 1.0);

    fixture.map().use_gameobject_as(mob, trap, Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, mob, FREEZING_TRAP_EFFECT),
        Some(hunter),
        "the activating creature holds the hunter's stun"
    );
}

/// A trap a player walks into is USED by that player, so the object's `GOUse` script hears it
/// first — and when the script handles the use, the trap arm never runs.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_READY` trap arm →
/// `Use(target)`) → `GameObject::Use` (`sScriptDevAIMgr.OnGameObjectUse`, then the `TRAP` arm's
/// `if (scriptReturnValue) return;`)
#[tokio::test]
async fn a_sprung_trap_is_used_by_the_player_and_its_use_script_can_take_it() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const ENTRY: u32 = 900_013;
    /// Handles the use and records that it was asked.
    struct Handles(Arc<AtomicBool>);
    impl crate::scripts::GoUseScript for Handles {
        fn on_use(&self, _ctx: &mut super::EventCtx<'_>) -> bool {
            self.0.store(true, Ordering::SeqCst);
            true
        }
    }
    let heard = Arc::new(AtomicBool::new(false));
    let mut fixture = fixture();
    let mut registry = crate::scripts::ScriptRegistry::default();
    registry.bind_go_use(ENTRY, Box::new(Handles(Arc::clone(&heard))));
    fixture.map().sim.script_services.registry = Arc::new(registry);
    let _player = fixture.spawn_player(|player| {
        player.level = 60;
        player.max_health = 50_000;
        player.health = 50_000;
        player.position.x = 2.9;
    });
    let trap = fixture.spawn_gameobject(|object| {
        object.entry = ENTRY;
        object.go_type = entities::go_type::TRAP;
        object.faction = 14;
        object.data[2] = 6;
        object.data[3] = EXPLOSIVE_TRAP_EFFECT;
    });
    let neighbour = creature_at(&mut fixture, -8.0);

    fixture.map().process_traps(Instant::now());

    assert!(
        heard.load(Ordering::SeqCst),
        "the player who sprang the trap used it"
    );
    assert_eq!(
        health(&mut fixture, neighbour),
        50_000,
        "the script took the use: no blast"
    );
    assert!(!fixture.map().sim.trap_ready.contains_key(&trap));
}

/// Speed Buff's spell (23451) as a self-cast speed aura.
fn speed_buff() -> spells::SpellTemplate {
    let mut speed = spells::SpellTemplate::test_zeroed();
    speed.id = SPEED_BUFF;
    speed.duration_index = DURATION_INDEX;
    slot(&mut speed, 0, EFFECT_APPLY_AURA, TARGET_UNIT_CASTER, 0);
    speed.apply_aura = [31, 0, 0];
    speed.base_points = [99, 0, 0];
    speed.base_dice = [1, 0, 0];
    speed
}

/// Speed Buff (179871) and its spell.
const GO_SPEED_BUFF: u32 = 179_871;
const SPEED_BUFF: u32 = 23_451;

/// The 1.12 Speed Buff row: a TRAP with no diameter and the cooldown 3, standing at the origin.
fn place_speed_buff(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_gameobject(|object| {
        object.entry = GO_SPEED_BUFF;
        object.go_type = entities::go_type::TRAP;
        object.faction = 14;
        object.data[3] = SPEED_BUFF;
        object.data[5] = 3;
        object.respawn_secs = 90;
    })
}

/// A battleground buff (a TRAP with no diameter and the cooldown 3: Speed, Berserk and Food Buff)
/// springs on a player within three yards, buffs them, and leaves the field until its respawn
/// delay brings it back — it does not buff the player again three seconds later.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` (`GO_READY` trap arm:
/// `if (!radius) … radius = float(goInfo->trap.cooldown)`, :446-457) → `GameObject::Use` (`TRAP`,
/// `IsBattleGroundTrap` → `BattleGround::HandleTriggerBuff`) →
/// classic/src/game/BattleGround/BattleGround.cpp `BattleGround::HandleTriggerBuff`
/// (`SetLootState(GO_JUST_DEACTIVATED)`)
#[tokio::test]
async fn a_battleground_buff_buffs_the_player_on_it_and_leaves_until_its_respawn() {
    let mut fixture = fixture().with_map_id(489, 1).with_spells([speed_buff()]);
    let buff = place_speed_buff(&mut fixture);
    let far = fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 3.5;
        player.position.y = 3.5;
    });
    let near = fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 2.0;
    });

    fixture.map().process_traps(Instant::now());

    assert_eq!(
        aura_caster(&mut fixture, near, SPEED_BUFF),
        Some(near),
        "the player on the buff is buffed by it"
    );
    assert_eq!(
        aura_caster(&mut fixture, far, SPEED_BUFF),
        None,
        "4.9 yd away"
    );
    assert!(
        fixture.map().sim.map.get(buff).is_none(),
        "the buff leaves the field"
    );
    assert!(
        fixture
            .map()
            .sim
            .respawn
            .respawning_objects
            .iter()
            .any(|(_, object)| object.guid == buff),
        "and is queued to come back after its respawn delay"
    );
}

/// The same object on a continent is no battleground's: it still springs, but nothing takes it
/// off the field — `HandleTriggerBuff` belongs to the player's battleground.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`TRAP` — `if
/// (BattleGround* bg = player->GetBattleGround())`)
#[tokio::test]
async fn a_buff_object_outside_a_battleground_stays_where_it_is() {
    let mut fixture = fixture().with_spells([speed_buff()]);
    let buff = place_speed_buff(&mut fixture);
    let near = fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 2.0;
    });

    fixture.map().process_traps(Instant::now());

    assert_eq!(aura_caster(&mut fixture, near, SPEED_BUFF), Some(near));
    assert!(fixture.map().sim.map.get(buff).is_some());
}

/// Only an effect that hands the object to the caster makes the caster its OWNER
/// (`OBJECT_FIELD_CREATED_BY`): `EffectSummonObject` (the four object slots — hunter traps) and
/// `EffectTransmitted` do; `EffectSummonObjectWild` only records a spawner. A wild-summoned trap is
/// therefore cast through the unit that springs it, and threat, hit rolls and attack checks are
/// never delegated to its summoner.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObjectWild`
/// (:3643-3644, `SetSpawnerGuid` only), `Spell::EffectSummonObject` (:4776-4778,
/// `AddGameObject`), `Spell::EffectTransmitted` (`AddGameObject`)
#[test]
fn only_a_slot_or_trans_door_summon_owns_its_object() {
    /// `SPELL_EFFECT_TRANS_DOOR`, `SPELL_EFFECT_SUMMON_OBJECT_WILD`,
    /// `SPELL_EFFECT_SUMMON_OBJECT_SLOT1..4`.
    const TRANS_DOOR: i32 = 50;
    const SUMMON_OBJECT_WILD: i32 = 76;
    const SUMMON_OBJECT_SLOT1: i32 = 104;
    const SUMMON_OBJECT_SLOT4: i32 = 107;
    let caster = ObjectGuid::from_raw(0x42);
    assert_eq!(
        super::summoned_object_owner(SUMMON_OBJECT_WILD, caster),
        None
    );
    for effect in [TRANS_DOOR, SUMMON_OBJECT_SLOT1, SUMMON_OBJECT_SLOT4] {
        assert_eq!(super::summoned_object_owner(effect, caster), Some(caster));
    }
}
