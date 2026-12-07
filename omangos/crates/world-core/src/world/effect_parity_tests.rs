//! Spell-effect and aura-handler arms upstream hard-codes by spell id: the class/racial DUMMY
//! effects (Last Stand, Blood Fury, Berserking), the current-health half of
//! `HandleAuraModIncreaseHealth`, the Zandalarian trinkets' full-stack buffs and their per-proc
//! wear-down.

use super::harness::TestMap;
use super::{aura_state, cast_state};
use crate::entities::Entity;
use crate::spells;
use shared::ObjectGuid;
use tokio::time::Instant;

/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_TRIGGER_SPELL`.
const EFFECT_TRIGGER_SPELL: i32 = 64;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `SPELL_AURA_DUMMY`.
const AURA_DUMMY: u32 = 4;
/// `SPELL_AURA_MOD_DAMAGE_DONE`.
const AURA_MOD_DAMAGE_DONE: u32 = 13;
/// `SPELL_AURA_MOD_RESISTANCE`.
const AURA_MOD_RESISTANCE: u32 = 22;
/// `SPELL_AURA_MOD_INCREASE_HEALTH`.
const AURA_MOD_INCREASE_HEALTH: u32 = 34;
/// `SPELL_AURA_MOD_CASTING_SPEED_NOT_STACK`.
const AURA_MOD_CASTING_SPEED: u32 = 65;
/// `SPELL_AURA_MOD_ATTACK_POWER`.
const AURA_MOD_ATTACK_POWER: u32 = 99;
/// `SPELL_AURA_MOD_HEALING_PCT`.
const AURA_MOD_HEALING_PCT: u32 = 118;
/// `SPELL_AURA_MOD_MELEE_HASTE`.
const AURA_MOD_MELEE_HASTE: u32 = 138;
/// `SPELL_AURA_MOD_RANGED_HASTE`.
const AURA_MOD_RANGED_HASTE: u32 = 140;

/// A self-cast DUMMY spell, `points` its effect value.
fn self_dummy(id: u32, points: i32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [EFFECT_DUMMY, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    spell.base_points = [points - 1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell
}

/// A self-applied aura spell carrying `auras` (kind, misc, amount) in its slots.
fn self_aura(id: u32, auras: &[(u32, i32, i32)]) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    for (slot, &(kind, misc, amount)) in auras.iter().enumerate().take(3) {
        if let Some(effect) = spell.effect.get_mut(slot) {
            *effect = EFFECT_APPLY_AURA;
        }
        if let Some(target) = spell.implicit_target_a.get_mut(slot) {
            *target = TARGET_UNIT_CASTER;
        }
        if let Some(aura) = spell.apply_aura.get_mut(slot) {
            *aura = kind;
        }
        if let Some(value) = spell.misc_value.get_mut(slot) {
            *value = misc;
        }
        if let Some(points) = spell.base_points.get_mut(slot) {
            *points = amount - 1;
        }
        if let Some(dice) = spell.base_dice.get_mut(slot) {
            *dice = 1;
        }
    }
    spell
}

/// A player with `health` of `max` health and a matching base pool, so a stat recompute keeps
/// the maximum where the test put it.
fn player_with_health(fixture: &mut TestMap, race: u8, health: u32, max: u32) -> ObjectGuid {
    let player = fixture.spawn_player(|player| {
        player.race = race;
        player.level = 60;
        player.base_health = max;
        player.max_health = max;
        player.health = max;
    });
    // Whatever the fixture's stamina adds on top of the base pool comes back off the base, so the
    // recomputed maximum is exactly `max`.
    aura_state::refresh_aura_modifiers(fixture.map(), player);
    let derived = vitals(fixture, player).1;
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
        p.base_health = max - (derived - max);
    }
    aura_state::refresh_aura_modifiers(fixture.map(), player);
    set_health(fixture, player, health);
    assert_eq!(vitals(fixture, player), (health, max));
    player
}

fn vitals(fixture: &mut TestMap, who: ObjectGuid) -> (u32, u32) {
    fixture
        .map()
        .sim
        .map
        .get(who)
        .map_or((0, 0), |unit| (unit.health(), unit.max_health()))
}

fn set_health(fixture: &mut TestMap, who: ObjectGuid, health: u32) {
    if let Some(unit) = fixture.map().sim.map.get_mut(who) {
        unit.set_health(health);
    }
}

/// The `(kind, amount)` modifiers and stack count of `spell` on `who`, if it holds it.
fn holder(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> Option<(Vec<(u32, i32)>, u32)> {
    fixture
        .map()
        .sim
        .aura
        .book
        .of(who)
        .iter()
        .find(|aura| aura.spell == spell)
        .map(|aura| {
            (
                aura.modifiers
                    .iter()
                    .map(|&(kind, _, amount)| (kind, amount))
                    .collect(),
                aura.stacks,
            )
        })
}

/// Last Stand's DUMMY casts 12976 with 30% of the warrior's maximum health, and that aura raises
/// current health along with the maximum: 3000/3000 becomes 3900/3900. Taking a hit down to 3500
/// and losing the buff gives the amount back off current health too — 2600/3000, not a clamp to
/// 3000/3000.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 12975`) +
/// classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth` (`case 12976`)
#[tokio::test]
async fn last_stand_raises_current_and_maximum_health_and_takes_both_back() {
    const LAST_STAND: u32 = 12_975;
    const LAST_STAND_HEALTH: u32 = 12_976;
    let mut health_aura = self_aura(LAST_STAND_HEALTH, &[(AURA_MOD_INCREASE_HEALTH, 0, 1)]);
    // The live row carries 0 base points and 0 dice: the amount only ever arrives custom.
    health_aura.base_points = [0, 0, 0];
    health_aura.base_dice = [0, 0, 0];
    let mut fixture = TestMap::new().with_spells([self_dummy(LAST_STAND, 1), health_aura]);
    let warrior = player_with_health(&mut fixture, 1, 3000, 3000);

    cast_state::execute_cast(
        fixture.map(),
        warrior,
        LAST_STAND,
        warrior,
        0,
        None,
        None,
        true,
    );

    assert_eq!(vitals(&mut fixture, warrior), (3900, 3900));
    set_health(&mut fixture, warrior, 3500);
    aura_state::remove_aura(fixture.map(), warrior, LAST_STAND_HEALTH);
    assert_eq!(vitals(&mut fixture, warrior), (2600, 3000));
}

/// Warchief's Blessing adds its 300 to current health as well as to the maximum: 4000/4000
/// becomes 4300/4300, not 4000/4300.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraModIncreaseHealth`
/// (`case 16609`)
#[tokio::test]
async fn warchiefs_blessing_raises_current_health_with_the_maximum() {
    const WARCHIEFS_BLESSING: u32 = 16_609;
    let blessing = self_aura(WARCHIEFS_BLESSING, &[(AURA_MOD_INCREASE_HEALTH, 0, 300)]);
    let mut fixture = TestMap::new().with_spells([blessing.clone()]);
    let player = player_with_health(&mut fixture, 2, 4000, 4000);

    aura_state::apply_spell_auras(
        fixture.map(),
        player,
        player,
        &blessing,
        0,
        spells::ALL_EFFECTS,
    );

    assert_eq!(vitals(&mut fixture, player), (4300, 4300));
}

/// A low warrior losing Last Stand drops to 1 health rather than below it.
///
/// upstream: `Aura::HandleAuraModIncreaseHealth` — `else target->SetHealth(1)`
#[tokio::test]
async fn losing_last_stand_never_takes_a_warrior_below_one_health() {
    const LAST_STAND_HEALTH: u32 = 12_976;
    let health_aura = self_aura(LAST_STAND_HEALTH, &[(AURA_MOD_INCREASE_HEALTH, 0, 900)]);
    let mut fixture = TestMap::new().with_spells([health_aura.clone()]);
    let warrior = player_with_health(&mut fixture, 1, 3000, 3000);
    aura_state::apply_spell_auras(
        fixture.map(),
        warrior,
        warrior,
        &health_aura,
        0,
        spells::ALL_EFFECTS,
    );
    set_health(&mut fixture, warrior, 600);

    aura_state::remove_aura(fixture.map(), warrior, LAST_STAND_HEALTH);

    assert_eq!(vitals(&mut fixture, warrior), (1, 3000));
}

/// Orc Blood Fury applies the 23230 debuff and casts 23234 with `25 × AP / 100` attack power.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 20572`)
#[tokio::test]
async fn blood_fury_grants_its_percentage_of_attack_power_and_the_healing_debuff() {
    const BLOOD_FURY: u32 = 20_572;
    const BLOOD_FURY_DEBUFF: u32 = 23_230;
    const BLOOD_FURY_AP: u32 = 23_234;
    let debuff = self_aura(BLOOD_FURY_DEBUFF, &[(AURA_MOD_HEALING_PCT, 127, -50)]);
    let attack_power = self_aura(BLOOD_FURY_AP, &[(AURA_MOD_ATTACK_POWER, 0, 0)]);
    let mut fixture =
        TestMap::new().with_spells([self_dummy(BLOOD_FURY, 25), debuff, attack_power]);
    let orc = player_with_health(&mut fixture, 2, 1000, 1000);
    let total_ap = fixture.map().total_melee_attack_power(orc);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the test mirrors upstream's uint32 truncation"
    )]
    let expected = (25.0 * total_ap / 100.0) as i32;
    assert!(
        expected > 0,
        "the fixture warrior has attack power to scale"
    );

    cast_state::execute_cast(fixture.map(), orc, BLOOD_FURY, orc, 0, None, None, true);

    assert!(holder(&mut fixture, orc, BLOOD_FURY_DEBUFF).is_some());
    let granted = holder(&mut fixture, orc, BLOOD_FURY_AP).map(|(mods, _)| mods);
    assert_eq!(granted, Some(vec![(AURA_MOD_ATTACK_POWER, expected)]));
}

/// Troll Berserking at 30% health hastes melee, ranged and casting by the full 30%; at full health
/// by 10%; at 70% health by `10 + 30 / 3 = 20%`.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy`
/// (`SPELLFAMILY_GENERIC`, `case 1661`)
#[tokio::test]
async fn berserking_hastes_by_missing_health() {
    const BERSERKING: u32 = 26_296;
    const BERSERKING_HASTE: u32 = 26_635;
    for (health, expected) in [(300, 30), (1000, 10), (700, 20)] {
        let mut racial = self_dummy(BERSERKING, 25);
        racial.icon_id = 1661;
        let mut haste = self_aura(
            BERSERKING_HASTE,
            &[
                (AURA_MOD_MELEE_HASTE, 0, 10),
                (AURA_MOD_RANGED_HASTE, 0, 5),
                (AURA_MOD_CASTING_SPEED, 0, 5),
            ],
        );
        haste.icon_id = 1661;
        haste.caster_aura_state = 3;
        let mut fixture = TestMap::new().with_spells([racial, haste]);
        let troll = player_with_health(&mut fixture, 8, health, 1000);

        cast_state::execute_cast(fixture.map(), troll, BERSERKING, troll, 0, None, None, true);

        let granted = holder(&mut fixture, troll, BERSERKING_HASTE).map(|(mods, _)| mods);
        assert_eq!(
            granted,
            Some(vec![
                (AURA_MOD_MELEE_HASTE, expected),
                (AURA_MOD_RANGED_HASTE, expected),
                (AURA_MOD_CASTING_SPEED, expected),
            ]),
            "{health}/1000 health"
        );
    }
}

