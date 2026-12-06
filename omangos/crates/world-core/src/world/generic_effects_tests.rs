//! The `SPELLFAMILY_GENERIC` by-id `EffectDummy` / `EffectScriptEffect` arms: the item toys and
//! trinkets, the raid-boss mechanics, and the script-effect relays.

use super::cast_state::{self, ItemCast};
use super::harness::TestMap;
use super::{aura_state, generic_effects};
use crate::entities::Entity;
use crate::spells;
use shared::ObjectGuid;
use tokio::time::Instant;

/// `SPELL_EFFECT_DUMMY`.
const EFFECT_DUMMY: i32 = 3;
/// `SPELL_EFFECT_APPLY_AURA`.
const EFFECT_APPLY_AURA: i32 = 6;
/// `SPELL_EFFECT_HEAL`.
const EFFECT_HEAL: i32 = 10;
/// `SPELL_EFFECT_SCRIPT_EFFECT`.
const EFFECT_SCRIPT_EFFECT: i32 = 77;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;
/// `TARGET_UNIT_ENEMY`.
const TARGET_UNIT_ENEMY: u32 = 6;
/// `SPELL_AURA_MOD_RESISTANCE` — an inert, measurable marker aura.
const AURA_MOD_RESISTANCE: u32 = 22;
/// `SPELL_AURA_MOD_INCREASE_HEALTH`.
const AURA_MOD_INCREASE_HEALTH: u32 = 34;
/// A hostile creature faction.
const HOSTILE_FACTION: u32 = 21;

/// A zeroed `SPELLFAMILY_GENERIC` spell with `id` whose effect slot 0 is `effect` at `target`.
fn effect_spell(id: u32, effect: i32, target: u32) -> spells::SpellTemplate {
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [effect, 0, 0];
    spell.implicit_target_a = [target, 0, 0];
    spell.attributes_ex3 |= spells::SPELL_ATTR_EX3_NO_AVOIDANCE;
    spell
}

/// A marker aura spell (`+amount` resistance) landing at `target`; the custom base point, when
/// one is seeded, shows in its amount.
fn marker(id: u32, target: u32, amount: i32) -> spells::SpellTemplate {
    let mut spell = effect_spell(id, EFFECT_APPLY_AURA, target);
    spell.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
    spell.misc_value = [1, 0, 0];
    spell.base_points = [amount - 1, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell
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

fn holds(fixture: &mut TestMap, who: ObjectGuid, spell: u32) -> bool {
    holder(fixture, who, spell).is_some()
}

fn level_60_player(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_player(|player| player.level = 60)
}

fn hostile_creature(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = HOSTILE_FACTION;
    })
}

fn cast(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
    cast_state::execute_cast(fixture.map(), caster, spell, target, 0, None, None, true);
}

/// A charge-less item use carrying `spell`.
fn cast_from_item(fixture: &mut TestMap, caster: ObjectGuid, spell: u32) {
    let item = ItemCast {
        item: ObjectGuid::from_high_counter(shared::HighGuid::Item, 4_242),
        base_charges: 0,
    };
    cast_state::execute_cast(
        fixture.map(),
        caster,
        spell,
        caster,
        0,
        Some(item),
        None,
        true,
    );
}

fn vitals(fixture: &mut TestMap, who: ObjectGuid) -> (u32, u32) {
    fixture
        .map()
        .sim
        .map
        .get(who)
        .map_or((0, 0), |unit| (unit.health(), unit.max_health()))
}

// ---- F15: item-use dummies ----

