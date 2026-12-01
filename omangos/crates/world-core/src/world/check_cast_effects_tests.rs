//! `Spell::CheckCast`'s effect and aura switches for a TRIGGERED cast, pinned with the 1.12 rows
//! that reach them: upstream holds none of their arms behind `!m_IsTriggeredSpell` (the mount
//! arm's map rung aside), so a proc, a script's or a creature's triggered cast is refused by them
//! exactly as a player's own cast is.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3011-3016) →
//! `Spell::CheckCast(true)` (:5185-5999)

use shared::ObjectGuid;
use tokio::time::Instant;

use super::Outgoing;
use super::cast_state;
use super::harness::TestMap;
use crate::pets;
use crate::spells::{CastFailure as Reason, SpellTemplate};

/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_TRIGGER_SPELL`.
const EFFECT_TRIGGER_SPELL: i32 = 64;
/// `SPELL_EFFECT_LEAP`.
const EFFECT_LEAP: i32 = 29;
/// `SPELL_EFFECT_SUMMON_PET`.
const EFFECT_SUMMON_PET: i32 = 56;
/// `SPELL_EFFECT_DISTRACT`.
const EFFECT_DISTRACT: i32 = 69;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `TARGET_UNIT_ENEMY`.
const TARGET_UNIT_ENEMY: u32 = 6;
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
const TARGET_ENEMY_AOE_AT_DEST: u32 = 16;
/// `TARGET_UNIT_FRIEND`.
const TARGET_UNIT_FRIEND: u32 = 21;
/// `TARGET_LOCATION_UNIT_MINION_POSITION`, the spot Summon Imp names.
const TARGET_LOCATION_UNIT_MINION_POSITION: u32 = 32;
/// `SPELL_AURA_MOD_CHARM`.
const AURA_MOD_CHARM: u32 = 6;
/// `SPELL_AURA_MECHANIC_IMMUNITY`.
const AURA_MECHANIC_IMMUNITY: u32 = 77;
/// `SPELL_AURA_WATER_WALK`.
const AURA_WATER_WALK: u32 = 104;
/// `SPELL_AURA_MOD_ROOT`.
const AURA_MOD_ROOT: u32 = 26;
/// `SpellRadius.dbc` row 13, ten yards.
const RADIUS_10: u32 = 13;
/// The reason byte's offset in a failed `SMSG_CAST_RESULT`.
const REASON_OFFSET: usize = 5;

/// A zeroed spell with `id`.
fn spell(id: u32) -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = id;
    spell
}

/// A triggered cast of `spell` by `caster` at `target`.
fn trigger(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
    cast_state::execute_cast(fixture.map(), caster, spell, target, 0, None, None, true);
}

/// The reason byte of the last failed `SMSG_CAST_RESULT` `player` was sent.
fn last_failure(fixture: &mut TestMap, player: ObjectGuid) -> Option<u8> {
    fixture
        .drain_packets(player)
        .iter()
        .rev()
        .find_map(|packet| match packet {
            Outgoing::Packet { opcode, body }
                if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
            {
                body.get(REASON_OFFSET).copied()
            }
            _ => None,
        })
}

/// Whether `who` carries an aura of `spell`.
fn has_aura(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .any(|aura| aura.spell == spell)
}

/// A creature with `health` of 1000.
fn foe(fixture: &mut TestMap, health: u32) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.max_health = 1000;
        creature.health = health;
    })
}

/// Execute (5308) and Hammer of Wrath (24275) refuse a target above a fifth of its health with
/// `SPELL_FAILED_BAD_TARGETS`, triggered or not — a script's or a proc's Execute included — and go
/// at a fifth or under.
///
/// Live: Execute 5308 `Effect = {3, 64, 0}`, `SpellIconID = 1648`; Hammer of Wrath 24275
/// `Effect = {2, 0, 0}`, `SpellVisual = 7250`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5225-5230, :5264-5272)
#[tokio::test]
async fn execute_and_hammer_of_wrath_refuse_a_target_above_a_fifth_of_its_health() {
    const EXECUTE: u32 = 5308;
    const HAMMER_OF_WRATH: u32 = 24_275;
    let mut execute = spell(EXECUTE);
    execute.effect = [EFFECT_DUMMY, EFFECT_TRIGGER_SPELL, 0];
    execute.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    execute.icon_id = 1648;
    let mut hammer = spell(HAMMER_OF_WRATH);
    hammer.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    hammer.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    hammer.base_points = [303, 0, 0];
    hammer.base_dice = [1, 0, 0];
    hammer.die_sides = [1, 0, 0];
    hammer.spell_visual = 7250;
    let mut fixture = TestMap::new().with_spells([execute, hammer]);
    let player = fixture.spawn_player(|player| player.level = 60);

    for id in [EXECUTE, HAMMER_OF_WRATH] {
        let healthy = foe(&mut fixture, 201);
        let _ = fixture.drain_packets(player);
        trigger(&mut fixture, player, id, healthy);
        assert_eq!(
            last_failure(&mut fixture, player),
            Some(Reason::BAD_TARGETS.get()),
            "spell {id}: 201 of 1000 health is above a fifth"
        );
        let finishing = foe(&mut fixture, 200);
        trigger(&mut fixture, player, id, finishing);
        assert_eq!(
            last_failure(&mut fixture, player),
            None,
            "spell {id}: a fifth of its health is in reach"
        );
    }
}

/// Blink (1953) triggered while its caster is rooted is `SPELL_FAILED_ROOTED`: the leap arm runs
/// for a triggered cast too, and Blink's own stun immunity does not purge a root.
///
/// Live: Blink 1953 `Effect = {29, 6, 6}`, `EffectApplyAuraName = {0, 77, 77}`,
/// `AttributesEx = 0x8000`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5738-5757)
#[tokio::test]
async fn a_triggered_blink_is_refused_while_rooted() {
    const BLINK: u32 = 1953;
    const ROOT: u32 = 900_101;
    let mut blink = spell(BLINK);
    blink.effect = [EFFECT_LEAP, EFFECT_APPLY_AURA, EFFECT_APPLY_AURA];
    blink.implicit_target_a = [TARGET_UNIT_CASTER; 3];
    blink.apply_aura = [0, AURA_MECHANIC_IMMUNITY, AURA_MECHANIC_IMMUNITY];
    blink.misc_value = [0, 12, 5];
    blink.radius_index = [9, 0, 0];
    blink.attributes_ex = 0x8000;
    let mut root = spell(ROOT);
    root.effect = [EFFECT_APPLY_AURA, 0, 0];
    root.apply_aura = [AURA_MOD_ROOT, 0, 0];
    root.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = TestMap::new().with_spells([blink, root]);
    let mage = fixture.spawn_player(|player| player.level = 60);

    trigger(&mut fixture, mage, ROOT, mage);
    assert!(
        has_aura(&mut fixture, mage, ROOT),
        "the root holds the mage"
    );
    let _ = fixture.drain_packets(mage);
    trigger(&mut fixture, mage, BLINK, mage);
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::ROOTED.get()),
        "a rooted mage's triggered Blink is refused"
    );
    assert!(!has_aura(&mut fixture, mage, BLINK), "and nothing lands");
}

/// A charmed creature on the caster's books refuses a triggered Summon Imp (688) with
/// `SPELL_FAILED_ALREADY_HAVE_CHARM` — asked of every class, ahead of the pet slot.
///
/// Live: Summon Imp 688 `Effect = {56, 0, 0}`, `EffectImplicitTargetA = {32, 0, 0}`,
/// `AttributesEx = 0x20001`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5663-5668)
#[tokio::test]
async fn a_triggered_summon_pet_is_refused_while_the_caster_holds_a_charm() {
    const SUMMON_IMP: u32 = 688;
    let mut imp = spell(SUMMON_IMP);
    imp.effect = [EFFECT_SUMMON_PET, 0, 0];
    imp.implicit_target_a = [TARGET_LOCATION_UNIT_MINION_POSITION, 0, 0];
    imp.misc_value = [416, 0, 0];
    imp.attributes_ex = 0x0002_0001;
    let mut fixture = TestMap::new().with_spells([imp]);
    let warlock = fixture.spawn_player(|player| {
        player.level = 60;
        player.class = 9;
    });
    let thrall = fixture.spawn_creature(|_| {});
    let now = Instant::now();
    fixture.map().sim.controlled.insert(
        thrall,
        pets::Controlled {
            owner: warlock,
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
                original_faction: 0,
                possess: false,
                advertised: true,
                start_position: None,
            }),
        },
    );
    let _ = fixture.drain_packets(warlock);

    trigger(&mut fixture, warlock, SUMMON_IMP, warlock);
    assert_eq!(
        last_failure(&mut fixture, warlock),
        Some(Reason::ALREADY_HAVE_CHARM.get()),
        "the charm blocks the summon"
    );
}

/// Dominate Mind (7645) is `SPELL_AURA_MOD_CHARM` worth 25 to a level-30 creature (its
/// `GetSpellRank() / 5` is 6, under the spell's base level of 10, so the per-level points add
/// nothing): its triggered cast takes a level-25 target and is refused on a level-26 one
/// (`SPELL_FAILED_HIGHLEVEL`), so nothing lands.
///
/// Live: Dominate Mind 7645 `Effect = {6, 6, 0}`, `EffectApplyAuraName = {6, 138, 0}`,
/// `EffectBasePoints = {24, ..}`, `EffectRealPointsPerLevel = {1, ..}`, `BaseLevel = 10`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5810-5835)
#[tokio::test]
async fn a_triggered_charm_is_refused_on_a_target_above_its_level_cap() {
    const DOMINATE_MIND: u32 = 7645;
    let mut dominate = spell(DOMINATE_MIND);
    dominate.effect = [EFFECT_APPLY_AURA, 0, 0];
    dominate.apply_aura = [AURA_MOD_CHARM, 0, 0];
    dominate.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    dominate.base_points = [24, 0, 0];
    dominate.base_dice = [1, 0, 0];
    dominate.die_sides = [1, 0, 0];
    dominate.real_points_per_level = [1.0, 0.0, 0.0];
    dominate.base_level = 10;
    dominate.spell_level = 10;
    let mut fixture = TestMap::new().with_spells([dominate]);
    let witch = fixture.spawn_creature(|creature| creature.level = 30);
    let veteran = fixture.spawn_player(|player| player.level = 26);
    let squire = fixture.spawn_player(|player| player.level = 25);

    trigger(&mut fixture, witch, DOMINATE_MIND, veteran);
    assert!(
        !has_aura(&mut fixture, veteran, DOMINATE_MIND),
        "a level-26 target is above the charm's 25"
    );
    assert_eq!(
        fixture.map().charmer_of(veteran),
        None,
        "and is not charmed"
    );
    trigger(&mut fixture, witch, DOMINATE_MIND, squire);
    assert!(
        has_aura(&mut fixture, squire, DOMINATE_MIND),
        "a level-25 one is within it"
    );
}

/// Water Walking (546) refuses a shapeshifted player with `SPELL_FAILED_BAD_TARGETS`, and lands on
/// one in his own form.
///
/// Live: Water Walking 546 `Effect = {6, 0, 0}`, `EffectApplyAuraName = {104, 0, 0}`,
/// `EffectImplicitTargetA = {21, 0, 0}`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5930-5941)
#[tokio::test]
async fn a_triggered_water_walk_is_refused_on_a_shapeshifted_player() {
    const WATER_WALKING: u32 = 546;
    /// The players' shared faction template, friendly to itself.
    const PLAYER_TEMPLATE: u32 = 1;
    /// `FORM_BEAR`.
    const FORM_BEAR: u8 = 0x05;
    let mut water_walk = spell(WATER_WALKING);
    water_walk.effect = [EFFECT_APPLY_AURA, 0, 0];
    water_walk.apply_aura = [AURA_WATER_WALK, 0, 0];
    water_walk.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    let mut fixture = TestMap::new().with_spells([water_walk]).with_dbc(|dbc| {
        dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
        dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0b10);
    });
    let in_form = |form: u8| {
        move |player: &mut crate::entities::Player| {
            player.level = 60;
            player.race = 1;
            player.shapeshift_form = form;
        }
    };
    let shaman = fixture.spawn_player(in_form(0));
    let bear = fixture.spawn_player(in_form(FORM_BEAR));
    let walker = fixture.spawn_player(in_form(0));
    let _ = fixture.drain_packets(shaman);

    trigger(&mut fixture, shaman, WATER_WALKING, bear);
    assert_eq!(
        last_failure(&mut fixture, shaman),
        Some(Reason::BAD_TARGETS.get()),
        "a bear takes no water walking"
    );
    assert!(!has_aura(&mut fixture, bear, WATER_WALKING));
    trigger(&mut fixture, shaman, WATER_WALKING, walker);
    assert!(
        has_aura(&mut fixture, walker, WATER_WALKING),
        "a player in his own form does"
    );
}

/// Distract (1725) at a ground point is `SPELL_FAILED_TARGET_IN_COMBAT` when every foe within its
/// ten yards of the point is already fighting, and goes when one of them is idle.
///
/// Live: Distract 1725 `Effect = {69, 0, 0}`, `EffectImplicitTargetA = {16, 0, 0}`,
/// `EffectRadiusIndex = {13, ..}`, `Targets = 0x40`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5236-5260)
#[tokio::test]
async fn a_triggered_distract_is_refused_when_every_foe_at_the_point_is_fighting() {
    const DISTRACT: u32 = 1725;
    let mut distract = spell(DISTRACT);
    distract.effect = [EFFECT_DISTRACT, 0, 0];
    distract.implicit_target_a = [TARGET_ENEMY_AOE_AT_DEST, 0, 0];
    distract.radius_index = [RADIUS_10, 0, 0];
    distract.base_points = [9, 0, 0];
    distract.targets = 0x40;
    let mut fixture = TestMap::new()
        .with_spells([distract])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_10, 10.0));
    let rogue = fixture.spawn_player(|player| player.level = 60);
    let tank = fixture.spawn_player(|player| {
        player.position.x = 100.0;
    });
    let at_point = |x: f32| {
        move |creature: &mut crate::entities::Creature| {
            creature.position.x = x;
            creature.position.y = 0.0;
            creature.combat_reach = 0.0;
        }
    };
    let first = fixture.spawn_creature(at_point(40.0));
    let second = fixture.spawn_creature(at_point(42.0));
    fixture.map().begin_attack(first, tank, Instant::now());
    fixture.map().begin_attack(second, tank, Instant::now());
    let _ = fixture.drain_packets(rogue);

    fixture
        .map()
        .execute_triggered_at_points(rogue, DISTRACT, rogue, Some((40.0, 0.0, 0.0)), None);
    assert_eq!(
        last_failure(&mut fixture, rogue),
        Some(Reason::TARGET_IN_COMBAT.get()),
        "every foe at the point is fighting"
    );

    let _idle = fixture.spawn_creature(at_point(38.0));
    fixture
        .map()
        .execute_triggered_at_points(rogue, DISTRACT, rogue, Some((40.0, 0.0, 0.0)), None);
    assert_eq!(
        last_failure(&mut fixture, rogue),
        None,
        "an idle foe there lets it go"
    );
}

/// Taming Lesson (23356) carries `SPELL_ATTR_EX2_NO_ACTIVE_PETS`: triggered by a player whose pet
/// is out it is answered by `SMSG_PET_TAME_FAILURE` (`PETTAME_ANOTHERSUMMONACTIVE`) and
/// `SPELL_FAILED_DONT_REPORT`, never cast.
///
/// Live: Taming Lesson 23356 `Effect = {3, 0, 0}`, `AttributesEx2 = 0x04010000`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5984-5999)
#[tokio::test]
async fn a_triggered_no_active_pets_spell_is_refused_while_a_pet_is_out() {
    const TAMING_LESSON: u32 = 23_356;
    /// `PETTAME_ANOTHERSUMMONACTIVE`.
    const ANOTHER_SUMMON_ACTIVE: u8 = 5;
    let mut lesson = spell(TAMING_LESSON);
    lesson.effect = [EFFECT_DUMMY, 0, 0];
    lesson.attributes_ex2 = 0x0401_0000;
    let mut fixture = TestMap::new().with_spells([lesson]);
    let hunter = fixture.spawn_player(|player| {
        player.level = 10;
        player.class = 3;
    });
    let wolf = fixture.spawn_creature(|_| {});
    let now = Instant::now();
    fixture.map().sim.controlled.insert(
        wolf,
        pets::Controlled {
            owner: hunter,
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
            aspect: pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: "Wolf".to_owned(),
                level: 10,
                created_by_spell: 0,
            }),
        },
    );
    let _ = fixture.drain_packets(hunter);

    trigger(&mut fixture, hunter, TAMING_LESSON, hunter);
    let packets = fixture.drain_packets(hunter);
    assert!(
        packets.iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, body }
                if *opcode == wire::SMSG_PET_TAME_FAILURE && body.as_slice() == [ANOTHER_SUMMON_ACTIVE]
        )),
        "the tame-failure byte is the error: {packets:?}"
    );
    assert!(
        packets.iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, body }
                if *opcode == crate::update::SMSG_CAST_RESULT
                    && body.get(REASON_OFFSET) == Some(&Reason::DONT_REPORT.get())
        )),
        "and the cast answers DONT_REPORT"
    );
    assert!(
        !packets.iter().any(|packet| matches!(
            packet,
            Outgoing::Packet { opcode, .. } if *opcode == wire::SMSG_SPELL_GO
        )),
        "nothing is cast"
    );
}

/// A player's own (untriggered) cast of `spell` at `target`, as the opcode handler starts it.
fn cast(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: ObjectGuid) -> bool {
    cast_state::begin_cast(fixture.map(), caster, spell, Some(target), None, None, None)
}

/// A player's own Execute (5308) and Hammer of Wrath (24275) refuse a target above a fifth of its
/// health with `SPELL_FAILED_BAD_TARGETS` exactly as a triggered one does: the effect switch is
/// not the client's `TargetAuraState`, and a cast whose row carries no aura state (or a client
/// that lies about it) is still held to it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5225-5230, :5264-5272)
#[tokio::test]
async fn an_untriggered_execute_and_hammer_of_wrath_refuse_a_target_above_a_fifth_of_its_health() {
    const EXECUTE: u32 = 5308;
    const HAMMER_OF_WRATH: u32 = 24_275;
    let mut execute = spell(EXECUTE);
    execute.effect = [EFFECT_DUMMY, EFFECT_TRIGGER_SPELL, 0];
    execute.implicit_target_a = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER, 0];
    execute.icon_id = 1648;
    let mut hammer = spell(HAMMER_OF_WRATH);
    hammer.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    hammer.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    hammer.base_points = [303, 0, 0];
    hammer.base_dice = [1, 0, 0];
    hammer.die_sides = [1, 0, 0];
    hammer.spell_visual = 7250;
    let mut fixture = TestMap::new().with_spells([execute, hammer]);
    let player = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.extend([EXECUTE, HAMMER_OF_WRATH]);
    });

    for id in [EXECUTE, HAMMER_OF_WRATH] {
        let healthy = foe(&mut fixture, 201);
        let _ = fixture.drain_packets(player);
        assert!(!cast(&mut fixture, player, id, healthy), "spell {id}");
        assert_eq!(
            last_failure(&mut fixture, player),
            Some(Reason::BAD_TARGETS.get()),
            "spell {id}: 201 of 1000 health is above a fifth"
        );
        let finishing = foe(&mut fixture, 200);
        let _ = cast(&mut fixture, player, id, finishing);
        assert_eq!(
            last_failure(&mut fixture, player),
            None,
            "spell {id}: a fifth of its health is in reach"
        );
    }
}

/// A player's own Blink (1953) while rooted is `SPELL_FAILED_ROOTED`, and his own Water Walking
/// (546) at a bear is `SPELL_FAILED_BAD_TARGETS`: the leap arm and the aura switch run for the
/// untriggered cast the client sends.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5738-5757, :5930-5941)
#[tokio::test]
async fn an_untriggered_blink_while_rooted_and_water_walk_on_a_bear_are_refused() {
    const BLINK: u32 = 1953;
    const ROOT: u32 = 900_101;
    const WATER_WALKING: u32 = 546;
    const PLAYER_TEMPLATE: u32 = 1;
    const FORM_BEAR: u8 = 0x05;
    let mut blink = spell(BLINK);
    blink.effect = [EFFECT_LEAP, EFFECT_APPLY_AURA, EFFECT_APPLY_AURA];
    blink.implicit_target_a = [TARGET_UNIT_CASTER; 3];
    blink.apply_aura = [0, AURA_MECHANIC_IMMUNITY, AURA_MECHANIC_IMMUNITY];
    blink.misc_value = [0, 12, 5];
    blink.radius_index = [9, 0, 0];
    blink.attributes_ex = 0x8000;
    let mut root = spell(ROOT);
    root.effect = [EFFECT_APPLY_AURA, 0, 0];
    root.apply_aura = [AURA_MOD_ROOT, 0, 0];
    root.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut water_walk = spell(WATER_WALKING);
    water_walk.effect = [EFFECT_APPLY_AURA, 0, 0];
    water_walk.apply_aura = [AURA_WATER_WALK, 0, 0];
    water_walk.implicit_target_a = [TARGET_UNIT_FRIEND, 0, 0];
    let mut fixture = TestMap::new()
        .with_spells([blink, root, water_walk])
        .with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, PLAYER_TEMPLATE);
            dbc.push_faction_template(PLAYER_TEMPLATE, 10, 0b01, 0b01, 0b10);
        });
    let mage = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.spells.extend([BLINK, WATER_WALKING]);
    });
    let bear = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.shapeshift_form = FORM_BEAR;
    });

    let _ = fixture.drain_packets(mage);
    assert!(!cast(&mut fixture, mage, WATER_WALKING, bear));
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::BAD_TARGETS.get()),
        "a bear takes no water walking"
    );
    trigger(&mut fixture, mage, ROOT, mage);
    assert!(
        has_aura(&mut fixture, mage, ROOT),
        "the root holds the mage"
    );
    let _ = fixture.drain_packets(mage);
    assert!(!cast(&mut fixture, mage, BLINK, mage));
    assert_eq!(
        last_failure(&mut fixture, mage),
        Some(Reason::ROOTED.get()),
        "a rooted mage's own Blink is refused"
    );
}

/// A creature's untriggered Dominate Mind (7645) on a target above its level cap is refused with
/// `SPELL_FAILED_HIGHLEVEL` before it starts, and a creature that holds a pet starts no summon
/// (`SPELL_FAILED_ALREADY_HAVE_SUMMON`): the effect and aura switches run for every cast.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5644-5660, :5810-5835)
#[tokio::test]
async fn a_creature_untriggered_cast_runs_the_effect_and_aura_switches() {
    const DOMINATE_MIND: u32 = 7645;
    const SUMMON_DEMON: u32 = 900_102;
    /// `SPELL_EFFECT_SUMMON_DEMON`.
    const EFFECT_SUMMON_DEMON: i32 = 112;
    let mut dominate = spell(DOMINATE_MIND);
    dominate.effect = [EFFECT_APPLY_AURA, 0, 0];
    dominate.apply_aura = [AURA_MOD_CHARM, 0, 0];
    dominate.implicit_target_a = [TARGET_UNIT_ENEMY, 0, 0];
    dominate.base_points = [24, 0, 0];
    dominate.base_dice = [1, 0, 0];
    dominate.die_sides = [1, 0, 0];
    dominate.real_points_per_level = [1.0, 0.0, 0.0];
    dominate.base_level = 10;
    dominate.spell_level = 10;
    let mut demon = spell(SUMMON_DEMON);
    demon.effect = [EFFECT_SUMMON_DEMON, 0, 0];
    demon.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    demon.misc_value = [416, 0, 0];
    let mut fixture = TestMap::new().with_spells([dominate, demon]);
    let witch = fixture.spawn_creature(|creature| creature.level = 30);
    let veteran = fixture.spawn_player(|player| player.level = 26);
    let now = Instant::now();

    assert_eq!(
        fixture
            .map()
            .start_creature_cast(witch, DOMINATE_MIND, veteran, now, false, false),
        Err(Reason::HIGHLEVEL),
        "a level-26 target is above the charm's 25"
    );

    let imp = fixture.spawn_creature(|_| {});
    fixture.map().sim.controlled.insert(
        imp,
        pets::Controlled {
            owner: witch,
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
            aspect: pets::Aspect::SummonPet(pets::SummonPet {
                pet_number: 1,
                name: "Imp".to_owned(),
                level: 30,
                created_by_spell: 0,
            }),
        },
    );
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(witch, SUMMON_DEMON, witch, now, false, false),
        Err(Reason::ALREADY_HAVE_SUMMON),
        "a creature that holds a pet summons no other"
    );
}

/// Cannibalize (20577) needs an edible corpse within its range: a dead humanoid or undead creature
/// the caster cannot assist, a dead player, or a player's corpse. With none — or only a dead beast,
/// or one too far — the cast is `SPELL_FAILED_NO_EDIBLE_CORPSES`; the corpse it finds must also
/// pass `Spell::CheckTarget`, so an untargetable one refuses it too.
///
/// Live: Cannibalize 20577 `Effect = {3, 0, 0}`, no implicit targets, `rangeIndex = 12`,
/// `TargetCreatureType = 96` (humanoid | undead), `AttributesEx2 = 0x1` (may target the dead).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5205-5226) over
/// `Spell::FindCorpseUsing` (:513-531) and classic/src/game/Grids/GridNotifiers.h
/// `CannibalizeObjectCheck` (:548-573)
#[tokio::test]
async fn cannibalize_needs_an_edible_corpse_in_reach() {
    const CANNIBALIZE: u32 = 20_577;
    /// `SpellRange.dbc` row 12, five yards.
    const RANGE_5: u32 = 12;
    /// `CREATURE_TYPE_BEAST`, `CREATURE_TYPE_HUMANOID`.
    const BEAST: u8 = 1;
    const HUMANOID: u8 = 7;
    /// `UNIT_FLAG_UNTARGETABLE`.
    const UNTARGETABLE: u32 = 0x0001_0000;
    let mut cannibalize = spell(CANNIBALIZE);
    cannibalize.effect = [EFFECT_DUMMY, 0, 0];
    cannibalize.range_index = RANGE_5;
    cannibalize.target_creature_type = 96;
    cannibalize.attributes_ex2 = 0x1;
    let mut fixture = TestMap::new()
        .with_spells([cannibalize])
        .with_dbc(|dbc| dbc.push_spell_range(RANGE_5, 0.0, 5.0));
    let undead = fixture.spawn_player(|player| {
        player.level = 60;
        player.spells.push(CANNIBALIZE);
    });
    let corpse = |fixture: &mut TestMap, x: f32, creature_type: u8, flags: u32| {
        fixture.spawn_creature(|creature| {
            creature.position.x = x;
            creature.health = 0;
            creature.creature_type = creature_type;
            creature.unit_flags |= flags;
        })
    };
    let attempt = |fixture: &mut TestMap| {
        let _ = fixture.drain_packets(undead);
        let _ = cast_state::begin_cast(fixture.map(), undead, CANNIBALIZE, None, None, None, None);
        let failure = last_failure(fixture, undead);
        fixture.map().sim.cast.pending.remove(&undead);
        fixture.map().sim.cast.channels.remove(&undead);
        failure
    };

    assert_eq!(
        attempt(&mut fixture),
        Some(Reason::NO_EDIBLE_CORPSES.get()),
        "nothing to eat"
    );
    let wolf = corpse(&mut fixture, 2.0, BEAST, 0);
    let far = corpse(&mut fixture, 12.0, HUMANOID, 0);
    assert_eq!(
        attempt(&mut fixture),
        Some(Reason::NO_EDIBLE_CORPSES.get()),
        "a beast is no food, and a humanoid twelve yards off is out of reach"
    );
    let shrouded = corpse(&mut fixture, 3.0, HUMANOID, UNTARGETABLE);
    assert_eq!(
        attempt(&mut fixture),
        Some(Reason::NO_EDIBLE_CORPSES.get()),
        "the corpse found must pass the target check"
    );
    fixture.map().sim.map.remove(shrouded);
    let _bandit = corpse(&mut fixture, 3.0, HUMANOID, 0);
    assert_eq!(
        attempt(&mut fixture),
        None,
        "a dead humanoid in reach is eaten"
    );
    let _ = (wolf, far);
}