/// Zandalarian Hero Badge's `TRIGGER_SPELL` names the bare dummy 29284; upstream swaps it for 24575
/// Brittle Armor, which lands at its full 10 stacks: +2000 armor.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectTriggerSpell`
/// (`case 29284`) + classic/src/game/Spells/SpellAuras.cpp `SpellAuraHolder::SpellAuraHolder`
/// (`case 24575: m_stackAmount = StackAmount`)
#[tokio::test]
async fn hero_badge_lands_brittle_armor_at_full_stack() {
    const HERO_BADGE: u32 = 24_574;
    const BRITTLE_ARMOR_DUMMY: u32 = 29_284;
    const BRITTLE_ARMOR: u32 = 24_575;
    let mut badge = spells::SpellTemplate::test_zeroed();
    badge.id = HERO_BADGE;
    badge.effect = [EFFECT_TRIGGER_SPELL, 0, 0];
    badge.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    badge.effect_trigger_spell = [BRITTLE_ARMOR_DUMMY, 0, 0];
    let mut armor = self_aura(BRITTLE_ARMOR, &[(AURA_MOD_RESISTANCE, 1, 200)]);
    armor.stack_amount = 10;
    let mut fixture =
        TestMap::new().with_spells([badge, self_dummy(BRITTLE_ARMOR_DUMMY, 1), armor]);
    let warrior = player_with_health(&mut fixture, 1, 1000, 1000);

    cast_state::execute_cast(
        fixture.map(),
        warrior,
        HERO_BADGE,
        warrior,
        0,
        None,
        None,
        true,
    );

    assert_eq!(
        holder(&mut fixture, warrior, BRITTLE_ARMOR),
        Some((vec![(AURA_MOD_RESISTANCE, 2000)], 10))
    );
}

/// Brittle Armor's and Mercurial Shield's per-hit script effects (24590 / 26465, the spells their
/// stacking buffs proc) each wear ONE stack off the buff — 24575 / 26464 — instead of doing
/// nothing, so the badge and scarab buffs fade hit by hit as they should.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectScriptEffect`
/// (`case 24590` / `case 26465` — `unitTarget->RemoveAuraHolderFromStack(24575 / 26464)`)
#[tokio::test]
async fn brittle_armor_and_mercurial_shield_wear_one_stack_per_script_effect() {
    /// `SPELL_EFFECT_SCRIPT_EFFECT`.
    const EFFECT_SCRIPT_EFFECT: i32 = 77;
    let script = |id: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_SCRIPT_EFFECT, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell
    };
    for (buff_id, wear_id, stacks) in [(24_575, 24_590, 10), (26_464, 26_465, 6)] {
        let mut buff = self_aura(buff_id, &[(AURA_MOD_RESISTANCE, 1, 200)]);
        buff.stack_amount = stacks;
        let mut fixture = TestMap::new().with_spells([buff.clone(), script(wear_id)]);
        let warrior = player_with_health(&mut fixture, 1, 1000, 1000);
        aura_state::apply_spell_auras(
            fixture.map(),
            warrior,
            warrior,
            &buff,
            0,
            spells::ALL_EFFECTS,
        );
        assert_eq!(
            holder(&mut fixture, warrior, buff_id).map(|(_, held)| held),
            Some(stacks),
            "{buff_id} lands at full stack"
        );

        cast_state::execute_cast(
            fixture.map(),
            warrior,
            wear_id,
            warrior,
            0,
            None,
            None,
            true,
        );

        assert_eq!(
            holder(&mut fixture, warrior, buff_id).map(|(_, held)| held),
            Some(stacks - 1),
            "{wear_id} wears one stack off {buff_id}"
        );
    }
}

/// How many of `casts` casts of a self `TRIGGER_SPELL` naming `trigger` land `trigger`'s marker
/// aura on the caster.
fn triggered_landings(trigger: u32, casts: u32) -> u32 {
    const PARENT: u32 = 900_081;
    let mut parent = spells::SpellTemplate::test_zeroed();
    parent.id = PARENT;
    parent.effect = [EFFECT_TRIGGER_SPELL, 0, 0];
    parent.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    parent.effect_trigger_spell = [trigger, 0, 0];
    let marker = self_aura(trigger, &[(AURA_MOD_RESISTANCE, 1, 1)]);
    let mut fixture = TestMap::new().with_spells([parent, marker]);
    let caster = player_with_health(&mut fixture, 1, 1000, 1000);
    let mut landed = 0;
    for _ in 0..casts {
        cast_state::execute_cast(fixture.map(), caster, PARENT, caster, 0, None, None, true);
        if holder(&mut fixture, caster, trigger).is_some() {
            landed += 1;
        }
        aura_state::remove_aura(fixture.map(), caster, trigger);
    }
    landed
}

/// Temporal Parasite Summon #2 / #3 (16630 / 16631): the DBC chance is 101%, so upstream's
/// `EffectTriggerSpell` rolls the described 67% / 34% itself (`urand(0, 100) < 67` / `< 34`).
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectTriggerSpell`
/// (`case 16630` / `case 16631`)
#[tokio::test]
async fn temporal_parasite_summons_roll_their_described_chances() {
    // 67 / 101 and 34 / 101 of 600: about 398 and 202.
    let second = triggered_landings(16_630, 600);
    let third = triggered_landings(16_631, 600);
    assert!(
        (330..=470).contains(&second),
        "16630 landed {second} of 600"
    );
    assert!((140..=270).contains(&third), "16631 landed {third} of 600");
}

/// Sayge's Dark Fortune of * (23770) is skipped outright: upstream says the triggered spell does
/// not exist.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectTriggerSpell` (`case 23770`)
#[tokio::test]
async fn sayges_dark_fortune_trigger_is_skipped() {
    assert_eq!(triggered_landings(23_770, 5), 0);
}

/// Zandalarian Hero Charm's dummy aura casts Unstable Power at its full 12 stacks; each qualifying
/// spell wears one stack off (but not the buff's own spell), and losing the dummy strips it.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraDummy` (`case 24658`) +
/// classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::HandleDummyAuraProc` (`case 24658`)
#[tokio::test]
async fn hero_charm_grants_unstable_power_at_full_stack_and_wears_it_down() {
    const HERO_CHARM: u32 = 24_658;
    const UNSTABLE_POWER: u32 = 24_659;
    const SOME_SPELL: u32 = 133;
    let charm = self_aura(HERO_CHARM, &[(AURA_DUMMY, 0, 0)]);
    let mut buff = self_aura(UNSTABLE_POWER, &[(AURA_MOD_DAMAGE_DONE, 126, 17)]);
    buff.stack_amount = 12;
    let mut fixture = TestMap::new().with_spells([charm.clone(), buff]);
    let mage = player_with_health(&mut fixture, 1, 1000, 1000);
    let mob = fixture.spawn_creature(|_| {});

    aura_state::apply_spell_auras(fixture.map(), mage, mage, &charm, 0, spells::ALL_EFFECTS);
    assert_eq!(
        holder(&mut fixture, mage, UNSTABLE_POWER),
        Some((vec![(AURA_MOD_DAMAGE_DONE, 17 * 12)], 12))
    );

    let now = Instant::now();
    fixture
        .map()
        .handle_dummy_aura_proc(mage, mob, HERO_CHARM, 0, UNSTABLE_POWER, 0, now);
    assert_eq!(
        holder(&mut fixture, mage, UNSTABLE_POWER).map(|(_, stacks)| stacks),
        Some(12),
        "the buff's own spell never wears it"
    );
    fixture
        .map()
        .handle_dummy_aura_proc(mage, mob, HERO_CHARM, 0, SOME_SPELL, 0, now);
    assert_eq!(
        holder(&mut fixture, mage, UNSTABLE_POWER),
        Some((vec![(AURA_MOD_DAMAGE_DONE, 17 * 11)], 11))
    );

    aura_state::remove_aura(fixture.map(), mage, HERO_CHARM);
    assert_eq!(holder(&mut fixture, mage, UNSTABLE_POWER), None);
}

/// Zandalarian Hero Medallion's dummy aura casts Restless Strength at 20 stacks; every hit wears
/// one off.
///
/// upstream: `Aura::HandleAuraDummy` / `Unit::HandleDummyAuraProc` (`case 24661`)
#[tokio::test]
async fn hero_medallion_grants_restless_strength_at_full_stack_and_wears_it_down() {
    const HERO_MEDALLION: u32 = 24_661;
    const RESTLESS_STRENGTH: u32 = 24_662;
    let medallion = self_aura(HERO_MEDALLION, &[(AURA_DUMMY, 0, 0)]);
    let mut buff = self_aura(RESTLESS_STRENGTH, &[(AURA_MOD_DAMAGE_DONE, 1, 2)]);
    buff.stack_amount = 20;
    let mut fixture = TestMap::new().with_spells([medallion.clone(), buff]);
    let warrior = player_with_health(&mut fixture, 1, 1000, 1000);
    let mob = fixture.spawn_creature(|_| {});

    aura_state::apply_spell_auras(
        fixture.map(),
        warrior,
        warrior,
        &medallion,
        0,
        spells::ALL_EFFECTS,
    );
    assert_eq!(
        holder(&mut fixture, warrior, RESTLESS_STRENGTH).map(|(_, stacks)| stacks),
        Some(20)
    );
    fixture
        .map()
        .handle_dummy_aura_proc(warrior, mob, HERO_MEDALLION, 0, 0, 0, Instant::now());
    assert_eq!(
        holder(&mut fixture, warrior, RESTLESS_STRENGTH).map(|(_, stacks)| stacks),
        Some(19)
    );
}

/// `SPELL_EFFECT_SCHOOL_DAMAGE`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;

/// A level-60 caster creature and `count` level-60 players with 20000 health.
fn caster_and_victims(fixture: &mut TestMap, count: usize) -> (ObjectGuid, Vec<ObjectGuid>) {
    let caster = fixture.spawn_creature(|creature| {
        creature.level = 60;
        // A hostile faction, so the players are valid victims.
        creature.faction = 21;
    });
    let victims = (0..count)
        .map(|_| player_with_health(fixture, 1, 20_000, 20_000))
        .collect();
    (caster, victims)
}