/// Lifegiving Gem's Gift of Life (23725) casts 23782 (+max health) and 23783 (a heal), each seeded
/// with 15% of the user's maximum health.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 23725`)
#[tokio::test]
async fn gift_of_life_raises_and_heals_fifteen_percent_of_maximum_health() {
    const GIFT_OF_LIFE: u32 = 23_725;
    const MAX_HEALTH_HALF: u32 = 23_782;
    const HEAL_HALF: u32 = 23_783;
    let mut max_health = effect_spell(MAX_HEALTH_HALF, EFFECT_APPLY_AURA, TARGET_UNIT_CASTER);
    max_health.apply_aura = [AURA_MOD_INCREASE_HEALTH, 0, 0];
    max_health.base_dice = [1, 0, 0];
    let mut heal = effect_spell(HEAL_HALF, EFFECT_HEAL, TARGET_UNIT_CASTER);
    heal.base_dice = [1, 0, 0];
    let mut fixture = TestMap::new().with_spells([
        effect_spell(GIFT_OF_LIFE, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        max_health,
        heal,
    ]);
    let warrior = level_60_player(&mut fixture);
    let max = vitals(&mut fixture, warrior).1;
    let amount = i32::try_from(u64::from(max) * 15 / 100).expect("fits");

    cast(&mut fixture, warrior, GIFT_OF_LIFE, warrior);

    assert_eq!(
        holder(&mut fixture, warrior, MAX_HEALTH_HALF).map(|(mods, _)| mods),
        Some(vec![(AURA_MOD_INCREASE_HEALTH, amount)])
    );
    assert_eq!(generic_effects::gift_of_life_amount(3000), 450);
}

/// Wolfshead Helm Energy (17770, cast on shifting to Cat Form) grants the druid 29940's energy.
///
/// upstream: `Spell::EffectDummy` (`case 17770`)
#[tokio::test]
async fn wolfshead_helm_energy_casts_its_energize() {
    const WOLFSHEAD: u32 = 17_770;
    const ENERGY: u32 = 29_940;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(WOLFSHEAD, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        marker(ENERGY, TARGET_UNIT_CASTER, 20),
    ]);
    let druid = level_60_player(&mut fixture);

    cast(&mut fixture, druid, WOLFSHEAD, druid);

    assert!(holds(&mut fixture, druid, ENERGY));
}

/// The Arcanite Dragonling (23074) summons its guardian 19804 only when used from the item.
///
/// upstream: `Spell::EffectDummy` (`case 23074`, `if (m_CastItem)`)
#[tokio::test]
async fn arcanite_dragonling_summons_only_from_its_item() {
    const DRAGONLING: u32 = 23_074;
    const SUMMON: u32 = 19_804;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(DRAGONLING, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        marker(SUMMON, TARGET_UNIT_CASTER, 1),
    ]);
    let engineer = level_60_player(&mut fixture);

    cast(&mut fixture, engineer, DRAGONLING, engineer);
    assert!(
        !holds(&mut fixture, engineer, SUMMON),
        "no item, no dragonling"
    );

    cast_from_item(&mut fixture, engineer, DRAGONLING);
    assert!(holds(&mut fixture, engineer, SUMMON));
}

/// The Six Demon Bag (14537) always unleashes one of its seven outcomes.
///
/// upstream: `Spell::EffectDummy` (`case 14537`)
#[tokio::test]
async fn six_demon_bag_unleashes_one_of_its_outcomes() {
    const SIX_DEMON_BAG: u32 = 14_537;
    const ON_TARGET: [u32; 4] = [15_662, 11_538, 21_179, 25_189];
    /// The Polymorph outcome, whose effect names `TARGET_UNIT_CASTER` in the data: a triggered
    /// cast at the caster (the 3% backfire) must not be a hostile-mode cast `CheckCast` refuses.
    const POLYMORPH: u32 = 14_621;
    const FELHOUND: u32 = 14_642;
    let mut spells_list = vec![effect_spell(SIX_DEMON_BAG, EFFECT_DUMMY, TARGET_UNIT_ENEMY)];
    spells_list.extend(ON_TARGET.iter().map(|&id| marker(id, TARGET_UNIT_ENEMY, 1)));
    spells_list.push(marker(POLYMORPH, TARGET_UNIT_CASTER, 1));
    spells_list.push(marker(FELHOUND, TARGET_UNIT_CASTER, 1));
    let mut fixture = TestMap::new().with_spells(spells_list);
    let player = level_60_player(&mut fixture);
    let mob = hostile_creature(&mut fixture);

    cast_from_item_at(&mut fixture, player, SIX_DEMON_BAG, mob);

    let landed = ON_TARGET.iter().any(|&id| holds(&mut fixture, mob, id))
        || holds(&mut fixture, player, POLYMORPH)
        || holds(&mut fixture, player, FELHOUND);
    assert!(landed, "one of the bag's outcomes lands");
}