/// A generic one-effect magic school-damage spell of `points`.
fn school_damage(id: u32, school: u8, points: i32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.school = school;
    spell.dmg_class = 1;
    spell.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    // `TARGET_UNIT_ENEMY`.
    spell.implicit_target_a = [6, 0, 0];
    spell.base_points = [points - 1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell
}

/// Thane Korth'azz's Meteor (28884) and the Anubisath Defender's (26558) split their damage across
/// every struck target, like the other two ids of the same arm: 1000 over four players is 250 each
/// (375 on a crit), never the whole 1000.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSchoolDMG`
/// (`case 24340: case 26558: case 28884: case 26789:` — `damage /= count`)
#[tokio::test]
async fn every_meteor_id_splits_its_damage_across_the_struck_targets() {
    for id in [24_340, 26_558, 28_884, 26_789] {
        let meteor = school_damage(id, 2, 1000);
        let mut fixture = TestMap::new().with_spells([meteor.clone()]);
        let (caster, victims) = caster_and_victims(&mut fixture, 4);
        let hit: Vec<(ObjectGuid, u8)> = victims.iter().map(|&victim| (victim, 0)).collect();
        let first = victims.first().copied().expect("four victims");

        fixture
            .map()
            .apply_landings(caster, &meteor, first, 0, None, &hit, Instant::now());

        for victim in victims {
            let taken = 20_000 - vitals(&mut fixture, victim).0;
            assert!(
                taken > 0 && taken <= 375,
                "spell {id}: each of four takes a quarter of 1000, took {taken}"
            );
        }
    }
}

/// General Rajaxx's Thundercrash replaces its zero damage with half the struck unit's health and
/// doubles Rajaxx's threat on it first: a 6000-health raider takes 3000 (4500 on a crit).
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSchoolDMG` (`case 25599`)
#[tokio::test]
async fn thundercrash_halves_the_targets_health_and_doubles_its_threat() {
    const THUNDERCRASH: u32 = 25_599;
    let mut thundercrash = school_damage(THUNDERCRASH, 3, 1);
    thundercrash.base_points = [0, 0, 0];
    thundercrash.base_dice = [0, 0, 0];
    let mut fixture = TestMap::new().with_spells([thundercrash.clone()]);
    let (rajaxx, victims) = caster_and_victims(&mut fixture, 1);
    let victim = victims.first().copied().expect("one victim");
    set_health(&mut fixture, victim, 6000);
    super::threat_state::add_threat(fixture.map(), rajaxx, victim, 100.0, Instant::now());

    fixture.map().apply_landings(
        rajaxx,
        &thundercrash,
        victim,
        0,
        None,
        &[(victim, 0)],
        Instant::now(),
    );

    let taken = 6000 - vitals(&mut fixture, victim).0;
    assert!(taken == 3000 || taken == 4500, "half of 6000, took {taken}");
    let threat = fixture
        .map()
        .sim
        .threat_state
        .table
        .get(&rajaxx)
        .and_then(|list| list.get(&victim))
        .copied();
    assert_eq!(threat, Some(200.0));
}

/// A caster at the origin facing +x.
fn caster_at_origin() -> crate::entities::Position {
    crate::entities::Position {
        map: 0,
        zone: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
    }
}

fn planar_distance(at: crate::entities::Position, x: f32, y: f32) -> f32 {
    (at.x - x).hypot(at.y - y)
}

/// A wild summon with a destination (C'Thun's compass-point Eye Tentacles, every DB-location and
/// minion-position summon) puts its first creature ON the destination and the rest at random
/// points within the effect radius of it — never on the caster.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonWild`
/// (`if (m_targets.m_targetMask & TARGET_FLAG_DEST_LOCATION)`: count 0 at `m_destPos`, the rest
/// `GetRandomPoint(center, radius)`)
#[test]
fn a_wild_summon_lands_on_its_destination() {
    let caster = caster_at_origin();
    let dest = Some((30.0, 10.0, 2.0));
    let mut rng = rand::rng();

    let first = super::wild_summon_position(caster, dest, 5.0, 0, &mut rng);
    assert_eq!((first.x, first.y, first.z), (30.0, 10.0, 2.0));
    for index in 1..8 {
        let next = super::wild_summon_position(caster, dest, 5.0, index, &mut rng);
        assert!(
            planar_distance(next, 30.0, 10.0) <= 5.0,
            "summon {index} scatters around the destination, landed at {next:?}"
        );
    }
}

/// With no destination every wild summon lands at the close point `radius` yards ahead of the
/// caster (on the caster when the radius is 0).
///
/// upstream: `Spell::EffectSummonWild` — `GetClosePoint(px, py, pz, 0.0f, radius)`, else the
/// caster's own position
#[test]
fn a_wild_summon_without_destination_lands_ahead_of_the_caster() {
    let caster = caster_at_origin();
    let mut rng = rand::rng();
    for index in 0..3 {
        let at = super::wild_summon_position(caster, None, 5.0, index, &mut rng);
        assert!(
            planar_distance(at, 5.0, 0.0) < 0.001,
            "summon {index} at {at:?}"
        );
    }
    let at = super::wild_summon_position(caster, None, 0.0, 2, &mut rng);
    assert!(planar_distance(at, 0.0, 0.0) < 0.001);
}

/// Inferno's Infernal crashes down on the targeted ground point, not on the warlock.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonDemon` —
/// `x/y/z = m_targets.m_destPos`
#[test]
fn an_infernal_lands_on_the_targeted_ground() {
    let at = super::summon_demon_position(caster_at_origin(), Some((30.0, 10.0, 2.0)));
    assert_eq!((at.x, at.y, at.z), (30.0, 10.0, 2.0));
}

/// A `TARGET_LOCATION_DATABASE` spell's destination is its `spell_target_position` row, which the
/// effects that read the cast's destination then use — a DB-located wild summon lands there, and a
/// face-caster teleport moves its target there.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SetTargetMap`
/// (`case TARGET_LOCATION_DATABASE`)
#[tokio::test]
async fn a_database_located_spell_resolves_its_destination_from_the_row() {
    /// `SPELL_EFFECT_TELEPORT_UNITS_FACE_CASTER`.
    const EFFECT_TELEPORT_UNITS_FACE_CASTER: i32 = 43;
    const SPELL: u32 = 900_017;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SPELL;
    spell.effect = [EFFECT_TELEPORT_UNITS_FACE_CASTER, 0, 0];
    // The live rows' shape: the unit to move in A (`TARGET_UNIT`), the row's spot in B.
    spell.implicit_target_a = [25, 0, 0];
    spell.implicit_target_b = [17, 0, 0];
    let mut fixture = TestMap::new();
    let map_id = fixture.map().sim.map_id;
    let mut store = spells::SpellStore::from_templates([spell]);
    store.insert_target_position(
        SPELL,
        spells::SpellTargetPosition {
            map: map_id,
            x: 30.0,
            y: 10.0,
            z: 2.0,
            orientation: 0.0,
        },
    );
    fixture.map().sim.spell_store = std::sync::Arc::new(store);
    let player = player_with_health(&mut fixture, 1, 1000, 1000);

    cast_state::execute_cast(fixture.map(), player, SPELL, player, 0, None, None, true);

    let at = fixture.map().sim.map.get(player).map(Entity::position);
    assert_eq!(at.map(|at| (at.x, at.y, at.z)), Some((30.0, 10.0, 2.0)));
}

/// `SPELL_SCHOOL_SHADOW`.
const SCHOOL_SHADOW: u8 = 5;
/// The shadow school's mask bit.
const SHADOW_MASK: i32 = 1 << 5;

fn mana_of(fixture: &mut TestMap, who: ObjectGuid) -> u32 {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(player)) => player.power,
        Some(Entity::Creature(creature)) => creature.mana,
        _ => 0,
    }
}

/// Dark Pact folds the warlock's shadow damage through its spell-power coefficient: with a 0.5
/// coefficient, +300 shadow damage turns a 250-point drain into `250 + 0.5 × 300 = 400`, taken from
/// the imp and given to the warlock.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain`
/// (`SpellDamageBonusDone` / `SpellDamageBonusTaken` before the cap)
#[tokio::test]
async fn dark_pact_drains_with_the_warlocks_spell_damage() {
    /// `SPELL_EFFECT_POWER_DRAIN`.
    const EFFECT_POWER_DRAIN: i32 = 8;
    const DARK_PACT: u32 = 18_938;
    const SHADOW_POWER: u32 = 900_021;
    let mut dark_pact = spells::SpellTemplate::test_zeroed();
    dark_pact.id = DARK_PACT;
    dark_pact.school = SCHOOL_SHADOW;
    dark_pact.dmg_class = 1;
    dark_pact.family_name = 5;
    dark_pact.effect = [EFFECT_POWER_DRAIN, 0, 0];
    dark_pact.implicit_target_a = [6, 0, 0];
    dark_pact.base_points = [249, 0, 0];
    dark_pact.base_dice = [1, 0, 0];
    dark_pact.effect_multiple_value = [1.0, 0.0, 0.0];
    dark_pact.bonus_coefficient = [0.5, 0.0, 0.0];
    let shadow_power = self_aura(SHADOW_POWER, &[(AURA_MOD_DAMAGE_DONE, SHADOW_MASK, 300)]);
    let mut fixture = TestMap::new().with_spells([dark_pact.clone(), shadow_power.clone()]);
    let warlock = fixture.spawn_player(|player| {
        player.class = 9;
        player.level = 60;
        player.max_power = 5000;
        player.power = 0;
    });
    let imp = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.power_type = 0;
        creature.max_mana = 2000;
        creature.mana = 2000;
    });
    aura_state::apply_spell_auras(
        fixture.map(),
        warlock,
        warlock,
        &shadow_power,
        0,
        spells::ALL_EFFECTS,
    );
    // The stat recompute the aura ran re-derived the mana pool; give it room again.
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(warlock) {
        player.max_power = 5000;
        player.power = 0;
    }

    fixture
        .map()
        .effect_power_drain(warlock, &dark_pact, imp, 0, 0);

    assert_eq!(mana_of(&mut fixture, imp), 2000 - 400);
    assert_eq!(mana_of(&mut fixture, warlock), 400);
}

/// A totem's spell takes its OWNER's done bonuses: a Searing Totem's bolt carries the shaman's
/// +spell damage and a Healing Stream Totem's heal his +healing, exactly as if the shaman cast it.
/// A Jewellery statue (`TOTEM_STATUE`) is no totem in that sense and keeps its own (none).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellDamageBonusDone` (:7040-7045) /
/// `Unit::SpellHealingBonusDone` (:7199-7202) — "For totems get damage bonus from owner (statue
/// isn't totem in fact)"
#[tokio::test]
async fn a_totems_spell_takes_its_owners_done_bonus_but_a_statues_does_not() {
    /// `SPELL_AURA_MOD_HEALING_DONE`.
    const AURA_MOD_HEALING_DONE: u32 = 135;
    const SHADOW_POWER: u32 = 900_061;
    const HEALING_POWER: u32 = 900_062;
    let mut bolt = spells::SpellTemplate::test_zeroed();
    bolt.id = 900_063;
    bolt.school = SCHOOL_SHADOW;
    bolt.dmg_class = 1;
    bolt.effect = [EFFECT_SCHOOL_DAMAGE, 0, 0];
    bolt.bonus_coefficient = [0.5, 0.0, 0.0];
    let mut heal = bolt.clone();
    heal.id = 900_064;
    heal.effect = [10, 0, 0]; // SPELL_EFFECT_HEAL
    let shadow_power = self_aura(SHADOW_POWER, &[(AURA_MOD_DAMAGE_DONE, SHADOW_MASK, 300)]);
    let healing_power = self_aura(HEALING_POWER, &[(AURA_MOD_HEALING_DONE, 127, 300)]);
    let mut fixture = TestMap::new().with_spells([
        bolt.clone(),
        heal.clone(),
        shadow_power.clone(),
        healing_power.clone(),
    ]);
    let shaman = fixture.spawn_player(|player| {
        player.class = 7;
        player.level = 60;
    });
    let totem = fixture.spawn_creature(|creature| creature.level = 60);
    let victim = fixture.spawn_creature(|creature| creature.level = 60);
    for buff in [&shadow_power, &healing_power] {
        aura_state::apply_spell_auras(fixture.map(), shaman, shaman, buff, 0, spells::ALL_EFFECTS);
    }
    fixture.map().sim.totem_owner.insert(totem, shaman);
    let done = |fixture: &mut TestMap, caster| {
        (
            fixture
                .map()
                .spell_damage_bonus_done(caster, victim, &bolt, 0, 100, false, false),
            fixture
                .map()
                .spell_healing_bonus_done(caster, victim, &heal, 0, 100, false, false),
        )
    };

    let by_shaman = done(&mut fixture, shaman);
    assert!(by_shaman.0 > 100 && by_shaman.1 > 100, "{by_shaman:?}");
    assert_eq!(
        done(&mut fixture, totem),
        by_shaman,
        "the totem casts with the shaman's bonus"
    );

    fixture.map().sim.summons.statues.insert(totem);
    assert_eq!(
        done(&mut fixture, totem),
        (100, 100),
        "a statue keeps its own"
    );
}

/// A Jewellery statue is not its owner's stand-in: its heal is logged as its own (so, a creature's,
/// not at all), and the channel it feeds ends with it — the statue is unsummoned the moment the
/// channeled holder it cast goes. A plain totem's heal is logged as its owner's.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealHeal` (:6895-6899) and
/// `Unit::RemoveSpellAuraHolder` (:5333-5336, `statue->UnSummon()`)
#[tokio::test]
async fn a_statues_heal_is_its_own_and_its_channel_ends_it() {
    const CHANNEL: u32 = 900_065;
    let mut channel = self_aura(CHANNEL, &[(AURA_MOD_DAMAGE_DONE, SHADOW_MASK, 1)]);
    channel.attributes_ex |= 0x04; // SPELL_ATTR_EX_IS_CHANNELED
    let mut fixture = TestMap::new().with_spells([channel]);
    let shaman = fixture.spawn_player(|player| player.class = 7);
    let statue = fixture.spawn_creature(|_| {});
    let totem = fixture.spawn_creature(|_| {});
    fixture.map().sim.totem_owner.insert(statue, shaman);
    fixture.map().sim.totem_owner.insert(totem, shaman);
    fixture.map().sim.summons.statues.insert(statue);
    let _ = fixture.drain_packets(shaman);

    fixture
        .map()
        .send_heal_log(totem, shaman, CHANNEL, 10, false);
    assert!(
        fixture
            .sent_opcodes(shaman)
            .contains(&wire::opcodes::SMSG_SPELLHEALLOG),
        "a totem's heal is logged as the shaman's"
    );
    fixture
        .map()
        .send_heal_log(statue, shaman, CHANNEL, 10, false);
    assert!(
        !fixture
            .sent_opcodes(shaman)
            .contains(&wire::opcodes::SMSG_SPELLHEALLOG),
        "a statue's heal is a creature's: not logged"
    );

    aura_state::on_aura_removed(
        fixture.map(),
        shaman,
        CHANNEL,
        statue,
        spells::DiminishingGroup::default(),
        spells::ALL_EFFECTS,
    );
    assert!(
        fixture.map().sim.map.get(statue).is_none(),
        "the channel's end unsummons the statue"
    );
}