/// Transporter Arrival (23450, the Gadgetzan and Everlook arrival) rolls the minor malfunctions:
/// 1 in 6 the 23444 polymorph, 2 in 6 the 23445 evil twin, otherwise nothing.
///
/// upstream: `Spell::EffectDummy` (`case 23450`)
#[tokio::test]
async fn transporter_arrival_rolls_its_minor_malfunctions() {
    const ARRIVAL: u32 = 23_450;
    const POLYMORPH: u32 = 23_444;
    const EVIL_TWIN: u32 = 23_445;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(ARRIVAL, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        marker(POLYMORPH, TARGET_UNIT_CASTER, 1),
        marker(EVIL_TWIN, TARGET_UNIT_CASTER, 1),
    ]);
    let engineer = level_60_player(&mut fixture);

    let (mut polymorphs, mut twins, mut clean) = (0_u32, 0_u32, 0_u32);
    for _ in 0..600 {
        cast(&mut fixture, engineer, ARRIVAL, engineer);
        let polymorphed = holds(&mut fixture, engineer, POLYMORPH);
        let twinned = holds(&mut fixture, engineer, EVIL_TWIN);
        assert!(!(polymorphed && twinned), "one malfunction per arrival");
        match (polymorphed, twinned) {
            (true, _) => polymorphs += 1,
            (_, true) => twins += 1,
            _ => clean += 1,
        }
        aura_state::remove_aura(fixture.map(), engineer, POLYMORPH);
        aura_state::remove_aura(fixture.map(), engineer, EVIL_TWIN);
    }

    // Expected 100 / 200 / 300 out of 600.
    assert!((50..=150).contains(&polymorphs), "polymorphs: {polymorphs}");
    assert!((140..=260).contains(&twins), "evil twins: {twins}");
    assert!((230..=370).contains(&clean), "clean arrivals: {clean}");
}

fn cast_from_item_at(fixture: &mut TestMap, caster: ObjectGuid, spell: u32, target: ObjectGuid) {
    let item = ItemCast {
        item: ObjectGuid::from_high_counter(shared::HighGuid::Item, 4_243),
        base_charges: 0,
    };
    cast_state::execute_cast(
        fixture.map(),
        caster,
        spell,
        target,
        0,
        Some(item),
        None,
        true,
    );
}

// ---- F16: raid and world-boss dummies ----

/// Baron Geddon's Inferno: the tick of the 19695 aura picks the 19698 blast's damage —
/// 500, 500, 1000, 1000, 2000, 2000, 3000, 5000.
///
/// upstream: `Spell::EffectDummy` (`case 18947`)
#[tokio::test]
async fn geddons_inferno_blasts_for_the_damage_of_its_tick() {
    const INFERNO_AURA: u32 = 19_695;
    const INFERNO_DUMMY: u32 = 18_947;
    const INFERNO_BLAST: u32 = 19_698;
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const AURA_PERIODIC_TRIGGER: u32 = 23;
    let mut aura = effect_spell(INFERNO_AURA, EFFECT_APPLY_AURA, TARGET_UNIT_CASTER);
    aura.apply_aura = [AURA_PERIODIC_TRIGGER, 0, 0];
    aura.amplitude = [1_000, 0, 0];
    aura.effect_trigger_spell = [INFERNO_DUMMY, 0, 0];
    let mut fixture = TestMap::new().with_spells([
        aura.clone(),
        effect_spell(INFERNO_DUMMY, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        marker(INFERNO_BLAST, TARGET_UNIT_CASTER, 1),
    ]);
    let geddon = hostile_creature(&mut fixture);
    let start = Instant::now();
    fixture.map().sim.aura.book.apply(
        &crate::auras::Application {
            effect_mask: crate::spells::ALL_EFFECTS,
            target: geddon,
            caster: geddon,
            spell: &aura,
            positive: false,
            duration_ms: 8_000,
            rolled: [(AURA_PERIODIC_TRIGGER, INFERNO_DUMMY), (0, 0), (0, 0)],
            caster_level: 60,
            stacks_across_casters: false,
            cast_item: None,
            triggered_by: None,
            diminish_group: spells::DiminishingGroup::None,
        },
        start.into_std(),
    );

    let mut blasts = Vec::new();
    for tick in 1..=3_u64 {
        aura_state::remove_aura(fixture.map(), geddon, INFERNO_BLAST);
        aura_state::process_auras(
            fixture.map(),
            start + std::time::Duration::from_millis(tick * 1_000 + 100),
        );
        blasts.push(holder(&mut fixture, geddon, INFERNO_BLAST).map(|(mods, _)| mods));
    }

    assert_eq!(
        blasts,
        [500, 500, 1000].map(|damage| Some(vec![(AURA_MOD_RESISTANCE, damage)]))
    );
    assert_eq!(
        generic_effects::INFERNO_DAMAGE_FOR_TICK,
        [500, 500, 1000, 1000, 2000, 2000, 3000, 5000]
    );
}

/// Dragon Orb (19869, the Orb of Domination's goober spell) has a player free of Mind Exhaustion
/// (23958) cast Possess (19832); an exhausted player gets nothing.
///
/// upstream: `Spell::EffectDummy` (`case 19869`)
#[tokio::test]
async fn dragon_orb_possesses_only_for_a_rested_player() {
    const DRAGON_ORB: u32 = 19_869;
    const POSSESS: u32 = 19_832;
    const MIND_EXHAUSTION: u32 = 23_958;
    let exhaustion = marker(MIND_EXHAUSTION, TARGET_UNIT_CASTER, 1);
    let mut fixture = TestMap::new().with_spells([
        effect_spell(DRAGON_ORB, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        marker(POSSESS, TARGET_UNIT_CASTER, 1),
        exhaustion.clone(),
    ]);
    let rested = level_60_player(&mut fixture);
    let exhausted = level_60_player(&mut fixture);
    aura_state::apply_spell_auras(
        fixture.map(),
        exhausted,
        exhausted,
        &exhaustion,
        0,
        spells::ALL_EFFECTS,
    );

    cast(&mut fixture, rested, DRAGON_ORB, rested);
    cast(&mut fixture, exhausted, DRAGON_ORB, exhausted);

    assert!(holds(&mut fixture, rested, POSSESS));
    assert!(!holds(&mut fixture, exhausted, POSSESS));
}

/// Hourglass Sand (23645) removes Brood Affliction: Bronze (23170) from its user.
///
/// upstream: `Spell::EffectDummy` (`case 23645`)
#[tokio::test]
async fn hourglass_sand_cures_brood_affliction_bronze() {
    const HOURGLASS_SAND: u32 = 23_645;
    const BRONZE: u32 = 23_170;
    let bronze = marker(BRONZE, TARGET_UNIT_CASTER, 1);
    let mut fixture = TestMap::new().with_spells([
        effect_spell(HOURGLASS_SAND, EFFECT_DUMMY, TARGET_UNIT_CASTER),
        bronze.clone(),
    ]);
    let raider = level_60_player(&mut fixture);
    aura_state::apply_spell_auras(
        fixture.map(),
        raider,
        raider,
        &bronze,
        0,
        spells::ALL_EFFECTS,
    );
    assert!(holds(&mut fixture, raider, BRONZE));

    cast(&mut fixture, raider, HOURGLASS_SAND, raider);

    assert!(!holds(&mut fixture, raider, BRONZE));
}

/// Azuregos' Arcane Vacuum (21147) wipes the struck player's threat and summons him (21150).
///
/// upstream: `Spell::EffectDummy` (`case 21147`)
#[tokio::test]
async fn arcane_vacuum_wipes_threat_and_summons_the_player() {
    const ARCANE_VACUUM: u32 = 21_147;
    const SUMMON_PLAYER: u32 = 21_150;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(ARCANE_VACUUM, EFFECT_DUMMY, TARGET_UNIT_ENEMY),
        marker(SUMMON_PLAYER, TARGET_UNIT_ENEMY, 1),
    ]);
    let azuregos = hostile_creature(&mut fixture);
    let player = level_60_player(&mut fixture);
    super::threat_state::add_threat(fixture.map(), azuregos, player, 500.0, Instant::now());

    cast(&mut fixture, azuregos, ARCANE_VACUUM, player);

    let threat = fixture
        .map()
        .sim
        .threat_state
        .table
        .get(&azuregos)
        .and_then(|list| list.get(&player))
        .copied();
    assert_eq!(threat, Some(0.0));
    assert!(holds(&mut fixture, player, SUMMON_PLAYER));
}