/// `SPELL_AURA_ADD_PCT_MODIFIER` — a percent spellmod; its misc value is the `SpellModOp`.
const AURA_ADD_PCT_MODIFIER: u32 = 108;

/// A warlock-family percent spellmod of `value`% on `op`, affecting family flag `0x1`.
fn warlock_pct_spellmod(id: u32, op: u32, value: i32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.family_name = 5;
    spell.effect = [EFFECT_APPLY_AURA, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    spell.apply_aura = [AURA_ADD_PCT_MODIFIER, 0, 0];
    spell.misc_value = [i32::try_from(op).expect("a SpellModOp fits an i32"), 0, 0];
    spell.base_points = [value - 1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.item_type = [0x1, 0, 0];
    spell
}

/// Dark Pact (18938) drained from a 2000-mana imp by a level-60 warlock carrying +300 shadow
/// damage and `extra` self auras, with the given coefficient: `(imp mana, warlock mana)` after.
fn dark_pact_drain(coeff: f32, extra: &[spells::SpellTemplate]) -> (u32, u32) {
    const EFFECT_POWER_DRAIN: i32 = 8;
    const DARK_PACT: u32 = 18_938;
    const SHADOW_POWER: u32 = 900_021;
    let mut dark_pact = spells::SpellTemplate::test_zeroed();
    dark_pact.id = DARK_PACT;
    dark_pact.school = SCHOOL_SHADOW;
    dark_pact.dmg_class = 1;
    dark_pact.family_name = 5;
    dark_pact.family_flags = 0x1;
    dark_pact.effect = [EFFECT_POWER_DRAIN, 0, 0];
    dark_pact.implicit_target_a = [6, 0, 0];
    dark_pact.base_points = [249, 0, 0];
    dark_pact.base_dice = [1, 0, 0];
    dark_pact.effect_multiple_value = [1.0, 0.0, 0.0];
    dark_pact.bonus_coefficient = [coeff, 0.0, 0.0];
    let shadow_power = self_aura(SHADOW_POWER, &[(AURA_MOD_DAMAGE_DONE, SHADOW_MASK, 300)]);
    let mut templates = vec![dark_pact.clone(), shadow_power.clone()];
    templates.extend(extra.iter().cloned());
    let mut fixture = TestMap::new().with_spells(templates);
    let warlock = fixture.spawn_player(|player| {
        player.class = 9;
        player.level = 60;
        player.max_power = 5000;
        player.power = 0;
    });
    let imp = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.power_type = 0;
        creature.max_mana = 2000;
        creature.mana = 2000;
    });
    for aura in std::iter::once(&shadow_power).chain(extra) {
        aura_state::apply_spell_auras(
            fixture.map(),
            warlock,
            warlock,
            aura,
            0,
            spells::ALL_EFFECTS,
        );
    }
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(warlock) {
        player.max_power = 5000;
        player.power = 0;
    }
    fixture
        .map()
        .effect_power_drain(warlock, &dark_pact, imp, 0, 0);
    (mana_of(&mut fixture, imp), mana_of(&mut fixture, warlock))
}

/// The spell-power coefficient keeps its float precision: Dark Pact's live 0.96 over +300 shadow
/// damage is `int32(300 × 0.96) = 288`, so the drain is `250 + 288 = 538`. The port turned the
/// coefficient into integer hundredths on the way through the `SPELLMOD_SPELL_BONUS_DAMAGE` fold,
/// truncating 0.96 (stored as 0.9599999…) to 0.95 and draining 534.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SpellBonusWithCoeffs` (:6988-7027 —
/// `coeff *= 100.0f; ApplySpellMod(..., coeff); coeff /= 100.0f`, all in float, then
/// `total += int32(benefit * coeff * LvlPenalty)`)
#[tokio::test]
async fn dark_pacts_coefficient_keeps_its_float_precision() {
    let (imp, warlock) = dark_pact_drain(0.96, &[]);
    assert_eq!(imp, 2000 - 538, "250 + int32(300 × 0.96)");
    assert_eq!(warlock, 538);
}

/// `SPELLMOD_MULTIPLE_VALUE` (27) scales a power drain's gain multiplier: a +100% modifier turns
/// Dark Pact's 1.0 into 2.0, so the 400 mana taken from the imp gives the warlock 800.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain` (:1777-1791 —
/// `ApplySpellMod(m_spellInfo->Id, SPELLMOD_MULTIPLE_VALUE, gainMultiplier)`)
#[tokio::test]
async fn a_multiple_value_spellmod_scales_the_drain_gain() {
    const MULTIPLE_VALUE_MOD: u32 = 900_031;
    let modifier = warlock_pct_spellmod(MULTIPLE_VALUE_MOD, spells::SPELLMOD_MULTIPLE_VALUE, 100);
    let (imp, warlock) = dark_pact_drain(0.5, &[modifier]);
    assert_eq!(imp, 2000 - 400, "the drained amount is not touched");
    assert_eq!(warlock, 800, "the gain is drained × (1.0 × 200%)");
}

/// `SPELLMOD_MULTIPLE_VALUE` (27) scales Mana Burn's burn-to-damage ratio as well: 738 mana burned
/// at `0.5 × 150%` is `int32(738 × 0.75) = 553` shadow damage.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerBurn` (:1819-1824 —
/// `ApplySpellMod(m_spellInfo->Id, SPELLMOD_MULTIPLE_VALUE, multiplier)`)
#[tokio::test]
async fn a_multiple_value_spellmod_scales_the_burn_ratio() {
    const EFFECT_POWER_BURN: i32 = 62;
    const MANA_BURN: u32 = 10_876;
    const MULTIPLE_VALUE_MOD: u32 = 900_032;
    let mut mana_burn = spells::SpellTemplate::test_zeroed();
    mana_burn.id = MANA_BURN;
    mana_burn.school = SCHOOL_SHADOW;
    mana_burn.dmg_class = 1;
    mana_burn.family_name = 5;
    mana_burn.family_flags = 0x1;
    mana_burn.effect = [EFFECT_POWER_BURN, 0, 0];
    mana_burn.implicit_target_a = [6, 0, 0];
    mana_burn.base_points = [737, 0, 0];
    mana_burn.base_dice = [1, 0, 0];
    mana_burn.effect_multiple_value = [0.5, 0.0, 0.0];
    let modifier = warlock_pct_spellmod(MULTIPLE_VALUE_MOD, spells::SPELLMOD_MULTIPLE_VALUE, 50);
    let mut fixture = TestMap::new().with_spells([mana_burn.clone(), modifier.clone()]);
    let caster = player_with_health(&mut fixture, 1, 1000, 1000);
    let mage = player_with_health(&mut fixture, 1, 5000, 5000);
    aura_state::apply_spell_auras(fixture.map(), caster, caster, &modifier, 0, 0b111);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.class = 8;
        player.max_power = 5000;
        player.power = 2000;
    }

    fixture
        .map()
        .effect_power_burn(caster, &mana_burn, mage, 0, 0);

    assert_eq!(mana_of(&mut fixture, mage), 2000 - 738);
    let taken = 5000 - vitals(&mut fixture, mage).0;
    assert_eq!(taken, 553, "738 × 0.5 × 150%");
}

/// Mana Burn's damage runs the done/taken percent chain: 738 mana burned at 0.5 is 369, which a
/// +15% shadow-done caster against a +15% shadow-taken victim lands as `369 × 1.15 × 1.15 ≈ 488`
/// (no resistance on either side, so no partial resist).
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerBurn`
/// (`CalculateSpellEffectDamage`) + classic/src/game/Spells/Spell.cpp
/// `Spell::CalculateSpellEffectDamage`
#[tokio::test]
async fn mana_burn_damage_takes_the_done_and_taken_modifiers() {
    /// `SPELL_EFFECT_POWER_BURN`.
    const EFFECT_POWER_BURN: i32 = 62;
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_DONE`.
    const AURA_MOD_DAMAGE_PERCENT_DONE: u32 = 79;
    /// `SPELL_AURA_MOD_DAMAGE_PERCENT_TAKEN`.
    const AURA_MOD_DAMAGE_PERCENT_TAKEN: u32 = 87;
    const MANA_BURN: u32 = 10_876;
    const SHADOWFORM: u32 = 900_022;
    const SHADOW_WEAVING: u32 = 900_023;
    let mut mana_burn = spells::SpellTemplate::test_zeroed();
    mana_burn.id = MANA_BURN;
    mana_burn.school = SCHOOL_SHADOW;
    mana_burn.dmg_class = 1;
    mana_burn.effect = [EFFECT_POWER_BURN, 0, 0];
    mana_burn.implicit_target_a = [6, 0, 0];
    mana_burn.base_points = [737, 0, 0];
    mana_burn.base_dice = [1, 0, 0];
    mana_burn.effect_multiple_value = [0.5, 0.0, 0.0];
    let shadowform = self_aura(
        SHADOWFORM,
        &[(AURA_MOD_DAMAGE_PERCENT_DONE, SHADOW_MASK, 15)],
    );
    let weaving = self_aura(
        SHADOW_WEAVING,
        &[(AURA_MOD_DAMAGE_PERCENT_TAKEN, SHADOW_MASK, 15)],
    );
    let mut fixture =
        TestMap::new().with_spells([mana_burn.clone(), shadowform.clone(), weaving.clone()]);
    let priest = player_with_health(&mut fixture, 1, 1000, 1000);
    let mage = player_with_health(&mut fixture, 1, 5000, 5000);
    aura_state::apply_spell_auras(fixture.map(), priest, priest, &shadowform, 0, 0b111);
    aura_state::apply_spell_auras(fixture.map(), mage, mage, &weaving, 0, 0b111);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.class = 8;
        player.max_power = 5000;
        player.power = 2000;
    }

    fixture
        .map()
        .effect_power_burn(priest, &mana_burn, mage, 0, 0);

    assert_eq!(mana_of(&mut fixture, mage), 2000 - 738);
    let taken = 5000 - vitals(&mut fixture, mage).0;
    assert!(
        (486..=489).contains(&taken),
        "369 × 1.15 × 1.15, took {taken}"
    );
}

/// `SpellRadius.dbc` index the trap tests give a 10-yard radius.
const TRAP_RADIUS_INDEX: u32 = 29;

/// A map whose `SpellRadius.dbc` carries [`TRAP_RADIUS_INDEX`] at 10 yards, with `spells` loaded.
fn trap_map(spells: impl IntoIterator<Item = spells::SpellTemplate>) -> TestMap {
    TestMap::new()
        .with_dbc(|dbc| {
            dbc.spell_radii
                .rows
                .push(wow_dbc::vanilla_tables::spell_radius::SpellRadiusRow {
                    id: wow_dbc::vanilla_tables::spell_radius::SpellRadiusKey::new(
                        TRAP_RADIUS_INDEX,
                    ),
                    radius: 10.0,
                    radius_per_level: 0.0,
                    radius_max: 10.0,
                });
        })
        .with_spells(spells)
}