/// Magmadar's Lava Bomb (19411) makes the struck player cast the fire-patch summon 20494.
///
/// upstream: `Spell::EffectDummy` (`case 19411`)
#[tokio::test]
async fn lava_bomb_makes_the_target_summon_the_fire_patch() {
    const LAVA_BOMB: u32 = 19_411;
    const SUMMON_LAVA_BOMB: u32 = 20_494;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(LAVA_BOMB, EFFECT_DUMMY, TARGET_UNIT_ENEMY),
        marker(SUMMON_LAVA_BOMB, TARGET_UNIT_CASTER, 1),
    ]);
    let magmadar = hostile_creature(&mut fixture);
    let player = level_60_player(&mut fixture);

    cast(&mut fixture, magmadar, LAVA_BOMB, player);

    assert!(holds(&mut fixture, player, SUMMON_LAVA_BOMB));
}

/// Ysondre's Summon Demented Druid Spirit (24796) summons one spirit per struck PLAYER only.
///
/// upstream: `Spell::EffectDummy` (`case 24796`)
#[tokio::test]
async fn ysondre_summons_a_druid_spirit_per_player_only() {
    const SUMMON_DRUIDS: u32 = 24_796;
    const SUMMON_SPIRIT: u32 = 24_795;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(SUMMON_DRUIDS, EFFECT_DUMMY, TARGET_UNIT_ENEMY),
        marker(SUMMON_SPIRIT, TARGET_UNIT_ENEMY, 1),
    ]);
    let ysondre = hostile_creature(&mut fixture);
    let player = level_60_player(&mut fixture);
    let pet = fixture.spawn_creature(|creature| creature.level = 60);

    cast(&mut fixture, ysondre, SUMMON_DRUIDS, pet);
    assert!(!holds(&mut fixture, pet, SUMMON_SPIRIT));

    cast(&mut fixture, ysondre, SUMMON_DRUIDS, player);
    assert!(holds(&mut fixture, player, SUMMON_SPIRIT));
}

// ---- F27: SPELLFAMILY_GENERIC script effects ----

/// Shadow Flame (22539) lays the 22682 damage-over-time on a raider without Onyxia Scale Cloak and spares one
/// wearing it (22683).
///
/// upstream: `Spell::EffectScriptEffect` (`case 22539`)
#[tokio::test]
async fn shadow_flame_burns_only_raiders_without_the_cloak() {
    const SHADOW_FLAME: u32 = 22_539;
    const SHADOW_FLAME_DOT: u32 = 22_682;
    const ONYXIA_SCALE_CLOAK: u32 = 22_683;
    let cloak = marker(ONYXIA_SCALE_CLOAK, TARGET_UNIT_CASTER, 1);
    let mut fixture = TestMap::new().with_spells([
        effect_spell(SHADOW_FLAME, EFFECT_SCRIPT_EFFECT, TARGET_UNIT_ENEMY),
        marker(SHADOW_FLAME_DOT, TARGET_UNIT_ENEMY, 1),
        cloak.clone(),
    ]);
    let drake = hostile_creature(&mut fixture);
    let bare = level_60_player(&mut fixture);
    let cloaked = level_60_player(&mut fixture);
    aura_state::apply_spell_auras(
        fixture.map(),
        cloaked,
        cloaked,
        &cloak,
        0,
        spells::ALL_EFFECTS,
    );

    cast(&mut fixture, drake, SHADOW_FLAME, bare);
    cast(&mut fixture, drake, SHADOW_FLAME, cloaked);

    assert!(holds(&mut fixture, bare, SHADOW_FLAME_DOT));
    assert!(!holds(&mut fixture, cloaked, SHADOW_FLAME_DOT));
}