/// A hostile (faction 14) TRAP gameobject at `x` whose `trap.spellId` is `spell`.
fn trap_object(fixture: &mut TestMap, spell: u32, x: f32) -> ObjectGuid {
    /// `GAMEOBJECT_TYPE_TRAP`.
    const TYPE_TRAP: u8 = 6;
    fixture.spawn_gameobject(|object| {
        object.go_type = TYPE_TRAP;
        object.faction = 14;
        object.position.x = x;
        object.data[3] = spell;
    })
}

/// A trap spell that lands at the trap: `effect` in slot 0 aimed at the caster's destination, the
/// enemies around it in the trap radius.
fn trap_spell(id: u32, effect: i32) -> spells::SpellTemplate {
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
    const ENEMY_AOE_AT_DEST: u32 = 16;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.school = 3;
    spell.effect = [effect, 0, 0];
    spell.implicit_target_a = [spells::TARGET_LOCATION_CASTER_DEST, 0, 0];
    spell.implicit_target_b = [ENEMY_AOE_AT_DEST, 0, 0];
    spell.radius_index = [TRAP_RADIUS_INDEX, 0, 0];
    spell
}

/// A trap sprung by `ACTIVATE_OBJECT` casts its trap spell through the whole pipeline: an aura trap
/// puts its aura on the players standing at the trap — not on the activating boss's side of the
/// room — where the port's flat-damage shortcut did nothing at all for a spell with no damage.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP` —
/// `CastSpell(caster, user, goInfo->trap.spellId, …)`)
#[tokio::test]
async fn an_activated_trap_casts_its_aura_spell_from_the_trap() {
    const TRAP_AURA: u32 = 900_041;
    let mut aura = trap_spell(TRAP_AURA, EFFECT_APPLY_AURA);
    aura.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
    aura.misc_value = [8, 0, 0];
    aura.base_points = [9, 0, 0];
    aura.base_dice = [1, 0, 0];
    let mut fixture = trap_map([aura]);
    let boss = fixture.spawn_creature(|creature| {
        creature.faction = 14;
        creature.position.x = 100.0;
    });
    let trap = trap_object(&mut fixture, TRAP_AURA, 0.0);
    let at_trap = fixture.spawn_player(|player| player.position.x = 2.0);
    let at_boss = fixture.spawn_player(|player| player.position.x = 98.0);

    fixture.map().use_gameobject_as(boss, trap, Instant::now());

    assert!(holder(&mut fixture, at_trap, TRAP_AURA).is_some());
    assert!(holder(&mut fixture, at_boss, TRAP_AURA).is_none());
}

/// The `SMSG_GAMEOBJECT_CUSTOM_ANIM` packets `who` has been sent since the last drain.
fn custom_anims_seen(fixture: &mut TestMap, who: ObjectGuid) -> usize {
    fixture
        .sent_opcodes(who)
        .into_iter()
        .filter(|&opcode| opcode == wire::opcodes::SMSG_GAMEOBJECT_CUSTOM_ANIM)
        .count()
}

fn go_state(fixture: &mut TestMap, object: ObjectGuid) -> Option<u8> {
    match fixture.map().sim.map.get(object) {
        Some(Entity::GameObject(go)) => Some(go.state),
        _ => None,
    }
}

/// A used trap whose template carries `GAMEOBJECT_EXTRA_FLAG_CUSTOM_ANIM_ON_USE` (Onyxia's and
/// Heigan's fissures, the Dire Maul trap) plays its custom animation, and no trap's GO state moves:
/// upstream's trap arm never calls `SetGoState`, where the port lit every activated trap
/// `GO_STATE_ACTIVE`.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`,
/// :1612-1613)
#[tokio::test]
async fn a_used_custom_anim_trap_animates_and_keeps_its_state() {
    const TRAP_AURA: u32 = 900_043;
    const FLAGGED: u32 = 181_510;
    const PLAIN: u32 = 181_511;
    let mut aura = trap_spell(TRAP_AURA, EFFECT_APPLY_AURA);
    aura.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
    aura.misc_value = [8, 0, 0];
    aura.base_dice = [1, 0, 0];
    let mut fixture = trap_map([aura]);
    fixture.map().sim.custom_anim_on_use.insert(FLAGGED);
    let boss = fixture.spawn_creature(|creature| creature.faction = 14);
    let flagged = trap_object(&mut fixture, TRAP_AURA, 0.0);
    let plain = trap_object(&mut fixture, TRAP_AURA, 40.0);
    for (object, entry) in [(flagged, FLAGGED), (plain, PLAIN)] {
        if let Some(Entity::GameObject(go)) = fixture.map().sim.map.get_mut(object) {
            go.entry = entry;
            go.state = crate::entities::GO_STATE_READY;
        }
    }
    let observer = fixture.spawn_player(|player| player.position.x = 20.0);
    let _ = fixture.drain_packets(observer);

    fixture
        .map()
        .use_gameobject_as(boss, flagged, Instant::now());
    assert_eq!(
        custom_anims_seen(&mut fixture, observer),
        1,
        "the flagged trap"
    );
    fixture.map().use_gameobject_as(boss, plain, Instant::now());
    assert_eq!(
        custom_anims_seen(&mut fixture, observer),
        0,
        "the plain trap"
    );

    for trap in [flagged, plain] {
        assert_eq!(
            go_state(&mut fixture, trap),
            Some(crate::entities::GO_STATE_READY)
        );
    }
}

/// A used goober whose template carries the flag plays its `goober.customAnim` (`data4`) in place of
/// swinging to `GO_STATE_ACTIVE`; one without it still swings.
///
/// upstream: `GameObject::Use` (`GAMEOBJECT_TYPE_GOOBER`) — `SendGameObjectCustomAnim(…,
/// info->goober.customAnim)` else `SetGoState(GO_STATE_ACTIVE)`
#[tokio::test]
async fn a_used_custom_anim_goober_animates_instead_of_swinging() {
    /// `GAMEOBJECT_TYPE_GOOBER`.
    const TYPE_GOOBER: u8 = 10;
    const FLAGGED: u32 = 180_619;
    const PLAIN: u32 = 180_620;
    let mut fixture = TestMap::new();
    fixture.map().sim.custom_anim_on_use.insert(FLAGGED);
    let user = fixture.spawn_creature(|_| {});
    let goober = |fixture: &mut TestMap, entry: u32| {
        fixture.spawn_gameobject(|object| {
            object.entry = entry;
            object.go_type = TYPE_GOOBER;
            object.state = crate::entities::GO_STATE_READY;
            object.data[4] = 1;
        })
    };
    let flagged = goober(&mut fixture, FLAGGED);
    let plain = goober(&mut fixture, PLAIN);
    let observer = fixture.spawn_player(|_| {});
    let _ = fixture.drain_packets(observer);

    fixture
        .map()
        .use_gameobject_as(user, flagged, Instant::now());
    assert_eq!(custom_anims_seen(&mut fixture, observer), 1);
    assert_eq!(
        go_state(&mut fixture, flagged),
        Some(crate::entities::GO_STATE_READY)
    );

    fixture.map().use_gameobject_as(user, plain, Instant::now());
    assert_eq!(custom_anims_seen(&mut fixture, observer), 0);
    assert_eq!(
        go_state(&mut fixture, plain),
        Some(crate::entities::GO_STATE_ACTIVE)
    );
}

/// Heigan's Eruption rolls its full `3499 + 1d1001` through the damage pipeline from the fissure,
/// not a flat base-points 3499 dealt to players only.
///
/// upstream: `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`) → spell 29371 `EffectSchoolDMG`
#[tokio::test]
async fn an_activated_fissure_rolls_its_eruption_through_the_damage_pipeline() {
    const ERUPTION: u32 = 900_042;
    let mut eruption = trap_spell(ERUPTION, EFFECT_SCHOOL_DAMAGE);
    eruption.dmg_class = 1;
    eruption.base_points = [3499, 0, 0];
    eruption.base_dice = [1, 0, 0];
    eruption.die_sides = [1001, 0, 0];
    let mut fixture = trap_map([eruption]);
    let heigan = fixture.spawn_creature(|creature| {
        creature.faction = 14;
        creature.position.x = 100.0;
    });
    let fissure = trap_object(&mut fixture, ERUPTION, 0.0);
    let raider = player_with_health(&mut fixture, 1, 20_000, 20_000);
    if let Some(unit) = fixture.map().sim.map.get_mut(raider) {
        let mut at = unit.position();
        at.x = 2.0;
        unit.set_position(at);
    }

    let mut seen = std::collections::HashSet::new();
    for _ in 0..40 {
        set_health(&mut fixture, raider, 20_000);
        fixture.map().sim.trap_ready.remove(&fissure);
        fixture
            .map()
            .use_gameobject_as(heigan, fissure, Instant::now());
        seen.insert(20_000 - vitals(&mut fixture, raider).0);
    }

    assert!(
        seen.iter()
            .all(|&taken| (3500..=4500).contains(&taken) || (5250..=6750).contains(&taken)),
        "every eruption rolls 3500..=4500 (or its crit): {seen:?}"
    );
    assert!(seen.len() > 1, "the die is rolled: {seen:?}");
}

/// The Help menu's Unstuck spell.
const UNSTUCK: u32 = 7355;
/// The Hearthstone spell.
const HEARTHSTONE: u32 = 8690;

/// Unstuck (`SPELL_EFFECT_STUCK`) and a Hearthstone (a home-bind teleport with a 30-minute
/// cooldown), and a player at the origin facing +x whose home bind is far away on the same map.
fn unstuck_fixture() -> (TestMap, ObjectGuid) {
    /// `SPELL_EFFECT_STUCK`.
    const EFFECT_STUCK: i32 = 84;
    /// `TARGET_LOCATION_CASTER_HOME_BIND`.
    const TARGET_HOME_BIND: u32 = 9;
    let mut unstuck = spells::SpellTemplate::test_zeroed();
    unstuck.id = UNSTUCK;
    // `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`, as 7355 carries it: a ghost's triggered cast still
    // passes `CheckCast`'s dead-caster arm.
    unstuck.attributes = 0x0080_0000;
    unstuck.effect = [EFFECT_STUCK, 0, 0];
    unstuck.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut hearthstone = spells::SpellTemplate::test_zeroed();
    hearthstone.id = HEARTHSTONE;
    hearthstone.effect = [spells::EFFECT_TELEPORT_UNITS, 0, 0];
    hearthstone.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    hearthstone.implicit_target_b = [TARGET_HOME_BIND, 0, 0];
    hearthstone.recovery_time = 1_800_000;
    let mut fixture = TestMap::new().with_spells([unstuck, hearthstone]);
    let map = fixture.map().sim.map_id;
    let player = fixture.spawn_player(|player| {
        player.position = caster_at_origin();
        player.position.map = map;
        player.home = crate::entities::Position {
            map,
            zone: 0,
            x: 500.0,
            y: 500.0,
            z: 0.0,
            orientation: 0.0,
        };
    });
    (fixture, player)
}

fn planar_position(fixture: &mut TestMap, who: ObjectGuid) -> (f32, f32) {
    fixture
        .map()
        .sim
        .map
        .get(who)
        .map_or((f32::NAN, f32::NAN), |unit| {
            let at = unit.position();
            (at.x, at.y)
        })
}

/// With no Hearthstone in the bags (or one on cooldown), Unstuck outside a dungeon nudges the
/// player ten yards along his facing — it is not a free trip to the home bind.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectStuck` (the `GetNearPoint(…,
/// 10.0f, GetOrientation())` arm)
#[tokio::test]
async fn unstuck_without_a_ready_hearthstone_nudges_the_player() {
    let (mut fixture, player) = unstuck_fixture();

    cast_state::execute_cast(fixture.map(), player, UNSTUCK, player, 0, None, None, true);

    let (x, y) = planar_position(&mut fixture, player);
    assert!(
        (x - 10.0).abs() < 0.01 && y.abs() < 0.01,
        "nudged ten yards ahead, landed at ({x}, {y})"
    );
}

/// A ghost pressing Unstuck is released toward the graveyard, never sent to the inn.
///
/// upstream: `Spell::EffectStuck` — `PLAYER_FLAGS_GHOST` → `RepopAtGraveyard()`
#[tokio::test]
async fn unstuck_never_hearths_a_ghost_home() {
    let (mut fixture, player) = unstuck_fixture();
    if let Some(Entity::Player(ghost)) = fixture.map().sim.map.get_mut(player) {
        ghost.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
    }

    cast_state::execute_cast(fixture.map(), player, UNSTUCK, player, 0, None, None, true);

    assert_eq!(planar_position(&mut fixture, player), (0.0, 0.0));
}

/// A ghost pressing Unstuck is moved to its graveyard as the ghost it already is — the
/// `RepopAtGraveyard` move, not a spirit release (a released ghost has nothing left to release,
/// so a release request does nothing at all).
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectStuck` (:4326-4329 —
/// `if (player->HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)) { player->RepopAtGraveyard(); return; }`)
#[tokio::test]
async fn unstuck_sends_a_ghost_to_its_graveyard() {
    let (mut fixture, player) = unstuck_fixture();
    if let Some(Entity::Player(ghost)) = fixture.map().sim.map.get_mut(player) {
        ghost.player_flags |= crate::entities::PLAYER_FLAGS_GHOST;
    }
    let _ = fixture.drain_self_commands();

    cast_state::execute_cast(fixture.map(), player, UNSTUCK, player, 0, None, None, true);

    let sent_to_graveyard = fixture.drain_self_commands().iter().any(|command| {
        matches!(command, crate::world::MapCommand::RepopAtGraveyard { player: who } if *who == player)
    });
    assert!(sent_to_graveyard, "the ghost is moved to its graveyard");
}

/// A ready Hearthstone in the bags is what Unstuck uses: the player hearths home and the
/// Hearthstone's 30-minute cooldown starts, so a second press only nudges.
///
/// upstream: `Spell::EffectStuck` — `IsSpellReady(8690) && HasItemCount(6948)` →
/// `CastSpell(nullptr, 8690, TRIGGERED_OLD_TRIGGERED | TRIGGERED_INSTANT_CAST)`
#[tokio::test]
async fn unstuck_uses_a_ready_hearthstone_and_starts_its_cooldown() {
    let (mut fixture, player) = unstuck_fixture();
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
        let mut stone = crate::entities::OwnedItem::test_dummy(77);
        stone.entry = 6948;
        stone.slot = 23;
        stone.count = 1;
        p.items.push(stone);
    }

    cast_state::execute_cast(fixture.map(), player, UNSTUCK, player, 0, None, None, true);

    assert_eq!(planar_position(&mut fixture, player), (500.0, 500.0));
    assert!(
        fixture
            .map()
            .sim
            .cooldown_state
            .on_cooldown(player, HEARTHSTONE, 0, Instant::now()),
        "the Hearthstone's cooldown starts"
    );
}

/// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
const AURA_PERIODIC_TRIGGER: u32 = 23;

/// A one-second periodic-trigger aura `id` of family `family` that names no trigger spell.
fn zero_trigger_aura(id: u32, family: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.family_name = family;
    spell.effect = [EFFECT_APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_PERIODIC_TRIGGER, 0, 0];
    spell.amplitude = [1_000, 0, 0];
    spell
}

/// Hangs `spell`'s periodic-trigger aura (trigger slot `0`) on `holder` from `caster` at `start`.
fn hang_zero_trigger(
    fixture: &mut TestMap,
    holder: ObjectGuid,
    caster: ObjectGuid,
    spell: &spells::SpellTemplate,
    start: Instant,
) {
    fixture.map().sim.aura.book.apply(
        &crate::auras::Application {
            effect_mask: crate::spells::ALL_EFFECTS,
            target: holder,
            caster,
            spell,
            positive: true,
            duration_ms: 60_000,
            rolled: [(AURA_PERIODIC_TRIGGER, 0), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        start.into_std(),
    );
}

/// One periodic tick: the auras hung at `start` fire their first one-second tick.
fn tick_once(fixture: &mut TestMap, start: Instant) {
    aura_state::process_auras(
        fixture.map(),
        start + std::time::Duration::from_millis(1_100),
    );
}

/// A periodic-trigger aura whose trigger spell is `0` still reaches its bound `AuraScript` every
/// tick: Noth's Summon Skeletons, Heigan's Plague Wave controller, Kel'Thuzad's Frost Blast and
/// Sapphiron's ice bolts all name no trigger and do everything in the script.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::TriggerSpell` — `OnPeriodicTrigger(data)`
/// runs whatever `data.spellInfo` is, and only the cast is gated on it
#[tokio::test]
async fn a_zero_trigger_periodic_aura_still_ticks_its_aura_script() {
    const SUMMON_SKELETONS: u32 = 29_252;
    struct TickProbe(std::sync::Arc<std::sync::atomic::AtomicU32>);
    impl crate::scripts::AuraScript for TickProbe {
        fn periodic_trigger_action(
            &self,
            _ctx: &mut super::ScriptCtx<'_>,
            _caster: ObjectGuid,
        ) -> crate::scripts::PeriodicTriggerAction {
            crate::scripts::PeriodicTriggerAction::Suppress
        }

        fn on_periodic_trigger(&self, _ctx: &mut super::ScriptCtx<'_>, _caster: ObjectGuid) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let ticks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let aura = zero_trigger_aura(SUMMON_SKELETONS, spells::SPELLFAMILY_GENERIC);
    let mut fixture = TestMap::new()
        .with_aura_scripts([(
            SUMMON_SKELETONS,
            Box::new(TickProbe(std::sync::Arc::clone(&ticks)))
                as Box<dyn crate::scripts::AuraScript>,
        )])
        .with_spells([aura.clone()]);
    let noth = fixture.spawn_creature(|_| {});
    let start = Instant::now();
    hang_zero_trigger(&mut fixture, noth, noth, &aura, start);

    tick_once(&mut fixture, start);

    assert_eq!(ticks.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// The battleground Restoration buff (23493) heals 10% of maximum health and restores 10% of
/// maximum mana every tick, though its trigger spell is `0`.
///
/// upstream: `Aura::TriggerSpell` (`case 23493`)
#[tokio::test]
async fn the_restoration_buff_restores_a_tenth_of_health_and_mana_per_tick() {
    const RESTORATION: u32 = 23_493;
    let aura = zero_trigger_aura(RESTORATION, spells::SPELLFAMILY_GENERIC);
    let mut fixture = TestMap::new().with_spells([aura.clone()]);
    let mage = player_with_health(&mut fixture, 1, 500, 1000);
    if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(mage) {
        player.class = 8;
        player.max_power = 2000;
        player.power = 100;
    }
    let start = Instant::now();
    hang_zero_trigger(&mut fixture, mage, mage, &aura, start);

    tick_once(&mut fixture, start);

    assert_eq!(vitals(&mut fixture, mage).0, 600);
    assert_eq!(mana_of(&mut fixture, mage), 300);
}

/// Nefarian's mage class call, Wild Magic (23410, `SPELLFAMILY_WARRIOR`), has no trigger spell of
/// its own: every tick the holder casts Wild Polymorph (23603) on itself.
///
/// upstream: `Aura::TriggerSpell` (`SPELLFAMILY_WARRIOR`, `case 23410: trigger_spell_id = 23603`)
#[tokio::test]
async fn nefarians_wild_magic_ticks_wild_polymorph_onto_the_mage() {
    const WILD_MAGIC: u32 = 23_410;
    const WILD_POLYMORPH: u32 = 23_603;
    let aura = zero_trigger_aura(WILD_MAGIC, spells::SPELLFAMILY_WARRIOR);
    let polymorph = self_aura(WILD_POLYMORPH, &[(AURA_MOD_RESISTANCE, 1, 1)]);
    let mut fixture = TestMap::new().with_spells([aura.clone(), polymorph]);
    let nefarian = fixture.spawn_creature(|_| {});
    let mage = player_with_health(&mut fixture, 1, 1000, 1000);
    let start = Instant::now();
    hang_zero_trigger(&mut fixture, mage, nefarian, &aura, start);

    tick_once(&mut fixture, start);

    assert!(holder(&mut fixture, mage, WILD_POLYMORPH).is_some());
}

/// The Thaumaturgy Channel (9712) has its CASTER cast 21029 — the spell that fills the Empty
/// Thaumaturgy Vessel — every tick.
///
/// upstream: `Aura::TriggerSpell` (`case 9712`: `caster->CastSpell(caster, 21029, …)`)
#[tokio::test]
async fn the_thaumaturgy_channel_fills_a_vessel_through_its_caster() {
    const THAUMATURGY_CHANNEL: u32 = 9712;
    const FILL_VESSEL: u32 = 21_029;
    let aura = zero_trigger_aura(THAUMATURGY_CHANNEL, spells::SPELLFAMILY_GENERIC);
    let fill = self_aura(FILL_VESSEL, &[(AURA_MOD_RESISTANCE, 1, 1)]);
    let mut fixture = TestMap::new().with_spells([aura.clone(), fill]);
    let player = player_with_health(&mut fixture, 1, 1000, 1000);
    let target = fixture.spawn_creature(|_| {});
    let start = Instant::now();
    hang_zero_trigger(&mut fixture, target, player, &aura, start);

    tick_once(&mut fixture, start);

    assert!(holder(&mut fixture, player, FILL_VESSEL).is_some());
}

/// The Steam Tank's passive refills 10 mana a tick up to 100, and Nitrous Boost burns 10 a tick
/// and falls off once fewer than 10 are left.
///
/// upstream: `Aura::TriggerSpell` (`case 27747` / `case 27746`)
#[tokio::test]
async fn the_steam_tank_refills_mana_and_nitrous_boost_burns_it() {
    const NITROUS_BOOST: u32 = 27_746;
    const STEAM_TANK_PASSIVE: u32 = 27_747;
    let nitrous = zero_trigger_aura(NITROUS_BOOST, spells::SPELLFAMILY_GENERIC);
    let passive = zero_trigger_aura(STEAM_TANK_PASSIVE, spells::SPELLFAMILY_GENERIC);
    let mut fixture = TestMap::new().with_spells([nitrous.clone(), passive.clone()]);
    let tank = fixture.spawn_creature(|creature| {
        creature.power_type = 0;
        creature.max_mana = 100;
        creature.mana = 50;
    });
    let dry = fixture.spawn_creature(|creature| {
        creature.power_type = 0;
        creature.max_mana = 100;
        creature.mana = 5;
    });
    let start = Instant::now();
    hang_zero_trigger(&mut fixture, tank, tank, &passive, start);
    hang_zero_trigger(&mut fixture, dry, dry, &nitrous, start);

    tick_once(&mut fixture, start);

    assert_eq!(mana_of(&mut fixture, tank), 60);
    assert!(holder(&mut fixture, dry, NITROUS_BOOST).is_none());
}

/// When Vaelastrasz's Burning Adrenaline leaves its holder, the holder blasts the friendlies
/// around him (23478) and then dies (23644).
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::HandlePeriodicTriggerSpell`
/// (`!apply`, `case 18173` / `case 23620`)
#[tokio::test]
async fn burning_adrenaline_detonates_and_kills_its_holder_as_it_ends() {
    /// `SPELL_EFFECT_INSTAKILL`.
    const EFFECT_INSTAKILL: i32 = 1;
    /// `TARGET_ENUM_UNITS_FRIEND_AOE_AT_DEST_LOC`.
    const FRIEND_AOE_AT_DEST: u32 = 31;
    const BURNING_ADRENALINE: u32 = 18_173;
    const EXPLOSION: u32 = 23_478;
    const DEATH: u32 = 23_644;
    let adrenaline = self_aura(BURNING_ADRENALINE, &[(AURA_MOD_RESISTANCE, 1, 1)]);
    let mut explosion = school_damage(EXPLOSION, 2, 2188);
    explosion.implicit_target_a = [spells::TARGET_LOCATION_CASTER_DEST, 0, 0];
    explosion.implicit_target_b = [FRIEND_AOE_AT_DEST, 0, 0];
    explosion.radius_index = [TRAP_RADIUS_INDEX, 0, 0];
    let mut death = spells::SpellTemplate::test_zeroed();
    death.id = DEATH;
    death.effect = [EFFECT_INSTAKILL, 0, 0];
    death.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = trap_map([adrenaline.clone(), explosion, death]);
    let tank = player_with_health(&mut fixture, 1, 20_000, 20_000);
    let raider = player_with_health(&mut fixture, 1, 20_000, 20_000);
    if let Some(unit) = fixture.map().sim.map.get_mut(raider) {
        let mut at = unit.position();
        at.x += 3.0;
        unit.set_position(at);
    }
    // Raid-mates: a shared group is what makes the raider a friendly for the blast to find.
    fixture
        .map()
        .sim
        .group_rosters
        .insert(tank, vec![tank, raider]);
    fixture
        .map()
        .sim
        .group_rosters
        .insert(raider, vec![tank, raider]);
    aura_state::apply_spell_auras(
        fixture.map(),
        tank,
        tank,
        &adrenaline,
        0,
        spells::ALL_EFFECTS,
    );

    aura_state::remove_aura(fixture.map(), tank, BURNING_ADRENALINE);

    assert_eq!(vitals(&mut fixture, tank).0, 0, "the holder dies");
    assert!(
        vitals(&mut fixture, raider).0 < 20_000,
        "the friendly beside him is caught in the blast"
    );
}

/// Windfury Totem Effect: `SPELL_EFFECT_ENCHANT_HELD_ITEM` of enchant 1783 with no duration index
/// and a zero effect value, so upstream's ladder lands on ten seconds.
fn windfury_totem_effect() -> spells::SpellTemplate {
    /// `SPELL_EFFECT_ENCHANT_HELD_ITEM`.
    const EFFECT_ENCHANT_HELD_ITEM: i32 = 92;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = 8514;
    spell.effect = [EFFECT_ENCHANT_HELD_ITEM, 0, 0];
    spell.misc_value = [1783, 0, 0];
    spell.base_points = [-1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell
}

/// A player wielding a main-hand weapon whose temporary slot holds `temp`.
fn armed_player(fixture: &mut TestMap, temp: Option<crate::entities::TempEnchant>) -> ObjectGuid {
    fixture.spawn_player(|player| {
        let mut weapon = crate::entities::OwnedItem::test_dummy(91);
        weapon.slot = 15;
        weapon.temp_enchant = temp;
        player.items.push(weapon);
    })
}

fn main_hand_temp(fixture: &mut TestMap, who: ObjectGuid) -> Option<crate::entities::TempEnchant> {
    match fixture.map().sim.map.get(who) {
        Some(Entity::Player(player)) => player.main_hand().and_then(|item| item.temp_enchant),
        _ => None,
    }
}

/// A Windfury Totem pulse puts its enchant on the weapon for ten seconds — refreshed by the next
/// pulse — not for an hour.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectEnchantHeldItem`
/// (`duration = m_duration`, else `m_currentBasePoints`, else `10`)
#[tokio::test]
async fn a_weapon_totem_enchant_lasts_ten_seconds() {
    let spell = windfury_totem_effect();
    let mut fixture = TestMap::new().with_spells([spell.clone()]);
    let totem = fixture.spawn_creature(|_| {});
    let shaman_ally = armed_player(&mut fixture, None);
    let before = jiff::Timestamp::now().as_second();

    fixture
        .map()
        .effect_enchant_held_item(totem, &spell, shaman_ally, 0);

    let temp = main_hand_temp(&mut fixture, shaman_ally).expect("the weapon is enchanted");
    assert_eq!(temp.id, 1783);
    let lasts = temp.expires_at - before;
    assert!((10..=11).contains(&lasts), "ten seconds, got {lasts}");
}

/// A different temporary enchant already on the weapon — a rogue's poison — is kept: the totem's
/// enchant is refused rather than overwriting it.
///
/// upstream: `Spell::EffectEnchantHeldItem` — `if (item->GetEnchantmentId(slot) &&
/// item->GetEnchantmentId(slot) != enchant_id) return;`
#[tokio::test]
async fn a_weapon_totem_never_overwrites_another_temporary_enchant() {
    let spell = windfury_totem_effect();
    let mut fixture = TestMap::new().with_spells([spell.clone()]);
    let totem = fixture.spawn_creature(|_| {});
    let poison = crate::entities::TempEnchant {
        id: 323,
        expires_at: jiff::Timestamp::now().as_second() + 1800,
        modifier: 0,
    };
    let rogue = armed_player(&mut fixture, Some(poison));

    fixture
        .map()
        .effect_enchant_held_item(totem, &spell, rogue, 0);

    assert_eq!(
        main_hand_temp(&mut fixture, rogue).map(|temp| temp.id),
        Some(323)
    );
}

/// A Judgement of Righteousness never misses: Judgement (20271) casts the seal's judgement spell
/// with `TRIGGERED_IGNORE_HIT_CALCULATION`, so even a MAGIC-class judgement against a target far
/// above the paladin's level lands every time.
///
/// upstream: classic/src/game/Spells/Scripts/Scripting/ClassScripts/Paladin.cpp
/// `spell_judgement::OnEffectExecute` (`TRIGGERED_IGNORE_HIT_CALCULATION`) over
/// classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (`m_ignoreHitResult ? SPELL_MISS_NONE`)
#[tokio::test]
async fn a_judgement_of_righteousness_never_rolls_a_miss() {
    /// `SPELL_EFFECT_SCRIPT_EFFECT`.
    const EFFECT_SCRIPT_EFFECT: i32 = 77;
    const JUDGEMENT: u32 = 20_271;
    const SEAL: u32 = 900_051;
    const JUDGEMENT_OF_RIGHTEOUSNESS: u32 = 900_052;
    let mut judgement = spells::SpellTemplate::test_zeroed();
    judgement.id = JUDGEMENT;
    judgement.family_name = spells::SPELLFAMILY_PALADIN;
    judgement.effect = [EFFECT_SCRIPT_EFFECT, 0, 0];
    judgement.implicit_target_a = [6, 0, 0];
    // The seal: its third slot's dummy names the judgement spell.
    let mut seal = self_aura(
        SEAL,
        &[
            (AURA_DUMMY, 0, 1),
            (AURA_DUMMY, 0, 1),
            (
                AURA_DUMMY,
                0,
                i32::try_from(JUDGEMENT_OF_RIGHTEOUSNESS).unwrap_or(0),
            ),
        ],
    );
    seal.family_name = spells::SPELLFAMILY_PALADIN;
    let righteousness = school_damage(JUDGEMENT_OF_RIGHTEOUSNESS, 1, 100);
    let mut fixture = TestMap::new().with_spells([judgement, seal.clone(), righteousness]);
    let paladin = player_with_health(&mut fixture, 1, 1000, 1000);
    let boss = fixture.spawn_creature(|creature| {
        creature.level = 100;
        creature.faction = 21;
        creature.max_health = 1_000_000;
        creature.health = 1_000_000;
    });

    let mut landed = 0;
    for _ in 0..20 {
        aura_state::apply_spell_auras(fixture.map(), paladin, paladin, &seal, 0, 0b111);
        let before = vitals(&mut fixture, boss).0;
        cast_state::execute_cast(fixture.map(), paladin, JUDGEMENT, boss, 0, None, None, true);
        if vitals(&mut fixture, boss).0 < before {
            landed += 1;
        }
    }

    assert_eq!(landed, 20, "every judgement lands");
}

/// A paladin's damaging white swing restarts the Judgement debuff he put on his target: with two
/// of its ten seconds left, a hit puts it back at the full ten.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealMeleeDamage` (:2244-2253 —
/// `SPELL_ATTR_EX3_ALWAYS_HIT` + `SPELLFAMILY_PALADIN` + own caster → `RefreshHolder()`)
#[tokio::test]
async fn a_paladins_white_hit_refreshes_his_judgement() {
    const JUDGEMENT_OF_THE_CRUSADER: u32 = 900_061;
    let mut crusader = spells::SpellTemplate::test_zeroed();
    crusader.id = JUDGEMENT_OF_THE_CRUSADER;
    crusader.family_name = spells::SPELLFAMILY_PALADIN;
    crusader.attributes_ex3 = spells::SPELL_ATTR_EX3_ALWAYS_HIT;
    crusader.effect = [EFFECT_APPLY_AURA, 0, 0];
    crusader.implicit_target_a = [6, 0, 0];
    crusader.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
    crusader.misc_value = [2, 0, 0];
    crusader.base_points = [-21, 0, 0];
    crusader.base_dice = [1, 0, 0];
    let mut fixture = TestMap::new().with_spells([crusader.clone()]);
    let paladin = fixture.spawn_player(|player| player.level = 60);
    let mob = fixture.spawn_creature(|creature| {
        creature.faction = 14;
        creature.max_health = 1_000_000;
        creature.health = 1_000_000;
    });
    let now = Instant::now();
    // Judged eight seconds ago: two seconds left.
    fixture.map().sim.aura.book.apply_holder(
        &crate::auras::Application {
            effect_mask: crate::spells::ALL_EFFECTS,
            target: mob,
            caster: paladin,
            spell: &crusader,
            positive: false,
            duration_ms: 10_000,
            rolled: [
                (AURA_MOD_RESISTANCE, (-20_i32).cast_unsigned()),
                (0, 0),
                (0, 0),
            ],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        false,
        now.into_std()
            .checked_sub(std::time::Duration::from_secs(8))
            .expect("the clock is past its eighth second"),
    );
    let pos = fixture
        .map()
        .sim
        .map
        .get(paladin)
        .map(Entity::position)
        .expect("the paladin is on the map");

    fixture.map().sim.melee.forced_outcome = Some(crate::combat::MeleeOutcome::Hit);
    fixture.map().begin_attack(paladin, mob, now);
    fixture.map().swing(paladin, mob, &pos, now, false);
    fixture.map().sim.melee.forced_outcome = None;

    assert!(
        vitals(&mut fixture, mob).0 < 1_000_000,
        "the swing landed damage"
    );
    let left = fixture
        .map()
        .sim
        .aura
        .book
        .of(mob)
        .iter()
        .find(|aura| aura.spell == JUDGEMENT_OF_THE_CRUSADER)
        .and_then(|aura| aura.expires_at)
        .map(|at| at.saturating_duration_since(now.into_std()));
    assert!(
        left.is_some_and(|left| left >= std::time::Duration::from_secs(9)),
        "the judgement runs its full ten seconds again: {left:?}"
    );
}

/// A `SpellCastTimes.dbc` index the cast-time tests scale.
const SCALED_CAST_INDEX: u32 = 900;

/// A one-effect dummy spell on the scaled cast-time row, learnt at `base_level`.
fn scaled_cast_spell(id: u32, base_level: u32) -> spells::SpellTemplate {
    let mut spell = self_dummy(id, 1);
    spell.casting_time_index = SCALED_CAST_INDEX;
    spell.base_level = base_level;
    spell
}

/// A player's cast time grows by the row's per-level term over the levels past the spell's base
/// level (1000 ms + 100 ms × (20 − 10) = 2000 ms), and never falls below the row's minimum
/// (3000 ms − 100 ms × 60 floors at 1500 ms).
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:142-143)
#[tokio::test]
async fn a_players_cast_time_scales_with_level_and_floors_at_the_minimum() {
    const GROWING: u32 = 900_071;
    const SHRINKING: u32 = 900_072;
    const SHRINKING_INDEX: u32 = 901;
    let growing = scaled_cast_spell(GROWING, 10);
    let mut shrinking = scaled_cast_spell(SHRINKING, 0);
    shrinking.casting_time_index = SHRINKING_INDEX;
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| {
            dbc.push_scaled_spell_cast_time(SCALED_CAST_INDEX, 1000, 100, 500);
            dbc.push_scaled_spell_cast_time(SHRINKING_INDEX, 3000, -100, 1500);
        })
        .with_spells([growing.clone(), shrinking.clone()]);
    let level_20 = fixture.spawn_player(|player| player.level = 20);
    let level_60 = fixture.spawn_player(|player| player.level = 60);
    let plan = |fixture: &mut TestMap, who: ObjectGuid, spell: &spells::SpellTemplate| {
        let map = fixture.map();
        match map.sim.map.get(who) {
            Some(Entity::Player(player)) => spells::plan(&map.sim.dbc, player, spell, 0)
                .map(|plan| plan.cast_ms)
                .ok(),
            _ => None,
        }
    };

    assert_eq!(plan(&mut fixture, level_20, &growing), Some(2000));
    assert_eq!(plan(&mut fixture, level_60, &shrinking), Some(1500));
}

/// A creature's cast bar takes the same formula, with its level as the spell rank: a level-50
/// caster's spell rank is 50, `50 / 5 = 10` levels into a base-level-0 spell, so
/// 1000 ms + 100 ms × 10 = 2000 ms.
///
/// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:142-143) over
/// classic/src/game/Entities/Unit.cpp `Unit::GetSpellRank` (the caster's level)
#[tokio::test]
async fn a_creatures_cast_time_scales_with_its_spell_rank() {
    const BOLT: u32 = 900_073;
    let bolt = scaled_cast_spell(BOLT, 0);
    let mut fixture = TestMap::new()
        .with_dbc(|dbc| dbc.push_scaled_spell_cast_time(SCALED_CAST_INDEX, 1000, 100, 500))
        .with_spells([bolt]);
    let caster = fixture.spawn_creature(|creature| creature.level = 50);

    assert!(
        fixture
            .map()
            .begin_creature_cast(caster, BOLT, caster, Instant::now())
    );

    let cast_ms = fixture
        .map()
        .sim
        .cast
        .pending
        .get(&caster)
        .map(|pending| pending.cast_ms);
    assert_eq!(cast_ms, Some(2000));
}

/// A creature struck by `SPELL_EFFECT_DUAL_WIELD` (674, Dual Wield) learns to swing its off hand —
/// the way a template aura gives a creature its second weapon when no `DUAL_WIELD_FORCED` flag does.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDualWield`
/// (`unitTarget->SetCanDualWield(true)`)
#[tokio::test]
async fn a_creature_struck_by_dual_wield_swings_its_off_hand() {
    /// `SPELL_EFFECT_DUAL_WIELD`.
    const EFFECT_DUAL_WIELD: i32 = 40;
    const DUAL_WIELD: u32 = 674;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = DUAL_WIELD;
    spell.effect = [EFFECT_DUAL_WIELD, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = TestMap::new().with_spells([spell]);
    let mob = fixture.spawn_creature(|_| {});
    let dual_wields = |fixture: &mut TestMap| match fixture.map().sim.map.get(mob) {
        Some(Entity::Creature(creature)) => creature.dual_wields,
        _ => false,
    };
    assert!(!dual_wields(&mut fixture));

    cast_state::execute_cast(fixture.map(), mob, DUAL_WIELD, mob, 0, None, None, true);

    assert!(dual_wields(&mut fixture));
}

/// `SPELL_EFFECT_SPAWN` clears `UNIT_FLAG_SPAWNING` off its caster for Rookery Whelp Spawn-in
/// (15750) and Birth (26262), and for no other spell. Rookery Whelp (10161) and Onyxian Whelp
/// (11262) carry `UnitFlags = 2` in their template and cast 15750 as they spawn (`EventAI` 1016101 /
/// 1126201); until it lands they cannot be attacked.
///
/// The port listed effect 46 as a silent no-op on the claim that creatures never carry the flag,
/// but a creature takes its template's `UnitFlags`, so both whelps stayed unattackable.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSpawn` (:3034-3043)
#[tokio::test]
async fn the_spawn_in_spells_clear_the_spawning_flag_and_nothing_else_does() {
    /// `SPELL_EFFECT_SPAWN`.
    const EFFECT_SPAWN: i32 = 46;
    /// `UNIT_FLAG_SPAWNING`.
    const UNIT_FLAG_SPAWNING: u32 = 0x0000_0002;
    /// `UNIT_FLAG_PVP_ATTACKABLE`, a bystander bit the effect must leave alone.
    const UNIT_FLAG_PVP_ATTACKABLE: u32 = 0x0000_0008;
    const ROOKERY_WHELP_SPAWN_IN: u32 = 15_750;
    const BIRTH: u32 = 26_262;
    const OTHER_SPAWN: u32 = 15_751;
    let spawn = |id: u32, target: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_SPAWN, 0, 0];
        spell.implicit_target_a = [target, 0, 0];
        spell
    };
    let mut fixture = TestMap::new().with_spells([
        // 15750 names no implicit target; 26262 names TARGET_UNIT_CASTER.
        spawn(ROOKERY_WHELP_SPAWN_IN, 0),
        spawn(BIRTH, TARGET_UNIT_CASTER),
        spawn(OTHER_SPAWN, TARGET_UNIT_CASTER),
    ]);
    let mut flags_after = |spell: u32| {
        let mob = fixture.spawn_creature(|creature| {
            creature.unit_flags = UNIT_FLAG_SPAWNING | UNIT_FLAG_PVP_ATTACKABLE;
        });
        cast_state::execute_cast(fixture.map(), mob, spell, mob, 0, None, None, true);
        match fixture.map().sim.map.get(mob) {
            Some(Entity::Creature(creature)) => creature.unit_flags,
            _ => 0,
        }
    };

    assert_eq!(
        flags_after(ROOKERY_WHELP_SPAWN_IN),
        UNIT_FLAG_PVP_ATTACKABLE,
        "Rookery Whelp Spawn-in clears UNIT_FLAG_SPAWNING"
    );
    assert_eq!(
        flags_after(BIRTH),
        UNIT_FLAG_PVP_ATTACKABLE,
        "Birth clears UNIT_FLAG_SPAWNING"
    );
    assert_eq!(
        flags_after(OTHER_SPAWN),
        UNIT_FLAG_SPAWNING | UNIT_FLAG_PVP_ATTACKABLE,
        "any other SPELL_EFFECT_SPAWN leaves the flags alone"
    );
}

/// A periodic trigger whose spell asks for a source location (`TARGET_FLAG_SOURCE_LOCATION`) casts
/// it with its target's position as the source: the trigger's `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`
/// sphere gathers around the unit it was aimed at, not around the casting creature. Without the
/// flag the sphere stays on the caster.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp `Aura::CastTriggeredSpell` (:878-886) over
/// classic/src/game/Spells/Spell.h `SpellNotifierCreatureAndPlayer` (`PUSH_SRC_CENTER` →
/// `m_targets.getSource`)
#[tokio::test]
async fn a_source_flagged_periodic_trigger_gathers_around_its_target() {
    const AURA: u32 = 900_411;
    const SOURCED: u32 = 900_412;
    const UNSOURCED: u32 = 900_413;
    /// `TARGET_UNIT_ENEMY` / `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
    const TARGET_UNIT_ENEMY: u32 = 6;
    const ENEMY_AOE_AT_SRC: u32 = 15;
    const RADIUS_5: u32 = 8;
    const PLAYERS: u32 = 1;
    const FOES: u32 = 2;
    let trigger = |id: u32, targets: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.targets = targets;
        spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
        spell.apply_aura = [AURA_MOD_RESISTANCE, AURA_MOD_RESISTANCE, 0];
        spell.misc_value = [1, 1, 0];
        spell.base_dice = [1, 1, 0];
        spell.implicit_target_a = [TARGET_UNIT_ENEMY, ENEMY_AOE_AT_SRC, 0];
        spell.radius_index = [0, RADIUS_5, 0];
        spell
    };
    for (spell, sourced) in [(SOURCED, true), (UNSOURCED, false)] {
        let mut aura = zero_trigger_aura(AURA, spells::SPELLFAMILY_GENERIC);
        aura.effect_trigger_spell = [spell, 0, 0];
        let flags = if sourced {
            spells::TARGET_FLAG_SOURCE_LOCATION
        } else {
            0
        };
        let mut fixture = TestMap::new()
            .with_spells([aura.clone(), trigger(spell, flags)])
            .with_dbc(|dbc| {
                dbc.push_spell_radius(RADIUS_5, 5.0);
                dbc.push_race(1, 0, 0, PLAYERS);
                dbc.push_faction_template(PLAYERS, 10, 0b01, 0b01, 0b10);
                dbc.push_faction_template(FOES, 20, 0b10, 0b10, 0b01);
            });
        let foe = fixture.spawn_creature(|creature| creature.faction = FOES);
        let aimed = player_with_health(&mut fixture, 1, 1000, 1000);
        let beside = player_with_health(&mut fixture, 1, 1000, 1000);
        for (who, x) in [(aimed, 20.0), (beside, 22.0)] {
            if let Some(Entity::Player(player)) = fixture.map().sim.map.get_mut(who) {
                player.position.x = x;
            }
        }
        let start = Instant::now();
        fixture.map().begin_attack(foe, aimed, start);
        // The foe's own periodic trigger, naming `spell`.
        fixture.map().sim.aura.book.apply(
            &crate::auras::Application {
                effect_mask: crate::spells::ALL_EFFECTS,
                target: foe,
                caster: foe,
                spell: &aura,
                positive: true,
                duration_ms: 60_000,
                rolled: [(AURA_PERIODIC_TRIGGER, spell), (0, 0), (0, 0)],
                caster_level: 60,
                stacks_across_casters: false,
                cast_item: None,
                triggered_by: None,
                diminish_group: spells::DiminishingGroup::None,
            },
            start.into_std(),
        );

        tick_once(&mut fixture, start);

        assert!(
            holder(&mut fixture, aimed, spell).is_some(),
            "the trigger strikes the unit it aims at"
        );
        assert_eq!(
            holder(&mut fixture, beside, spell).is_some(),
            sourced,
            "the sphere sits on the target only for a source-flagged trigger"
        );
    }
}

/// `SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL` (0x80000): a creature's spell of a higher spell level
/// lands at its own class/level `BaseDamage` over the one at the spell's level — the Kobold
/// Geomancer (level 8, mage) and its level-20 Fireball 20793 (74-98) — and an unflagged spell does
/// not. Live, the unscaled Fireball took 100 of a level-12 mage's 207 health a cast in Jasperlode.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::CalculateSpellEffectValue`
/// (:2975-3021)
#[tokio::test]
async fn a_creatures_level_scaled_spell_lands_at_its_own_level() {
    /// `SPELL_EFFECT_HEAL` — a self-heal: it can neither miss nor be resisted.
    const EFFECT_HEAL: i32 = 10;
    const SCALES_WITH_CREATURE_LEVEL: u32 = 0x0008_0000;
    const SCALED: u32 = 900_201;
    const UNSCALED: u32 = 900_202;
    const MAGE: u8 = 8;
    let heal = |id: u32, attributes: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_HEAL, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.base_points = [99, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.spell_level = 20;
        spell.attributes = attributes;
        spell
    };
    let mut fixture = TestMap::new().with_spells_and_creature_spell_power(
        [heal(SCALED, SCALES_WITH_CREATURE_LEVEL), heal(UNSCALED, 0)],
        [(8, MAGE, 5.0), (20, MAGE, 20.0)],
    );
    let mut healed_by = |spell: u32| {
        let mob = fixture.spawn_creature(|creature| {
            creature.level = 8;
            creature.unit_class = MAGE;
            creature.max_health = 1000;
            creature.health = 10;
        });
        cast_state::execute_cast(fixture.map(), mob, spell, mob, 0, None, None, true);
        match fixture.map().sim.map.get(mob) {
            Some(Entity::Creature(creature)) => creature.health - 10,
            _ => 0,
        }
    };
    // 100 × 5/20 = 25 (37 on a heal crit).
    let scaled = healed_by(SCALED);
    assert!((25..=37).contains(&scaled), "scaled heal {scaled}");
    let unscaled = healed_by(UNSCALED);
    assert!((100..=150).contains(&unscaled), "unscaled heal {unscaled}");
}