/// Moam's Drain Mana (25676) drains through 25671, whose own script effect has the drained player
/// cast 26639 back at Moam.
///
/// upstream: `Spell::EffectScriptEffect` (`case 25676` → 25671, `case 25671` → 26639)
#[tokio::test]
async fn moams_drain_mana_relays_through_the_drain_and_back() {
    const MOAM_DRAIN: u32 = 25_676;
    const DRAIN: u32 = 25_671;
    const DRAIN_BACK: u32 = 26_639;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(MOAM_DRAIN, EFFECT_SCRIPT_EFFECT, TARGET_UNIT_ENEMY),
        effect_spell(DRAIN, EFFECT_SCRIPT_EFFECT, TARGET_UNIT_ENEMY),
        marker(DRAIN_BACK, TARGET_UNIT_ENEMY, 1),
    ]);
    let moam = hostile_creature(&mut fixture);
    let player = level_60_player(&mut fixture);

    cast(&mut fixture, moam, MOAM_DRAIN, player);

    assert!(holds(&mut fixture, moam, DRAIN_BACK));
}

/// Brittle Armor (24590, every hit taken under the Zandalarian Hero Badge) wears one stack off the
/// 24575 buff.
///
/// upstream: `Spell::EffectScriptEffect` (`case 24590`, `RemoveAuraHolderFromStack(24575)`)
#[tokio::test]
async fn brittle_armor_wears_one_stack_per_hit() {
    const WEAR: u32 = 24_590;
    const BRITTLE_ARMOR: u32 = 24_575;
    let mut armor = marker(BRITTLE_ARMOR, TARGET_UNIT_CASTER, 200);
    armor.stack_amount = 10;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(WEAR, EFFECT_SCRIPT_EFFECT, TARGET_UNIT_CASTER),
        armor,
    ]);
    let warrior = level_60_player(&mut fixture);
    cast(&mut fixture, warrior, BRITTLE_ARMOR, warrior);
    assert_eq!(
        holder(&mut fixture, warrior, BRITTLE_ARMOR).map(|(_, stacks)| stacks),
        Some(10)
    );

    cast(&mut fixture, warrior, WEAR, warrior);

    assert_eq!(
        holder(&mut fixture, warrior, BRITTLE_ARMOR).map(|(_, stacks)| stacks),
        Some(9)
    );
}

/// The Uther's / Grom's Tribute script effect hands each race its own blessing; another race
/// gets nothing.
///
/// upstream: `Spell::EffectScriptEffect` (`case 24194` / `case 24195`)
#[tokio::test]
async fn a_tribute_blesses_by_race() {
    const UTHERS_TRIBUTE: u32 = 24_194;
    const HUMAN_BLESSING: u32 = 24_105;
    let mut fixture = TestMap::new().with_spells([
        effect_spell(UTHERS_TRIBUTE, EFFECT_SCRIPT_EFFECT, TARGET_UNIT_CASTER),
        marker(HUMAN_BLESSING, TARGET_UNIT_CASTER, 1),
    ]);
    let human = fixture.spawn_player(|player| player.race = 1);
    let orc = fixture.spawn_player(|player| player.race = 2);

    cast(&mut fixture, human, UTHERS_TRIBUTE, human);
    cast(&mut fixture, orc, UTHERS_TRIBUTE, orc);

    assert!(holds(&mut fixture, human, HUMAN_BLESSING));
    assert!(!holds(&mut fixture, orc, HUMAN_BLESSING));
    assert!(matches!(
        fixture.map().sim.map.get(orc),
        Some(Entity::Player(_))
    ));
}

/// Reindeer Transformation (25860) on an epic-mounted player dismounts him into the 100% reindeer
/// (25859): the speed is read off the mount being replaced, not after it is gone
/// (`docs/porting/UPSTREAM_BUGS.md` U61).
///
/// upstream: `Spell::EffectDummy` (`case 25860`)
#[tokio::test]
async fn reindeer_transformation_keeps_an_epic_mounts_speed() {
    const REINDEER: u32 = 25_860;
    const FAST_REINDEER: u32 = 25_859;
    const SLOW_REINDEER: u32 = 25_858;
    const EPIC_MOUNT: u32 = 23_221;
    /// `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED`.
    const AURA_MOD_INCREASE_MOUNTED_SPEED: u32 = 32;
    let mut mount = effect_spell(EPIC_MOUNT, EFFECT_APPLY_AURA, TARGET_UNIT_CASTER);
    mount.effect = [EFFECT_APPLY_AURA, EFFECT_APPLY_AURA, 0];
    mount.implicit_target_a = [TARGET_UNIT_CASTER, TARGET_UNIT_CASTER, 0];
    mount.apply_aura = [
        crate::auras::AURA_MOUNTED,
        AURA_MOD_INCREASE_MOUNTED_SPEED,
        0,
    ];
    mount.misc_value = [14_632, 0, 0];
    mount.base_points = [-1, 99, 0];
    mount.base_dice = [1, 1, 0];
    let mut fixture = TestMap::new()
        .with_spells([
            effect_spell(REINDEER, EFFECT_DUMMY, TARGET_UNIT_CASTER),
            mount,
            marker(FAST_REINDEER, TARGET_UNIT_CASTER, 1),
            marker(SLOW_REINDEER, TARGET_UNIT_CASTER, 1),
        ])
        .with_creature_displays([(14_632, 14_337)]);
    let rider = level_60_player(&mut fixture);
    cast(&mut fixture, rider, EPIC_MOUNT, rider);
    assert!(holds(&mut fixture, rider, EPIC_MOUNT));

    cast(&mut fixture, rider, REINDEER, rider);

    assert!(!holds(&mut fixture, rider, EPIC_MOUNT), "dismounted");
    assert!(holds(&mut fixture, rider, FAST_REINDEER));
    assert!(!holds(&mut fixture, rider, SLOW_REINDEER));
}

/// A native script that records the custom AI events it hears by raising a unit flag — the
/// receiving end of a core effect's `SendAIEvent`.
struct CustomEventEar;

/// The flag [`CustomEventEar`] raises on `AI_EVENT_CUSTOM_A`.
const HEARD_CUSTOM_A: u32 = 0x0000_0001;

impl crate::scripts::CreatureScript for CustomEventEar {
    fn on_notify(&mut self, ctx: &mut super::ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        if event == crate::scripts::AI_EVENT_CUSTOM_A {
            ctx.set_unit_flag(HEARD_CUSTOM_A, true);
        }
    }
}

/// Each Emberseer Growing pulse (16049, a bare dummy at the caster's location) sends the caster's
/// AI `AI_EVENT_CUSTOM_A` — the signal Pyroguard Emberseer counts his growth stacks by.
///
/// upstream: `Spell::EffectDummy` (`case 16049`) — `SendAIEvent(AI_EVENT_CUSTOM_A, m_caster,
/// m_caster)`
#[tokio::test]
async fn emberseer_growing_tells_the_casters_ai_it_grew() {
    const EMBERSEER_GROWING: u32 = 16_049;
    let mut fixture = TestMap::new().with_spells([effect_spell(
        EMBERSEER_GROWING,
        EFFECT_DUMMY,
        spells::TARGET_LOCATION_CASTER_DEST,
    )]);
    let emberseer = hostile_creature(&mut fixture);
    fixture
        .map()
        .sim
        .scripts
        .creatures
        .insert(emberseer, Box::new(CustomEventEar));

    cast(&mut fixture, emberseer, EMBERSEER_GROWING, emberseer);

    let flags = match fixture.map().sim.map.get(emberseer) {
        Some(Entity::Creature(creature)) => creature.unit_flags,
        _ => 0,
    };
    assert_ne!(flags & HEARD_CUSTOM_A, 0, "Emberseer's AI heard the pulse");
}

/// Summon Cyclonian (8606) brings Cyclonian (6239) down at the cast's database destination, on an
/// out-of-combat 30 s timer; a cast with no destination summons nothing.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 8606`, :400-409)
#[tokio::test]
async fn summon_cyclonian_summons_him_at_the_destination() {
    const SUMMON_CYCLONIAN: u32 = 8_606;
    const CYCLONIAN: u32 = 6_239;
    let mut fixture = TestMap::new().with_spells([effect_spell(
        SUMMON_CYCLONIAN,
        EFFECT_DUMMY,
        TARGET_UNIT_CASTER,
    )]);
    let player = level_60_player(&mut fixture);

    cast(&mut fixture, player, SUMMON_CYCLONIAN, player);
    assert!(
        fixture.map().sim.summons.requested.is_empty(),
        "no destination, no Cyclonian"
    );

    fixture
        .map()
        .sim
        .cast
        .dests
        .insert(player, (12.0, 34.0, 5.0));
    cast(&mut fixture, player, SUMMON_CYCLONIAN, player);
    let summoned: Vec<_> = fixture
        .map()
        .sim
        .summons
        .requested
        .iter()
        .map(|request| {
            (
                request.entry,
                request.position.x,
                request.position.y,
                request.position.z,
                request.spawn,
            )
        })
        .collect();
    assert_eq!(
        summoned,
        vec![(
            CYCLONIAN,
            12.0,
            34.0,
            5.0,
            super::summon_state::TempSpawn::timed_ooc(30_000)
        )]
    );
}

/// Temperature Reading (16378): each Charred Vale spawn answers with one of its own lines, and only
/// the quest-completion spawn (guid 23716) gives the player's quest its event credit.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 16378`,
/// :558-604)
#[tokio::test]
async fn temperature_reading_credits_only_the_completion_spawn() {
    const TEMPERATURE_READING: u32 = 16_378;
    const QUEST: u32 = 974;
    const SPOT_ENTRY: u32 = 10_541;
    let mut fixture = TestMap::new().with_spells([effect_spell(
        TEMPERATURE_READING,
        EFFECT_DUMMY,
        TARGET_UNIT_ENEMY,
    )]);
    let mut quest = crate::quests::QuestTemplate {
        entry: QUEST,
        max_level: 255,
        ..Default::default()
    };
    quest.req_creature_or_go[0] = i32::try_from(SPOT_ENTRY).unwrap_or(0);
    quest.req_creature_count[0] = 1;
    fixture.map().sim.quest_store =
        std::sync::Arc::new(crate::quests::QuestStore::from_templates([quest]));
    let line = |text: &str| crate::scripts::ScriptText {
        content: crate::locales::LocaleText::new(text.to_owned()),
        chat_type: 0,
        language: 0,
        sound: 0,
        emote: 0,
    };
    fixture.map().sim.script_services.texts =
        std::sync::Arc::new(crate::scripts::ScriptTexts::from_rows(
            [
                -1_010_012, -1_010_013, -1_010_014, -1_010_018, -1_010_019, -1_010_020, -1_010_021,
            ]
            .map(|id| (id, line("reading"))),
        ));
    let player = level_60_player(&mut fixture);
    if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(player) {
        p.quest_log.push(crate::entities::QuestSlot {
            quest: QUEST,
            status: crate::quests::status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        });
    }
    let spot = |fixture: &mut TestMap, db_guid: u32| {
        fixture.spawn_creature(|creature| {
            creature.entry = SPOT_ENTRY;
            creature.guid =
                ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, SPOT_ENTRY, db_guid);
        })
    };
    let credit = |fixture: &mut TestMap| match fixture.map().sim.map.get(player) {
        Some(Entity::Player(p)) => p.quest_log.first().map_or(0, |slot| slot.counts[0]),
        _ => 0,
    };
    let said = |fixture: &mut TestMap| {
        fixture.drain_packets(player).iter().any(|out| {
            matches!(out, crate::world::Outgoing::Packet { opcode, .. }
                if *opcode == wire::opcodes::SMSG_MESSAGECHAT)
        })
    };

    let first = spot(&mut fixture, 23_712);
    fixture.drain_packets(player);
    cast(&mut fixture, player, TEMPERATURE_READING, first);
    assert!(said(&mut fixture), "the first spot gives its reading");
    assert_eq!(credit(&mut fixture), 0, "and no credit");

    let last = spot(&mut fixture, 23_716);
    cast(&mut fixture, player, TEMPERATURE_READING, last);
    assert!(said(&mut fixture), "the completion spot gives its reading");
    assert_eq!(credit(&mut fixture), 1, "and the quest's event credit");
}
