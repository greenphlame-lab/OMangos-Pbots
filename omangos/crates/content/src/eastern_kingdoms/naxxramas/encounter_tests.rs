//! Encounter-level tests for the Naxxramas scripts: each drives a boss (or a spell script) through
//! a real [`ScriptHarness`] map and pins the upstream behaviour the deep parity check found broken.

use super::*;
use world_core::spells::{SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate};
use world_core::world::testkit::ScriptHarness;

/// `TARGET_UNIT_CASTER` / `TARGET_UNIT_ENEMY`.
const TARGET_CASTER: u32 = 1;
const TARGET_ENEMY: u32 = 6;
/// `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE`.
const EFFECT_APPLY_AURA: i32 = 6;
const AURA_MOD_RESISTANCE: u32 = 22;

/// A bare one-effect spell aimed at `target`, never missing.
fn spell(id: u32, effect: i32, target: u32) -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = id;
    spell.effect = [effect, 0, 0];
    spell.implicit_target_a = [target, 0, 0];
    spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
    spell
}

/// A `MOD_RESISTANCE` marker aura, so a landed cast shows on its target.
fn marker(id: u32, target: u32) -> SpellTemplate {
    let mut marker = spell(id, EFFECT_APPLY_AURA, target);
    marker.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
    marker.misc_value = [1, 0, 0];
    marker.base_dice = [1, 0, 0];
    marker
}

/// A Naxxramas instance map holding a self-targeted marker for every spell in `spells`.
fn naxx(spells: &[u32]) -> ScriptHarness {
    ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells(spells.iter().map(|&id| marker(id, TARGET_CASTER)))
}

/// A hostile raid boss template.
fn boss(creature: &mut world_core::entities::Creature) {
    creature.faction = 21;
    creature.level = 63;
}

/// Ticks `creature`'s script for `total_ms` in half-second steps and fails the moment it casts one
/// of `rotation` itself — a pending cast of it, or its marker landing on the creature or `players`.
fn assert_script_never_casts(
    map: &mut ScriptHarness,
    creature: ObjectGuid,
    players: &[ObjectGuid],
    rotation: &[u32],
    total_ms: u32,
) {
    let mut elapsed = 0;
    while elapsed < total_ms {
        map.update(creature, 500);
        elapsed += 500;
        if let Some(spell) = map.casting(creature) {
            assert!(
                !rotation.contains(&spell),
                "the script itself began casting {spell} at {elapsed} ms — that is its spell \
                 list's to cast"
            );
        }
        for &spell in rotation {
            for &unit in std::iter::once(&creature).chain(players) {
                assert!(
                    map.aura_casters(unit, spell).is_empty(),
                    "the script itself cast {spell} at {elapsed} ms — that is its spell list's to cast"
                );
            }
        }
    }
}

// ── NAXX-02 / NAXX-15: the scripts leave the creature_spell_list rotation to the list ──────────

/// Heigan's Decrepit Fever and Mana Burn come from list 1593601 alone. upstream: `boss_heigan.cpp`
/// has no Fever or Mana Burn action — `ExecuteAction` only taunts and switches phase.
#[tokio::test]
async fn heigan_leaves_fever_and_mana_burn_to_his_spell_list() {
    let rotation = [SPELL_DECREPIT_FEVER, SPELL_HEIGAN_MANA_BURN];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let heigan = map.spawn_scripted(15_936, Box::<HeiganAi>::default(), boss);
    map.engage(heigan, player);

    assert_script_never_casts(&mut map, heigan, &[player], &rotation, 80_000);
}

/// Gluth's Mortal Wound, Frenzy, Terrifying Roar, Decimate and Berserk come from list 1593201
/// alone; his combat actions for them are vestigial. upstream: `boss_gluth.cpp` `ExecuteAction`
/// handles only `GLUTH_CHOW_DELAY`.
#[tokio::test]
async fn gluth_leaves_his_rotation_to_his_spell_list() {
    let rotation = [
        SPELL_MORTAL_WOUND,
        SPELL_GLUTH_FRENZY,
        SPELL_TERRIFYING_ROAR,
        SPELL_DECIMATE,
        SPELL_GLUTH_BERSERK,
    ];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let gluth = map.spawn_scripted(15_932, Box::<GluthAi>::default(), boss);
    map.engage(gluth, player);
    let full = map.ctx(gluth).unit_health(player);

    assert_script_never_casts(&mut map, gluth, &[player], &rotation, 400_000);
    assert_eq!(
        map.ctx(gluth).unit_health(player),
        full,
        "no scripted Decimate floors the raid — 28374 is the list's"
    );
}

/// Sapphiron's ground phase (Cleave, Tail Sweep, Life Drain, Blizzard) is `SPELLSET_GROUND` alone.
/// upstream: `boss_sapphiron.cpp` has no ground-ability actions.
#[tokio::test]
async fn sapphiron_leaves_his_ground_rotation_to_his_spell_list() {
    let rotation = [
        SPELL_SAPPH_CLEAVE,
        SPELL_TAIL_SWEEP,
        SPELL_LIFE_DRAIN,
        SPELL_SUMMON_BLIZZARD_INIT,
    ];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let sapphiron = map.spawn_scripted(15_989, Box::<SapphironAi>::default(), boss);
    map.engage(sapphiron, player);

    assert_script_never_casts(&mut map, sapphiron, &[player], &rotation, 45_000);
}

/// Thaddius's Polarity Shift, Chain/Ball Lightning and Berserk are list 1592801 alone. upstream:
/// `boss_thaddius.cpp` has no rotation actions (`THADDIUS_ACTION_MAX` is 0).
#[tokio::test]
async fn thaddius_leaves_his_rotation_to_his_spell_list() {
    let rotation = [
        SPELL_CHAIN_LIGHTNING,
        SPELL_BALL_LIGHTNING,
        SPELL_POLARITY_SHIFT,
        SPELL_THADDIUS_BERSERK,
    ];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let thaddius = map.spawn_scripted(15_928, Box::<ThaddiusAi>::default(), boss);
    map.engage(thaddius, player);
    map.dispatch(thaddius, |script, ctx| {
        script.on_notify(ctx, ObjectGuid::EMPTY, EVENT_THADDIUS_ACTIVATE);
    });

    assert_script_never_casts(&mut map, thaddius, &[player], &rotation, 400_000);
}

/// Stalagg and Feugen's War Stomp, Power Surge / Static Field and Magnetic Pull are their lists'
/// (1592901 / 1593001). upstream: `boss_thaddiusAddsAI` has no rotation actions; Stalagg only answers
/// his list's Magnetic Pull A in `OnSpellCast`.
#[tokio::test]
async fn stalagg_and_feugen_leave_their_rotations_to_their_spell_lists() {
    let rotation = [
        SPELL_WARSTOMP,
        SPELL_POWERSURGE,
        SPELL_STATIC_FIELD,
        SPELL_MAGNETIC_PULL,
    ];
    for (entry, script) in [
        (
            NPC_STALAGG,
            Box::new(ThaddiusAddAi::stalagg()) as Box<dyn CreatureScript>,
        ),
        (
            NPC_FEUGEN,
            Box::new(ThaddiusAddAi::feugen()) as Box<dyn CreatureScript>,
        ),
    ] {
        let mut map = naxx(&rotation);
        let player = map.spawn_player();
        let add = map.spawn_scripted(entry, script, boss);
        map.engage(add, player);

        assert_script_never_casts(&mut map, add, &[player], &rotation, 60_000);
    }
}

/// Gothik's ground-phase Shadow Bolt is list 1606001's. upstream: `boss_gothik.cpp` has no Shadow
/// Bolt action; `HandleGroundPhase` only `AddInitialCooldowns` for the list.
#[tokio::test]
async fn gothik_leaves_shadow_bolt_to_his_spell_list() {
    let rotation = [SPELL_GOTHIK_SHADOWBOLT];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let gothik = map.spawn_scripted(16_060, Box::<GothikAi>::default(), boss);
    map.engage(gothik, player);

    assert_script_never_casts(&mut map, gothik, &[player], &rotation, 330_000);
}

/// Kel'Thuzad's phase-2 rotation is list 1599001 alone. upstream: `boss_kelthuzad.cpp`'s only
/// combat action is `KELTHUZAD_PHASE_GUARDIANS`.
#[tokio::test]
async fn kelthuzad_leaves_his_phase_two_rotation_to_his_spell_list() {
    let rotation = [
        SPELL_KT_FROST_BOLT,
        SPELL_KT_FROST_BOLT_NOVA,
        SPELL_KT_CHAINS,
        SPELL_KT_MANA_DETONATION,
        SPELL_KT_SHADOW_FISSURE,
        SPELL_KT_FROST_BLAST,
    ];
    let mut map = naxx(&rotation);
    let player = map.spawn_player();
    let kelthuzad = map.spawn_scripted(NPC_KELTHUZAD, Box::<KelthuzadAi>::default(), boss);
    map.dispatch(kelthuzad, |script, ctx| {
        script.on_notify(ctx, ObjectGuid::EMPTY, EVENT_KELTHUZAD_CHANNEL);
    });
    // Through the 5m25s channel into phase 2.
    for _ in 0..KT_MAX_CHANNEL_TICKS {
        map.update(kelthuzad, 1_000);
    }
    map.engage(kelthuzad, player);

    assert_script_never_casts(&mut map, kelthuzad, &[player], &rotation, 120_000);
}

/// Each Horseman's Mark and signature ability come from his list (1606x01) alone — the script casting
/// them too stacked the Marks at double rate. upstream: `boss_four_horsemen.cpp` — no Mark or
/// signature action; `Reset` only `SetSpellList(SpellList)`.
#[tokio::test]
async fn the_horsemen_leave_their_marks_and_signatures_to_their_spell_lists() {
    for (entry, which) in [
        (NPC_BLAUMEUX, Horseman::Blaumeux),
        (NPC_MOGRAINE, Horseman::Mograine),
        (NPC_THANE, Horseman::Korthazz),
        (NPC_ZELIEK, Horseman::Zeliek),
    ] {
        let rotation = [which.mark(), which.signature()];
        let mut map = naxx(&rotation);
        let player = map.spawn_player();
        let horseman = map.spawn_scripted(entry, Box::new(HorsemanAi::new(which)), boss);
        map.engage(horseman, player);

        assert_script_never_casts(&mut map, horseman, &[player], &rotation, 60_000);
    }
}

/// At twenty minutes each Horseman swaps to his enrage list (template list + 1: Marks every second),
/// and not before — Sir Zeliek included, whose upstream action ids are crossed so his enrage list
/// arrives with his first taunt. upstream: `boss_four_horsemen.cpp` `*_ENRAGE` →
/// `SetSpellList(GetCreatureInfo()->SpellList + 1)`; `docs/porting/UPSTREAM_BUGS.md` (Sir Zeliek
/// enrages with his first taunt).
#[tokio::test]
async fn the_horsemen_swap_to_their_enrage_lists_at_twenty_minutes() {
    for (entry, which, list) in [
        (NPC_BLAUMEUX, Horseman::Blaumeux, 1_606_501),
        (NPC_MOGRAINE, Horseman::Mograine, 1_606_201),
        (NPC_THANE, Horseman::Korthazz, 1_606_401),
        (NPC_ZELIEK, Horseman::Zeliek, 1_606_301),
    ] {
        let mut map = naxx(&[]);
        let player = map.spawn_player();
        let horseman = map.spawn_scripted(entry, Box::new(HorsemanAi::new(which)), |creature| {
            boss(creature);
            creature.spell_list_id = list;
        });
        map.engage(horseman, player);
        for _ in 0..(HORSEMEN_ENRAGE_MS / 1_000 - 1) {
            map.update(horseman, 1_000);
        }
        assert_eq!(map.spell_list(horseman), list, "19:59 into the fight");

        map.update(horseman, 1_000);

        assert_eq!(map.spell_list(horseman), list + 1, "20:00 into the fight");
    }
}

// ── Shared fixtures for the spell-script tests below ───────────────────────────────────────────

/// `SPELL_EFFECT_SCHOOL_DAMAGE` / `SPELL_EFFECT_DUMMY` / `SPELL_EFFECT_SUMMON_WILD` /
/// `SPELL_EFFECT_SCRIPT_EFFECT`.
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
const EFFECT_DUMMY: i32 = 3;
const EFFECT_SUMMON_WILD: i32 = 41;
const EFFECT_SCRIPT_EFFECT: i32 = 77;
/// `TARGET_UNIT_SCRIPT_NEAR_CASTER` / `TARGET_LOCATION_CASTER_SRC` /
/// `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_SRC_LOC` / `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` /
/// `TARGET_LOCATION_CASTER_DEST`.
const TARGET_SCRIPT_NEAR_CASTER: u32 = 38;
const TARGET_CASTER_SRC: u32 = 22;
const TARGET_SCRIPT_AOE_AT_SRC: u32 = 7;
const TARGET_ENEMY_AOE_AT_SRC: u32 = 15;
const TARGET_CASTER_DEST: u32 = 18;
/// `SpellTargetType`: a living creature / a corpse / a string id.
const SCRIPT_TARGET_CREATURE: u8 = 1;
const SCRIPT_TARGET_DEAD: u8 = 2;
const SCRIPT_TARGET_STRING_ID: u8 = 5;
/// A `SpellRadius.dbc` index the fixtures give a 100-yard reach.
const RADIUS_100: u32 = 12;

/// A `SUMMON_WILD` of `entry` at the caster.
fn summon(id: u32, entry: u32) -> SpellTemplate {
    let mut summon = spell(id, EFFECT_SUMMON_WILD, TARGET_CASTER_DEST);
    summon.misc_value = [i32::try_from(entry).expect("entry fits"), 0, 0];
    summon
}

/// An area spell gathering around its caster: `effect` over the units target mode `b` admits
/// within 100 yd.
fn area(id: u32, effect: i32, b: u32) -> SpellTemplate {
    let mut area = spell(id, effect, TARGET_CASTER_SRC);
    area.implicit_target_b = [b, 0, 0];
    area.radius_index = [RADIUS_100, 0, 0];
    area
}

/// The counter part of `guid` — the summon allocation order.
fn counter(guid: ObjectGuid) -> u32 {
    guid.counter()
}

/// Places a creature of `entry` at `(x, y)` on the map's origin plane.
fn place(map: &mut ScriptHarness, entry: u32, x: f32, y: f32) -> ObjectGuid {
    map.spawn_creature(entry, |creature| {
        creature.position.x = x;
        creature.position.y = y;
    })
}

// ── NAXX-03: Kel'Thuzad's adds are raised by his alcove triggers / windows on his behalf ────────

/// A summon periodic's trigger (28415) strikes ONE of his alcove triggers — the creatures his spawn
/// data tags `KEL_THUZAD_WORLD_TRIGGERS_ADDS` — and that trigger raises the Soldier on Kel'Thuzad's
/// behalf, so it is his AI that hears the summon and sets it milling about its alcove. upstream:
/// `boss_kelthuzad.cpp` `TriggerKTAdd` (`unitTarget->CastSpell(nullptr, SPELL_SUMMON_TYPE_A, …,
/// originalCaster)`) + `boss_kelthuzadAI::JustSummoned`; spell 28415's
/// `MaxAffectedTargets = 1`.
#[tokio::test]
async fn kelthuzads_alcove_trigger_raises_his_soldier_on_his_behalf() {
    let mut trigger_spell = area(28_415, EFFECT_SCRIPT_EFFECT, TARGET_SCRIPT_AOE_AT_SRC);
    trigger_spell.max_affected_targets = 1;
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spell_radius(RADIUS_100, 100.0)
        .with_spells_and_script_targets(
            [trigger_spell, summon(28_421, NPC_SOLDIER_FROZEN)],
            [(
                28_415,
                SCRIPT_TARGET_STRING_ID,
                STRING_ID_KT_WORLD_TRIGGERS_ADDS,
            )],
        )
        .with_spell_scripts([(
            28_415,
            Box::new(TriggerKtAdd::soldier()) as Box<dyn SpellScript>,
        )]);
    let kelthuzad = map.spawn_scripted(NPC_KELTHUZAD, Box::<KelthuzadAi>::default(), boss);
    let alcoves: Vec<ObjectGuid> = (0..3_u8)
        .map(|i| {
            map.spawn_creature(NPC_WORLD_TRIGGER, |creature| {
                creature.position.x = 20.0 + f32::from(i);
                creature.spawn_string_id = STRING_ID_KT_WORLD_TRIGGERS_ADDS;
            })
        })
        .collect();
    // An untagged World Trigger in reach is no alcove.
    place(&mut map, NPC_WORLD_TRIGGER, 5.0, 0.0);
    let soldier = map.next_summon_guid(NPC_SOLDIER_FROZEN);

    // Act — his periodic's tick.
    map.ctx(kelthuzad).cast_triggered(kelthuzad, 28_415);

    // Assert — exactly one Soldier was raised, and it lands as HIS summon.
    assert_eq!(
        counter(map.next_summon_guid(NPC_SOLDIER_FROZEN)),
        counter(soldier) + 1,
        "one alcove, one Soldier per tick"
    );
    let alcove = *alcoves.first().expect("seven alcoves");
    map.land_summon(soldier, alcove);
    assert!(
        map.is_wandering(soldier),
        "Kel'Thuzad's JustSummoned sets the Soldier milling about its alcove"
    );
}

/// A Guardian of Icecrown a window raises for him comes in fighting. upstream:
/// `boss_kelthuzadAI::JustSummoned` (`NPC_GUARDIAN` → `SetInCombatWithZone`).
#[tokio::test]
async fn a_guardian_of_icecrown_raised_for_kelthuzad_pulls_the_zone() {
    let mut map = naxx(&[]);
    let player = map.spawn_player();
    let kelthuzad = map.spawn_scripted(NPC_KELTHUZAD, Box::<KelthuzadAi>::default(), boss);
    let guardian = map.next_summon_guid(NPC_GUARDIAN);

    map.land_summon(guardian, kelthuzad);

    assert!(map.in_combat(guardian), "SetInCombatWithZone");
    assert!(map.ctx(guardian).threat_of(player) >= 0.0);
}

// ── NAXX-04: the alcove intro packs and their 5m10s despawn ─────────────────────────────────────

/// At channel ticks 4, 9 and 12 every alcove fills with 9 Soldiers, 3 Abominations and 1 Soul
/// Weaver; at 5m10s the ones nobody engaged are despawned. upstream: `boss_kelthuzadAI::SpellHit`
/// (`case 4/9/12` → `SummonIntroCreatures`, `case MAX_SUMMON_TICKS` → `DespawnIntroCreatures`).
#[tokio::test]
async fn kelthuzads_alcoves_fill_with_intro_packs_that_leave_at_five_minutes_ten() {
    let mut map = naxx(&[]);
    map.spawn_player();
    let kelthuzad = map.spawn_scripted(NPC_KELTHUZAD, Box::<KelthuzadAi>::default(), boss);
    for i in 0..7_u8 {
        map.spawn_creature(NPC_WORLD_TRIGGER, |creature| {
            creature.position.x = 30.0 * f32::from(i);
            creature.spawn_string_id = STRING_ID_KT_WORLD_TRIGGERS_ADDS;
        });
    }
    map.dispatch(kelthuzad, |script, ctx| {
        script.on_notify(ctx, ObjectGuid::EMPTY, EVENT_KELTHUZAD_CHANNEL);
    });
    let summoned_through = |map: &mut ScriptHarness, tick: u32| {
        let before = counter(map.next_summon_guid(NPC_SOLDIER_FROZEN));
        map.update(kelthuzad, 1_000);
        let after = counter(map.next_summon_guid(NPC_SOLDIER_FROZEN));
        (tick, after - before)
    };
    let first_soldier = map.next_summon_guid(NPC_SOLDIER_FROZEN);
    let mut raised = Vec::new();
    for tick in 1..=12 {
        raised.push(summoned_through(&mut map, tick));
    }

    let packs: Vec<(u32, u32)> = raised.into_iter().filter(|&(_, n)| n > 0).collect();
    assert_eq!(
        packs,
        vec![(4, 63), (9, 21), (12, 7)],
        "per alcove: 9 / 3 / 1"
    );

    // The first Soldier lands passive in its alcove, and is swept at 5m10s since nobody engaged it.
    map.land_summon(first_soldier, kelthuzad);
    for _ in 13..KT_AGGRO_TICK {
        map.update(kelthuzad, 1_000);
    }
    assert!(!map.despawn_queued(first_soldier), "5m09s: still waiting");
    map.update(kelthuzad, 1_000);
    assert!(
        map.despawn_queued(first_soldier),
        "5m10s: DespawnIntroCreatures"
    );
}

// ── NAXX-05: Summon Blizzard ────────────────────────────────────────────────────────────────────

/// The raider Summon Blizzard (28560) strikes calls the Blizzard (28561) down on Sapphiron's behalf,
/// so his AI sends it after a raider. upstream: `boss_sapphiron.cpp` `SummonBlizzard` +
/// `boss_sapphironAI::JustSummoned(NPC_BLIZZARD)`.
#[tokio::test]
async fn summon_blizzard_calls_the_blizzard_down_for_sapphiron() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells([
            spell(28_560, EFFECT_SCRIPT_EFFECT, TARGET_ENEMY),
            summon(SPELL_SUMMON_BLIZZARD, NPC_BLIZZARD),
        ])
        .with_spell_scripts([(28_560, Box::new(SummonBlizzard) as Box<dyn SpellScript>)]);
    let player = map.spawn_player();
    let sapphiron = map.spawn_scripted(NPC_SAPPHIRON, Box::<SapphironAi>::default(), boss);
    map.engage(sapphiron, player);
    let blizzard = map.next_summon_guid(NPC_BLIZZARD);

    map.ctx(sapphiron).cast_triggered(player, 28_560);

    assert_eq!(
        counter(map.next_summon_guid(NPC_BLIZZARD)),
        counter(blizzard) + 1,
        "the struck raider calls one Blizzard"
    );
    map.land_summon(blizzard, player);
    assert!(
        map.in_combat(blizzard),
        "Sapphiron's JustSummoned sends it after a raider"
    );
}

// ── NAXX-06: the air phase ──────────────────────────────────────────────────────────────────────

/// He lifts off on his 46 s timer, swaps to his air list on reaching the lift-off point, and the
/// air list's Icebolt drives the rest: the sixth starts a 7-second Frost Breath (its cast bar kept)
/// and empties his list; he touches down 10 s later and is back on the ground list 2 s after.
/// upstream: `boss_sapphiron.cpp` `ExecuteAction(SAPPHIRON_AIR_PHASE)` / `MovementInform` /
/// `IceBolt::OnEffectExecute` / `HandleLandingPhase` / `HandleGroundPhase`.
#[tokio::test]
async fn sapphirons_sixth_icebolt_starts_a_seven_second_breath_and_he_lands_twelve_seconds_on() {
    const CAST_TIME_7S: u32 = 32;
    let mut breath = marker(SPELL_FROST_BREATH, TARGET_CASTER);
    breath.casting_time_index = CAST_TIME_7S;
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spell_cast_time(CAST_TIME_7S, 7_000)
        .with_spells([
            breath,
            marker(SPELL_ICEBOLT, TARGET_ENEMY),
            marker(SPELL_FROST_BREATH_DUMMY, TARGET_CASTER),
            marker(SPELL_DRAGON_HOVER, TARGET_CASTER),
        ]);
    let player = map.spawn_player();
    let sapphiron = map.spawn_scripted(NPC_SAPPHIRON, Box::<SapphironAi>::default(), boss);
    map.engage(sapphiron, player);
    for _ in 0..(SAPPH_AIR_INTERVAL_MS / 500) {
        map.update(sapphiron, 500);
    }
    assert_eq!(map.spell_list(sapphiron), SPELLSET_SAPPH_GROUND, "en route");
    map.dispatch(sapphiron, |script, ctx| {
        script.on_movement_inform(ctx, POINT_MOTION_TYPE, SAPPH_LIFT_OFF_POINT);
    });
    assert_eq!(map.spell_list(sapphiron), SPELLSET_SAPPH_AIR, "airborne");
    let icebolt = |map: &mut ScriptHarness| {
        map.dispatch(sapphiron, |script, ctx| {
            script.on_notify(ctx, sapphiron, EVENT_SAPPH_ICEBOLT);
        });
    };

    for n in 1..=5 {
        icebolt(&mut map);
        assert_eq!(map.casting(sapphiron), None, "no breath on icebolt {n}");
    }
    assert_eq!(
        map.aura_casters(player, SPELL_ICEBOLT),
        vec![sapphiron],
        "the raider is encased"
    );
    icebolt(&mut map);

    assert_eq!(
        map.casting(sapphiron),
        Some(SPELL_FROST_BREATH),
        "the sixth icebolt starts the breath — on a 7 s cast bar, not instantly"
    );
    assert_eq!(map.spell_list(sapphiron), SPELLSET_SAPPH_NULL);
    // Half-second ticks, as the map drives him: the touch-down at 10 s arms the 2 s ground timer.
    for _ in 0..((SAPPH_LANDING_MS + SAPPH_GROUND_MS) / 500 - 1) {
        map.update(sapphiron, 500);
    }
    assert_eq!(map.spell_list(sapphiron), SPELLSET_SAPPH_NULL, "11.5 s on");
    map.update(sapphiron, 500);
    assert_eq!(
        map.spell_list(sapphiron),
        SPELLSET_SAPPH_GROUND,
        "landed and fighting on the ground 12 s after the breath began"
    );
}

/// The air-list Icebolt (28526) hands its turn to his AI. upstream: `IceBolt` is bound to 28526.
#[tokio::test]
async fn the_air_list_icebolt_drives_sapphirons_air_phase() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells([
            spell(SPELL_ICEBOLT_INIT, EFFECT_SCRIPT_EFFECT, TARGET_CASTER),
            marker(SPELL_ICEBOLT, TARGET_ENEMY),
        ])
        .with_spell_scripts([(
            SPELL_ICEBOLT_INIT,
            Box::new(IceBolt) as Box<dyn SpellScript>,
        )]);
    let player = map.spawn_player();
    let sapphiron = map.spawn_scripted(NPC_SAPPHIRON, Box::<SapphironAi>::default(), boss);
    map.engage(sapphiron, player);

    map.ctx(sapphiron)
        .cast_triggered(sapphiron, SPELL_ICEBOLT_INIT);

    assert_eq!(map.aura_casters(player, SPELL_ICEBOLT), vec![sapphiron]);
}

// ── NAXX-07: Teleport Trigger ───────────────────────────────────────────────────────────────────

/// Heigan's Teleport Trigger (29499) strikes at most three raiders, and each ports himself away
/// (29273). upstream: `boss_heigan.cpp` `TeleportTrigger` (`SetMaxAffectedTargets(3)` + the
/// self-cast teleport).
#[tokio::test]
async fn heigans_teleport_trigger_ports_three_raiders() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spell_radius(RADIUS_100, 100.0)
        .with_spells([
            area(29_499, EFFECT_SCRIPT_EFFECT, TARGET_ENEMY_AOE_AT_SRC),
            marker(SPELL_HEIGAN_TELEPORT_PLAYERS, TARGET_CASTER),
        ])
        .with_spell_scripts([(29_499, Box::new(TeleportTrigger) as Box<dyn SpellScript>)]);
    let raid: Vec<ObjectGuid> = (0..5).map(|_| map.spawn_player()).collect();
    let heigan = map.spawn_scripted(15_936, Box::<HeiganAi>::default(), boss);

    map.ctx(heigan).cast_triggered(heigan, 29_499);

    let ported: Vec<ObjectGuid> = raid
        .iter()
        .copied()
        .filter(|&player| map.aura_casters(player, SPELL_HEIGAN_TELEPORT_PLAYERS) == vec![player])
        .collect();
    assert_eq!(
        ported.len(),
        3,
        "three of the five raiders port: {ported:?}"
    );
}

// ── NAXX-08: Crypt Guards come in fighting ──────────────────────────────────────────────────────

/// A Crypt Guard Anub'Rekhan summons is put in combat with the zone. upstream: `boss_anubrekhan.cpp`
/// `JustSummoned` → `summoned->SetInCombatWithZone()`.
#[tokio::test]
async fn anubrekhans_crypt_guard_comes_in_fighting() {
    let mut map = naxx(&[]);
    map.spawn_player();
    let anub = map.spawn_scripted(NPC_ANUB_REKHAN, Box::<AnubrekhanAi>::default(), boss);
    let guard = map.next_summon_guid(16_573);

    map.land_summon(guard, anub);

    assert!(map.in_combat(guard), "SetInCombatWithZone");
}

// ── NAXX-09: Corpse Scarabs ─────────────────────────────────────────────────────────────────────

/// Anub'Rekhan's list casts Summon Corpse Scarabs (28961) on a dead Crypt Guard: the corpse raises
/// the scarabs for HIM (so they come in fighting) and fades two seconds later; a living guard is
/// spared. upstream: `boss_anubrekhan.cpp` `SummonCorpseScarabs` + `JustSummoned`.
#[tokio::test]
async fn a_dead_crypt_guard_raises_corpse_scarabs_for_anubrekhan() {
    const NPC_CRYPT_GUARD: u32 = 16_573;
    const NPC_CORPSE_SCARAB: u32 = 16_698;
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells_and_script_targets(
            [
                spell(28_961, EFFECT_DUMMY, TARGET_SCRIPT_NEAR_CASTER),
                summon(SPELL_SUMMON_CORPSE_SCARABS_10, NPC_CORPSE_SCARAB),
            ],
            [(28_961, SCRIPT_TARGET_DEAD, NPC_CRYPT_GUARD)],
        )
        .with_spell_scripts([(
            28_961,
            Box::new(SummonCorpseScarabs) as Box<dyn SpellScript>,
        )]);
    let player = map.spawn_player();
    let anub = map.spawn_scripted(NPC_ANUB_REKHAN, Box::<AnubrekhanAi>::default(), boss);
    let guard = place(&mut map, NPC_CRYPT_GUARD, 2.0, 0.0);
    let scarab = map.next_summon_guid(NPC_CORPSE_SCARAB);

    // A living guard is spared.
    map.ctx(anub).creature_cast_triggered(anub, guard, 28_961);
    assert_eq!(
        counter(map.next_summon_guid(NPC_CORPSE_SCARAB)),
        counter(scarab)
    );

    let health = map.ctx(player).unit_health(guard);
    map.ctx(player).deal_damage(guard, health);
    map.ctx(anub).creature_cast_triggered(anub, guard, 28_961);

    assert_eq!(
        counter(map.next_summon_guid(NPC_CORPSE_SCARAB)),
        counter(scarab) + 1,
        "the corpse raises the scarabs"
    );
    assert!(map.despawn_queued(guard), "ForcedDespawn(2000)");
    map.land_summon(scarab, guard);
    assert!(map.in_combat(scarab), "Anub'Rekhan's JustSummoned");
}

/// A raider who dies holding Anub'Rekhan's Aura (29104) raises five Corpse Scarabs; one who merely
/// loses it does not. upstream: `SpellAuras.cpp` `Aura::HandleAuraDummy` (`case 29104`,
/// `AURA_REMOVE_BY_DEATH`).
#[tokio::test]
async fn a_raider_dying_under_anubrekhans_aura_raises_corpse_scarabs() {
    const NPC_CORPSE_SCARAB: u32 = 16_698;
    let mut aura = marker(29_104, TARGET_ENEMY);
    aura.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
    // 29105 carries `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`: the dead raider's own triggered cast
    // passes `CheckCast`'s dead-caster arm.
    let mut scarabs = summon(SPELL_SUMMON_CORPSE_SCARABS_5, NPC_CORPSE_SCARAB);
    scarabs.attributes = 0x0080_0100;
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells([aura, scarabs])
        .with_spell_and_aura_scripts(
            [],
            [(29_104, Box::new(AnubRekhanAura) as Box<dyn AuraScript>)],
        );
    let player = map.spawn_player();
    let anub = map.spawn_scripted(NPC_ANUB_REKHAN, Box::<AnubrekhanAi>::default(), boss);
    let scarab = map.next_summon_guid(NPC_CORPSE_SCARAB);

    map.apply_aura(anub, player, 29_104);
    map.remove_aura(player, 29_104);
    assert_eq!(
        counter(map.next_summon_guid(NPC_CORPSE_SCARAB)),
        counter(scarab),
        "a plain removal raises nothing"
    );

    map.apply_aura(anub, player, 29_104);
    let health = map.ctx(anub).unit_health(player);
    map.ctx(anub).deal_damage(player, health);

    assert_eq!(
        counter(map.next_summon_guid(NPC_CORPSE_SCARAB)),
        counter(scarab) + 1,
        "his death raises the scarabs"
    );
    // The aura triggers the summon, so its caster is the summon's original caster: Anub'Rekhan's
    // `JustSummoned` sends the scarabs at the raid. upstream: `Unit::CastSpell` (:1484-1487,
    // `originalCaster = triggeredByAura->GetCasterGuid()`) → `Spell::EffectSummonWild`
    // (`m_originalCaster->AI()->JustSummoned`).
    map.spawn_player();
    map.land_summon(scarab, player);
    assert!(map.in_combat(scarab), "Anub'Rekhan hears them rise");
}

// ── NAXX-10: the Living Poison stream ───────────────────────────────────────────────────────────

/// One Living Poison: where it starts, where it walks to, and its forced despawn.
type Poison = ((f32, f32), (f32, f32, f32), u32);

/// Once the corridor's Naxxramas Trigger loads, every 5 s three Living Poisons are sent across
/// Patchwerk's corridor, each gone 15 s later. upstream: `instance_naxxramas::OnCreatureCreate`
/// (`NPC_NAXXRAMAS_TRIGGER` → `m_livingPoisonTimer = 5000`) + the `Update` branch.
#[test]
fn the_corridor_trigger_streams_living_poisons_across_patchwerks_corridor() {
    let mut naxx = InstanceNaxxramas::default();
    naxx.update(10_000);
    assert!(naxx.take_effects().is_empty(), "no trigger, no stream");

    naxx.on_creature_create(
        NPC_NAXXRAMAS_TRIGGER,
        ObjectGuid::EMPTY,
        Position {
            map: 533,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        },
    );
    naxx.update(4_999);
    assert!(naxx.take_effects().is_empty(), "4.999 s");
    naxx.update(1);

    let poisons: Vec<Poison> = naxx
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            MapEffect::SummonCreatureMovePoint {
                entry: NPC_LIVING_POISON,
                position,
                destination,
                despawn_ms,
            } => Some(((position.x, position.y), destination, despawn_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(
        poisons,
        vec![
            (
                (3128.692, -3119.211),
                (3128.709, -3157.404, 293.323_8),
                15_000
            ),
            (
                (3154.432, -3125.669),
                (3145.881, -3158.563, 293.321_6),
                15_000
            ),
            (
                (3175.614, -3134.716),
                (3157.736, -3164.859, 293.287_4),
                15_000
            ),
        ]
    );
    naxx.update(5_000);
    assert_eq!(naxx.take_effects().len(), 3, "for ever and ever");
}

// ── NAXX-11: Noth's balcony waves follow the balcony cycle ─────────────────────────────────────

/// On his FIRST balcony Noth sends two waves of four Plagued Champions, 30 s apart — no Guardians
/// and no Constructs, whatever the wave number. upstream: `boss_noth.cpp` `NOTH_SUMMON`'s
/// `switch (m_phaseSub)` (`PHASE_SKELETON_1` → `DoSummonPlaguedChampions(false)`, 30 s).
#[tokio::test]
async fn noths_first_balcony_sends_only_champions_every_thirty_seconds() {
    let champions: Vec<u32> = SPELL_CHAMP_SW
        .iter()
        .chain(&SPELL_CHAMP_NW)
        .chain(&SPELL_CHAMP_NE)
        .chain(&SPELL_CHAMP_WEST)
        .copied()
        .collect();
    let others: Vec<u32> = SPELL_GUARD_NENW
        .iter()
        .chain(&SPELL_GUARD_SW)
        .copied()
        .chain([SPELL_CONSTRUCT_NE, SPELL_CONSTRUCT_WEST])
        .collect();
    let all: Vec<u32> = champions.iter().chain(&others).copied().collect();
    let with_teleports: Vec<u32> = all
        .iter()
        .copied()
        .chain([SPELL_NOTH_TELEPORT, SPELL_NOTH_TELEPORT_RETURN])
        .collect();
    let mut map = naxx(&with_teleports);
    let player = map.spawn_player();
    let noth = map.spawn_scripted(15_954, Box::<NothAi>::default(), boss);
    map.engage(noth, player);
    let waves_cast = |map: &mut ScriptHarness, spells: &[u32]| {
        spells
            .iter()
            .filter(|&&spell| !map.aura_casters(noth, spell).is_empty())
            .count()
    };
    let clear = |map: &mut ScriptHarness| {
        for &spell in &all {
            map.remove_aura(noth, spell);
        }
    };
    // 90 s to the balcony, then 10 s to the first wave.
    for _ in 0..(NOTH_BALCONY_FIRST_MS / 500) {
        map.update(noth, 500);
    }
    clear(&mut map);
    map.update(noth, NOTH_BALCONY_FIRST_WAVE_MS);
    assert!(waves_cast(&mut map, &champions) > 0, "the first wave");
    assert_eq!(waves_cast(&mut map, &others), 0);
    clear(&mut map);

    map.update(noth, 29_999);
    assert_eq!(waves_cast(&mut map, &all), 0, "29.999 s later");
    map.update(noth, 1);

    assert!(
        waves_cast(&mut map, &champions) > 0,
        "the second wave, 30 s on"
    );
    assert_eq!(
        waves_cast(&mut map, &others),
        0,
        "still only Champions on the first balcony"
    );
}

/// Every Plagued Champion / Guardian / Construct wave spell, split into the three kinds.
fn noth_wave_spells() -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let champions = SPELL_CHAMP_SW
        .iter()
        .chain(&SPELL_CHAMP_NW)
        .chain(&SPELL_CHAMP_NE)
        .chain(&SPELL_CHAMP_WEST)
        .copied()
        .collect();
    let guardians = SPELL_GUARD_NENW
        .iter()
        .chain(&SPELL_GUARD_SW)
        .copied()
        .collect();
    (
        champions,
        guardians,
        vec![SPELL_CONSTRUCT_NE, SPELL_CONSTRUCT_WEST],
    )
}

/// Pulls Noth and ticks him in half-second steps until he has teleported to his `balcony`-th
/// balcony (his `SPELL_IMMUNE_ALL` marker landing on him), with every wave marker cleared.
fn noth_on_balcony(balcony: u32) -> (ScriptHarness, ObjectGuid, Vec<u32>) {
    let (champions, guardians, constructs) = noth_wave_spells();
    let all: Vec<u32> = champions
        .iter()
        .chain(&guardians)
        .chain(&constructs)
        .copied()
        .collect();
    let mut tracked = all.clone();
    tracked.extend([
        SPELL_IMMUNE_ALL,
        SPELL_NOTH_TELEPORT,
        SPELL_NOTH_TELEPORT_RETURN,
    ]);
    let mut map = naxx(&tracked);
    let player = map.spawn_player();
    let noth = map.spawn_scripted(15_954, Box::<NothAi>::default(), boss);
    map.engage(noth, player);
    let mut entered = 0;
    let mut was_up = false;
    for _ in 0..4_000 {
        map.update(noth, 500);
        let up = !map.aura_casters(noth, SPELL_IMMUNE_ALL).is_empty();
        if up && !was_up {
            entered += 1;
        }
        was_up = up;
        if entered == balcony {
            break;
        }
    }
    assert_eq!(entered, balcony, "Noth reached balcony {balcony}");
    for &spell in &all {
        map.remove_aura(noth, spell);
    }
    (map, noth, all)
}

/// How many of `spells` Noth has cast (their markers on him).
fn noth_cast(map: &mut ScriptHarness, noth: ObjectGuid, spells: &[u32]) -> usize {
    spells
        .iter()
        .filter(|&&spell| !map.aura_casters(noth, spell).is_empty())
        .count()
}

/// On his SECOND balcony Noth's waves add two Plagued Guardians to the four Champions, every 45 s
/// — still no Constructs. He gets there at all only because this port re-arms the balcony timer
/// (`UPSTREAM_BUGS.md` (Noth never returns to his balcony)).
/// upstream: `boss_noth.cpp` `NOTH_SUMMON` (`PHASE_SKELETON_2` → `DoSummonPlaguedChampions(false)`
/// + `DoSummonPlaguedGuardians()`, 45 s).
#[tokio::test]
async fn noths_second_balcony_adds_guardians_every_forty_five_seconds() {
    let (champions, guardians, constructs) = noth_wave_spells();
    let (mut map, noth, all) = noth_on_balcony(2);

    map.update(noth, NOTH_BALCONY_FIRST_WAVE_MS);
    assert_eq!(noth_cast(&mut map, noth, &champions), 4, "four Champions");
    assert_eq!(noth_cast(&mut map, noth, &guardians), 2, "two Guardians");
    assert_eq!(noth_cast(&mut map, noth, &constructs), 0, "no Constructs");
    for &spell in &all {
        map.remove_aura(noth, spell);
    }

    map.update(noth, 44_999);
    assert_eq!(noth_cast(&mut map, noth, &all), 0, "44.999 s later");
    map.update(noth, 1);
    assert_eq!(
        noth_cast(&mut map, noth, &guardians),
        2,
        "the next wave, 45 s on"
    );
}

/// On his THIRD balcony the West and NE Champions give way to two Plagued Constructs, with the
/// Guardians still coming, every 60 s.
/// upstream: `boss_noth.cpp` `NOTH_SUMMON` (`PHASE_SKELETON_3` → `DoSummonPlaguedChampions(true)`
/// + `DoSummonPlaguedGuardians()`, 60 s).
#[tokio::test]
async fn noths_third_balcony_brings_constructs_every_sixty_seconds() {
    let (champions, guardians, constructs) = noth_wave_spells();
    let (mut map, noth, all) = noth_on_balcony(3);

    map.update(noth, NOTH_BALCONY_FIRST_WAVE_MS);
    assert_eq!(noth_cast(&mut map, noth, &champions), 2, "two Champions");
    assert_eq!(noth_cast(&mut map, noth, &guardians), 2, "two Guardians");
    assert_eq!(noth_cast(&mut map, noth, &constructs), 2, "two Constructs");
    for &spell in &all {
        map.remove_aura(noth, spell);
    }

    map.update(noth, 59_999);
    assert_eq!(noth_cast(&mut map, noth, &all), 0, "59.999 s later");
    map.update(noth, 1);
    assert_eq!(
        noth_cast(&mut map, noth, &constructs),
        2,
        "the next wave, 60 s on"
    );
}

// ── NAXX-12: Gothik's side check ────────────────────────────────────────────────────────────────

/// A fresh Spectral add's side check (28749) engages it only when a living raider stands on the
/// spectral (left) side while the gate is shut; once the gate is open it pulls the zone regardless.
/// upstream: `boss_gothik.cpp` `CheckGothikSide`.
#[tokio::test]
async fn a_spectral_adds_side_check_engages_raiders_on_its_side() {
    let fixture = || {
        let mut map = ScriptHarness::new()
            .with_map_id(533, 1)
            .with_map_script(Box::<InstanceNaxxramas>::default())
            .with_spell_radius(RADIUS_100, 100.0)
            .with_spells([area(28_749, EFFECT_DUMMY, TARGET_ENEMY_AOE_AT_SRC)])
            .with_spell_scripts([(
                28_749,
                Box::new(CheckGothikSide::spectral()) as Box<dyn SpellScript>,
            )]);
        let add = map.spawn_creature(NPC_SPECT_TRAINEE, |creature| {
            boss(creature);
            creature.position.y = GOTHIK_GATE_Y + 5.0; // the spectral (left) side
        });
        (map, add)
    };
    let raider_at = |map: &mut ScriptHarness, y: f32| map.spawn_player_at(0.0, y, 0.0);

    // Gate shut, the only raider across it on the living side: the add holds.
    let (mut map, add) = fixture();
    map.ctx(add)
        .map_set_data(TYPE_GOTHIK, ENCOUNTER_IN_PROGRESS);
    raider_at(&mut map, GOTHIK_GATE_Y - 5.0);
    map.ctx(add).cast_triggered(add, 28_749);
    assert!(!map.in_combat(add), "nobody on its side");

    // Gate shut, a raider on its side: it charges.
    let (mut map, add) = fixture();
    map.ctx(add)
        .map_set_data(TYPE_GOTHIK, ENCOUNTER_IN_PROGRESS);
    raider_at(&mut map, GOTHIK_GATE_Y + 3.0);
    map.ctx(add).cast_triggered(add, 28_749);
    assert!(map.in_combat(add), "a raider on the spectral side");

    // Gate open: it pulls the zone even with the raider across the line.
    let (mut map, add) = fixture();
    map.ctx(add).map_set_data(TYPE_GOTHIK, ENCOUNTER_SPECIAL);
    raider_at(&mut map, GOTHIK_GATE_Y - 5.0);
    map.ctx(add).cast_triggered(add, 28_749);
    assert!(map.in_combat(add), "gate open: SetInCombatWithZone");
}

/// Gothik's Shadow Bolt (29317): as its effect-1 script effect executes he throws a second bolt at
/// a random raider half the time — through his global cooldown — and the second bolt, carrying
/// script value `1`, never throws a third.
/// upstream: `boss_gothik.cpp` `ShadowboltGothik::OnEffectExecute`
#[tokio::test]
async fn gothiks_shadow_bolt_throws_a_second_bolt_half_the_time_and_never_a_third() {
    const TRIALS: usize = 64;
    /// The bolt's own `SpellRange.dbc` row (30 yd). upstream: `spell_template.rangeIndex` 36.
    const RANGE_30: u32 = 36;
    let mut doubled = 0;
    for _ in 0..TRIALS {
        let mut bolt = spell(SPELL_GOTHIK_SHADOWBOLT, EFFECT_SCHOOL_DAMAGE, TARGET_ENEMY);
        bolt.effect = [EFFECT_SCHOOL_DAMAGE, EFFECT_SCRIPT_EFFECT, 0];
        bolt.implicit_target_a = [TARGET_ENEMY, TARGET_CASTER, 0];
        bolt.base_points = [9, 0, 0];
        bolt.speed = 35.0;
        bolt.spell_visual = 1;
        bolt.start_recovery_time = 1_500;
        bolt.range_index = RANGE_30;
        let mut map = ScriptHarness::new()
            .with_map_id(533, 1)
            .with_spell_range(RANGE_30, 0.0, 30.0)
            .with_spells([bolt])
            .with_spell_scripts([(
                SPELL_GOTHIK_SHADOWBOLT,
                Box::new(ShadowboltGothik) as Box<dyn SpellScript>,
            )]);
        let raider = map.spawn_player_at(10.0, 0.0, 0.0);
        let gothik = map.spawn_creature(16_060, boss);
        map.engage(gothik, raider);
        let _ = map.spell_go_targets(raider, SPELL_GOTHIK_SHADOWBOLT);

        map.ctx(gothik)
            .creature_cast(gothik, raider, SPELL_GOTHIK_SHADOWBOLT);
        // The first bolt's impacts, then the second's, then anything a second could have thrown.
        for _ in 0..3 {
            map.land_spells();
        }

        let bolts = map.spell_go_targets(raider, SPELL_GOTHIK_SHADOWBOLT);
        assert!(
            bolts.len() == 1 || bolts.len() == 2,
            "one bolt, or one more off it, never a third: {bolts:?}"
        );
        assert!(
            bolts
                .iter()
                .all(|&(caster, _, unit)| caster == gothik.raw() && unit == Some(raider.raw())),
            "every bolt is Gothik's, at the raider on his threat list: {bolts:?}"
        );
        if bolts.len() == 2 {
            doubled += 1;
        }
    }
    assert!(
        doubled > 0 && doubled < TRIALS,
        "the second bolt goes out half the time, not always or never: {doubled} of {TRIALS}"
    );
}

// ── NAXX-13: the tesla coils ────────────────────────────────────────────────────────────────────

/// A tesla coil's one-second tick (28098) chains Stalagg while he stays within 60 yd (the coil
/// turning immune to the raid); drag him further and the coil drops the chain and Shocks a unit off
/// its threat list. upstream: `boss_thaddius.cpp` `FeugenStalaggTeslaEffect`.
#[tokio::test]
async fn a_tesla_coil_chains_its_add_and_shocks_the_raid_once_it_is_dragged_away() {
    const NPC_TESLA_COIL: u32 = 16_218;
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spell_radius(RADIUS_100, 100.0)
        .with_spells_and_script_targets(
            [
                area(28_098, EFFECT_DUMMY, TARGET_SCRIPT_AOE_AT_SRC),
                // 28096 names its add through `spell_script_target` (mode 38), as the data does:
                // a coil may not attack Stalagg, so `CheckCast` refuses a `TARGET_UNIT_ENEMY` copy.
                marker(SPELL_STALAGG_CHAIN, TARGET_SCRIPT_NEAR_CASTER),
                marker(SPELL_TESLA_SHOCK, TARGET_ENEMY),
            ],
            [
                (28_098, SCRIPT_TARGET_CREATURE, NPC_STALAGG),
                (SPELL_STALAGG_CHAIN, SCRIPT_TARGET_CREATURE, NPC_STALAGG),
            ],
        )
        .with_spell_scripts([(
            28_098,
            Box::new(FeugenStalaggTeslaEffect::stalagg()) as Box<dyn SpellScript>,
        )]);
    let player = map.spawn_player();
    let coil = map.spawn_creature(NPC_TESLA_COIL, boss);
    let stalagg = map.spawn_creature(NPC_STALAGG, |creature| {
        boss(creature);
        creature.position.x = 40.0;
    });
    map.ctx(coil).add_threat(player, 10.0);

    map.ctx(coil).cast_triggered(coil, 28_098);
    assert_eq!(map.aura_casters(stalagg, SPELL_STALAGG_CHAIN), vec![coil]);
    assert!(
        map.creature(coil)
            .is_some_and(|c| c.unit_flags & UNIT_FLAG_IMMUNE_TO_PLAYER != 0),
        "chained: immune to the raid"
    );
    assert!(map.aura_casters(player, SPELL_TESLA_SHOCK).is_empty());

    // Dragged 70 yd off.
    map.ctx(stalagg)
        .teleport_creature(stalagg, 70.0, 0.0, 0.0, 0.0);
    map.ctx(coil).cast_triggered(coil, 28_098);

    assert!(
        map.aura_casters(stalagg, SPELL_STALAGG_CHAIN).is_empty(),
        "the chain drops"
    );
    assert!(
        map.creature(coil)
            .is_some_and(|c| c.unit_flags & UNIT_FLAG_IMMUNE_TO_PLAYER == 0),
        "attackable again"
    );
    assert_eq!(
        map.aura_casters(player, SPELL_TESLA_SHOCK),
        vec![coil],
        "the coil Shocks the raid"
    );
}

// ── NAXX-02 follow-ups: the list spells' own scripts ────────────────────────────────────────────

/// Gluth's list Decimate (28374) floors a struck raider at 5% of his maximum health; a creature
/// that is neither player-controlled nor a Zombie Chow is spared. upstream: `boss_gluth.cpp`
/// `Decimate::OnEffectExecute`.
#[tokio::test]
async fn decimate_floors_a_raider_at_five_percent() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells([
            spell(SPELL_DECIMATE, EFFECT_SCRIPT_EFFECT, TARGET_ENEMY),
            spell(SPELL_DECIMATE_DAMAGE, EFFECT_SCHOOL_DAMAGE, TARGET_ENEMY),
        ])
        .with_spell_scripts([(SPELL_DECIMATE, Box::new(Decimate) as Box<dyn SpellScript>)]);
    let player = map.spawn_player();
    let gluth = map.spawn_scripted(NPC_GLUTH_BOSS, Box::<GluthAi>::default(), boss);
    let bystander = map.spawn_creature(16_000, |creature| {
        creature.faction = 35;
        creature.health = 1_000;
        creature.max_health = 1_000;
    });
    let max = map.ctx(gluth).unit_max_health(player);

    map.ctx(gluth).cast_triggered(player, SPELL_DECIMATE);
    map.ctx(gluth).cast_triggered(bystander, SPELL_DECIMATE);

    // The blow is the health above the 5% floor; 28375 is physical, so the raider's armor still
    // takes its bite and what lands is truncated (`SpellNonMeleeDamage::damage` is a `uint32`).
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the 5% floor of a small test pool"
    )]
    let floor = {
        let blow = (max as f32 - max as f32 * 0.05) as u32;
        let armor = map.armor(player);
        max - world_core::combat::armor_reduced_damage(63, armor, blow as f32) as u32
    };
    assert_eq!(map.ctx(gluth).unit_health(player), floor);
    assert_eq!(map.ctx(gluth).unit_health(bystander), 1_000, "spared");
}

/// Decimate's event sends each live Zombie Chow marching onto Gluth. upstream:
/// `instance_naxxramas::DoHandleEvent(EVENT_ID_DECIMATE)` (`MovePoint` at Gluth).
#[tokio::test]
async fn decimates_event_marches_the_zombie_chow_onto_gluth() {
    let mut map = naxx(&[]);
    let gluth = map.spawn_scripted(NPC_GLUTH_BOSS, Box::<GluthAi>::default(), boss);
    let chow = place(&mut map, NPC_ZOMBIE_CHOW, 30.0, 0.0);

    map.dispatch(gluth, |script, ctx| {
        script.on_notify(ctx, gluth, EVENT_GLUTH_DECIMATE);
    });

    assert_eq!(
        map.motion_kind(chow),
        Some(world_core::motion::motion_master::GeneratorKind::Point)
    );
}

/// Stalagg's list Magnetic Pull A (28338) strikes Feugen, who pulls Stalagg's tank across to himself
/// (28337 at the CASTER's victim). upstream: `boss_thaddius.cpp` `MagneticPullThaddius`.
#[tokio::test]
async fn magnetic_pull_drags_the_casters_tank_to_the_struck_add() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells_and_script_targets(
            [
                // 28338 names Feugen through `spell_script_target` (mode 38), as the data does:
                // Stalagg may not attack him, so `CheckCast` refuses a `TARGET_UNIT_ENEMY` copy.
                spell(
                    SPELL_MAGNETIC_PULL_A,
                    EFFECT_SCRIPT_EFFECT,
                    TARGET_SCRIPT_NEAR_CASTER,
                ),
                marker(SPELL_MAGNETIC_PULL, TARGET_ENEMY),
            ],
            [(SPELL_MAGNETIC_PULL_A, SCRIPT_TARGET_CREATURE, NPC_FEUGEN)],
        )
        .with_spell_scripts([(
            SPELL_MAGNETIC_PULL_A,
            Box::new(MagneticPullThaddius) as Box<dyn SpellScript>,
        )]);
    let tank = map.spawn_player();
    let stalagg = map.spawn_creature(NPC_STALAGG, boss);
    let feugen = map.spawn_creature(NPC_FEUGEN, boss);
    map.engage(stalagg, tank);

    map.ctx(stalagg)
        .cast_triggered(feugen, SPELL_MAGNETIC_PULL_A);

    assert_eq!(map.aura_casters(tank, SPELL_MAGNETIC_PULL), vec![feugen]);
}

// ── NAXX-19: Mutating Injection's burst follows the removal mode ───────────────────────────────

/// Only an injection that RUNS OUT leaves an Embalming Cloud; every other removal — a dispel, the
/// holder's death, a cancel — is a Mutagen Explosion. A Poison Cloud follows either way.
/// upstream: `boss_grobbulus.cpp` `MutatingInjection::OnApply` (`AURA_REMOVE_BY_EXPIRE` → Embalming
/// Cloud, else → Mutagen Explosion; always Poison Cloud).
#[tokio::test]
async fn mutating_injection_bursts_into_an_explosion_unless_it_expired() {
    use world_core::scripts::AuraScript;
    let cases = [
        (AuraRemoveMode::Expire, SPELL_EMBALMING_CLOUD),
        (AuraRemoveMode::Dispel, SPELL_MUTAGEN_EXPLOSION),
        (AuraRemoveMode::Death, SPELL_MUTAGEN_EXPLOSION),
        (AuraRemoveMode::Cancel, SPELL_MUTAGEN_EXPLOSION),
        (AuraRemoveMode::Default, SPELL_MUTAGEN_EXPLOSION),
    ];
    for (mode, burst) in cases {
        // Arrange
        let mut map = naxx(&[
            SPELL_EMBALMING_CLOUD,
            SPELL_MUTAGEN_EXPLOSION,
            SPELL_GROBBULUS_POISON_CLOUD,
        ]);
        let raider = map.spawn_player();

        // Act
        MutatingInjection.on_remove(&mut map.ctx(raider), ObjectGuid::EMPTY, mode, 0);

        // Assert
        let other = if burst == SPELL_EMBALMING_CLOUD {
            SPELL_MUTAGEN_EXPLOSION
        } else {
            SPELL_EMBALMING_CLOUD
        };
        assert_eq!(map.aura_casters(raider, burst), vec![raider], "{mode:?}");
        assert!(map.aura_casters(raider, other).is_empty(), "{mode:?}");
        assert_eq!(
            map.aura_casters(raider, SPELL_GROBBULUS_POISON_CLOUD),
            vec![raider],
            "{mode:?}"
        );
    }
}

// ── NAXX-17: Heigan closes his entrance 15 s into the fight ────────────────────────────────────

/// The pull leaves Heigan's entrance open for 15 s so stragglers can still get in, and his floor
/// starts erupting 5 s in; a win reopens the entrance. upstream: `boss_heigan.cpp` `Aggro`
/// (`ResetTimer(HEIGAN_ERUPTIONS, 5s)` + `ResetTimer(HEIGAN_DOOR, 15s)` → `CloseEntrance`'s
/// `SetGoState(GO_STATE_READY)`) and `naxxramas.cpp` `SetData(TYPE_HEIGAN)` (only DONE / FAIL
/// touch the entrance: `SetGoState(GO_STATE_ACTIVE)`).
#[tokio::test]
async fn heigan_seals_his_entrance_fifteen_seconds_after_the_pull() {
    // Arrange — Noth is down, so the entrance stands open.
    let mut map =
        naxx(&[SPELL_PLAGUE_WAVE_SLOW]).with_map_script(Box::<InstanceNaxxramas>::default());
    let player = map.spawn_player();
    let door = map.spawn_gameobject(GO_PLAG_HEIG_ENTRY_DOOR, |object| {
        object.state = world_core::entities::GO_STATE_ACTIVE;
    });
    let trigger = map.spawn_creature(NPC_PLAGUE_WAVE, |_| {});
    let heigan = map.spawn_scripted(15_936, Box::<HeiganAi>::default(), boss);

    // Act — the pull, then just short of five seconds.
    map.engage(heigan, player);
    map.update(heigan, 4_500);

    // Assert
    assert_eq!(
        map.gameobject_state(door),
        Some(world_core::entities::GO_STATE_ACTIVE)
    );
    assert!(
        map.aura_casters(trigger, SPELL_PLAGUE_WAVE_SLOW).is_empty(),
        "no eruptions yet"
    );

    // Act / Assert — five seconds in the floor starts erupting.
    map.update(heigan, 500);
    assert_eq!(
        map.aura_casters(trigger, SPELL_PLAGUE_WAVE_SLOW),
        vec![trigger]
    );

    // Act / Assert — still open just short of fifteen seconds, sealed at fifteen.
    map.update(heigan, 9_500);
    assert_eq!(
        map.gameobject_state(door),
        Some(world_core::entities::GO_STATE_ACTIVE)
    );
    map.update(heigan, 500);
    assert_eq!(
        map.gameobject_state(door),
        Some(world_core::entities::GO_STATE_READY)
    );

    // Act / Assert — his death reopens it.
    map.kill(heigan, player);
    assert_eq!(
        map.gameobject_state(door),
        Some(world_core::entities::GO_STATE_ACTIVE)
    );
}

// ── NAXX-16: Noth teleports to and from his balcony ─────────────────────────────────────────────

/// A `TELEPORT_UNITS` self-cast to its `spell_target_position` row.
fn teleport(id: u32) -> SpellTemplate {
    /// `SPELL_EFFECT_TELEPORT_UNITS` / `TARGET_LOCATION_DATABASE`.
    const EFFECT_TELEPORT_UNITS: i32 = 5;
    const TARGET_LOCATION_DATABASE: u32 = 17;
    let mut spell = spell(id, EFFECT_TELEPORT_UNITS, TARGET_CASTER);
    spell.implicit_target_b = [TARGET_LOCATION_DATABASE, 0, 0];
    spell
}

/// At his balcony time Noth teleports up to the ledge and turns unselectable and immune to
/// players; when the balcony ends he teleports back down and is a target again.
/// upstream: `boss_noth.cpp` `NOTH_PHASE_BALCONY` (`SPELL_TELEPORT` 29216 + `SPELL_IMMUNE_ALL` +
/// `SetFlag(UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER)`) and `NOTH_PHASE_GROUND`
/// (`SPELL_TELEPORT_RETURN` 29231 + `RemoveFlag(...)`).
#[tokio::test]
async fn noth_teleports_up_to_his_balcony_and_back_down() {
    const BALCONY: (u32, f32, f32, f32, f32) = (533, 2_633.49, -3_529.56, 274.11, 0.0);
    const GROUND: (u32, f32, f32, f32, f32) = (533, 2_685.06, -3_502.37, 261.32, 0.0);
    const FLAGS: u32 = UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER;
    // Arrange
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spells([
            teleport(SPELL_NOTH_TELEPORT),
            teleport(SPELL_NOTH_TELEPORT_RETURN),
            marker(SPELL_IMMUNE_ALL, TARGET_CASTER),
        ])
        .with_spell_target_position(SPELL_NOTH_TELEPORT, BALCONY)
        .with_spell_target_position(SPELL_NOTH_TELEPORT_RETURN, GROUND);
    let player = map.spawn_player_at(2_684.0, -3_502.0, 261.3);
    let noth = map.spawn_scripted(15_954, Box::<NothAi>::default(), |creature| {
        boss(creature);
        creature.position.x = 2_684.8;
        creature.position.y = -3_502.5;
        creature.position.z = 261.3;
    });
    map.engage(noth, player);
    let at = |map: &mut ScriptHarness| {
        map.creature(noth).map(|c| {
            (
                c.position.x,
                c.position.y,
                c.position.z,
                c.unit_flags & FLAGS,
            )
        })
    };

    // Act — 90 s to the balcony.
    for _ in 0..(NOTH_BALCONY_FIRST_MS / 500) {
        map.update(noth, 500);
    }

    // Assert
    let (x, y, z, flags) = at(&mut map).expect("Noth stands");
    assert!(
        (x - BALCONY.1).abs() < 0.1 && (y - BALCONY.2).abs() < 0.1 && (z - BALCONY.3).abs() < 0.1,
        "on the balcony ledge, got ({x}, {y}, {z})"
    );
    assert_eq!(flags, FLAGS, "unselectable and immune to players up there");

    // Act — the 70 s first balcony runs out.
    for _ in 0..(70_000 / 500) {
        map.update(noth, 500);
    }

    // Assert
    let (x, y, z, flags) = at(&mut map).expect("Noth stands");
    assert!(
        (x - GROUND.1).abs() < 0.1 && (y - GROUND.2).abs() < 0.1 && (z - GROUND.3).abs() < 0.1,
        "back down in the room, got ({x}, {y}, {z})"
    );
    assert_eq!(flags, 0, "a target again");
}

// ── NAXX-18: the room leashes ───────────────────────────────────────────────────────────────────

/// Each boss's own leash check: Faerlina resets above z 266; Heigan 90 yd from his spawn or past
/// x 2825; the Four Horsemen past the entrance line; a Stoneskin Gargoyle beyond its hall corner.
/// upstream: `boss_faerlina.cpp` (`z > resetZ`), `boss_heigan.cpp` (`GetDistance2d(respawn) > 90 ||
/// x > resetX`), `boss_four_horsemen.cpp` (the three `resetCoords` quadrants) and `naxxramas.cpp`
/// `npc_stoneskin_gargoyleAI` (`x > 2963 && y > -3476 && z > 297.6`).
#[test]
fn naxxramas_bosses_carry_their_room_leashes() {
    use world_core::scripts::CreatureScript;
    let origin = (0.0, 0.0, 0.0);
    // Faerlina.
    assert_eq!(
        FaerlinaAi::default().leashing_check(origin, 3_353.0, -3_620.0, 266.0),
        Some(false)
    );
    assert_eq!(
        FaerlinaAi::default().leashing_check(origin, 3_353.0, -3_620.0, 266.1),
        Some(true)
    );
    // Heigan — spawned at (2793.86, -3707.38, 276.63).
    let heigan = HeiganAi::default();
    let spawn = (2_793.86, -3_707.38, 276.63);
    assert_eq!(
        heigan.leashing_check(spawn, 2_800.0, -3_700.0, 276.6),
        Some(false)
    );
    assert_eq!(
        heigan.leashing_check(spawn, 2_825.1, -3_700.0, 276.6),
        Some(true),
        "x line"
    );
    assert_eq!(
        heigan.leashing_check(spawn, 2_793.0, -3_798.0, 276.6),
        Some(true),
        "90 yd"
    );
    // The Horsemen.
    let horseman = HorsemanAi::new(Horseman::Blaumeux);
    assert_eq!(
        horseman.leashing_check(origin, 2_520.0, -2_950.0, 241.0),
        Some(false)
    );
    assert_eq!(
        horseman.leashing_check(origin, 2_578.0, -3_025.0, 241.0),
        Some(true)
    );
    assert_eq!(
        horseman.leashing_check(origin, 2_595.0, -3_007.0, 241.0),
        Some(true)
    );
    assert_eq!(
        horseman.leashing_check(origin, 2_580.0, -3_020.0, 241.0),
        Some(false)
    );
    // A Stoneskin Gargoyle.
    let gargoyle = StoneskinGargoyleAi::default();
    assert_eq!(
        gargoyle.leashing_check(origin, 2_964.0, -3_475.0, 298.0),
        Some(true)
    );
    assert_eq!(
        gargoyle.leashing_check(origin, 2_964.0, -3_475.0, 297.0),
        Some(false)
    );
    assert_eq!(
        gargoyle.leashing_check(origin, 2_962.0, -3_475.0, 298.0),
        Some(false)
    );
}

/// The engine honours a script's leash on a raid map, where the generic radius rule is off: a
/// Faerlina dragged up the ramp past z 266 evades.
/// upstream: `CombatManager::Update` (`m_leashingCheck(creature, x, y, z)` → `HandleExitCombat`).
#[tokio::test]
async fn faerlina_dragged_out_of_her_room_resets() {
    // Arrange — fighting a raider in her room.
    let mut map = naxx(&[]);
    let player = map.spawn_player_at(3_353.0, -3_620.0, 261.0);
    let faerlina = map.spawn_scripted(NPC_FAERLINA, Box::<FaerlinaAi>::default(), |creature| {
        boss(creature);
        creature.position.x = 3_353.0;
        creature.position.y = -3_621.0;
        creature.position.z = 261.0;
    });
    map.engage(faerlina, player);
    map.resolve_combat();
    assert!(map.in_combat(faerlina), "still in her room");

    // Act — kited up the ramp.
    if let Some(creature) = map.creature_mut(faerlina) {
        creature.position.z = 267.0;
    }
    map.resolve_combat();

    // Assert
    assert!(!map.in_combat(faerlina), "she resets above z 266");
}

/// Every Naxxramas boss that registers on-kill lines reacts to killing a player with one of them at
/// most once every ten seconds, never to killing a creature, and never once dead. Noth draws from
/// both his lines, where upstream registers the first one twice; see `UPSTREAM_BUGS.md` (Noth's
/// second slay line is never said).
/// upstream: `AddOnKillText` in `boss_patchwerk.cpp`, `boss_faerlina.cpp`, `boss_anubrekhan.cpp`,
/// `boss_noth.cpp`, `boss_razuvious.cpp`, `boss_thaddius.cpp`, `boss_four_horsemen.cpp`,
/// `boss_gothik.cpp`, `boss_kelthuzad.cpp`, `boss_heigan.cpp` → `CombatAI::KilledUnit`.
#[tokio::test]
async fn naxxramas_slay_lines_react_to_player_kills_once_per_ten_seconds() {
    assert_slay_reaction(
        "Patchwerk",
        16_028,
        &[SAY_SLAY],
        Box::<PatchwerkAi>::default(),
    );
    assert_slay_reaction(
        "Faerlina",
        NPC_FAERLINA,
        &[SAY_SLAY_1, SAY_SLAY_2],
        Box::<FaerlinaAi>::default(),
    );
    assert_slay_reaction(
        "Anub'Rekhan",
        NPC_ANUB_REKHAN,
        &[SAY_ANUB_SLAY],
        Box::<AnubrekhanAi>::default(),
    );
    assert_slay_reaction(
        "Noth",
        15_954,
        &[SAY_NOTH_SLAY_1, SAY_NOTH_SLAY_2],
        Box::<NothAi>::default(),
    );
    assert_slay_reaction(
        "Razuvious",
        16_061,
        &[SAY_RAZ_SLAY],
        Box::<RazuviousAi>::default(),
    );
    assert_slay_reaction(
        "Thaddius",
        NPC_THADDIUS,
        &[SAY_THADDIUS_SLAY],
        Box::<ThaddiusAi>::default(),
    );
    assert_slay_reaction(
        "Stalagg",
        NPC_STALAGG,
        &[SAY_STAL_SLAY],
        Box::new(ThaddiusAddAi::stalagg()),
    );
    assert_slay_reaction(
        "Feugen",
        NPC_FEUGEN,
        &[SAY_FEUG_SLAY],
        Box::new(ThaddiusAddAi::feugen()),
    );
    assert_slay_reaction(
        "Blaumeux",
        NPC_BLAUMEUX,
        &[13_012],
        Box::new(HorsemanAi::blaumeux()),
    );
    assert_slay_reaction(
        "Mograine",
        NPC_MOGRAINE,
        &[13_055, 13_056],
        Box::new(HorsemanAi::mograine()),
    );
    assert_slay_reaction(
        "Korth'azz",
        NPC_THANE,
        &[13_036],
        Box::new(HorsemanAi::korthazz()),
    );
    assert_slay_reaction(
        "Zeliek",
        NPC_ZELIEK,
        &[13_099],
        Box::new(HorsemanAi::zeliek()),
    );
    assert_slay_reaction(
        "Gothik",
        NPC_GOTHIK,
        &[SAY_GOTHIK_KILL],
        Box::<GothikAi>::default(),
    );
    assert_slay_reaction(
        "Kel'Thuzad",
        NPC_KELTHUZAD,
        &[13_021, 13_022],
        Box::<KelthuzadAi>::default(),
    );
    assert_slay_reaction(
        "Heigan",
        15_936,
        &[SAY_HEIGAN_SLAY],
        Box::<HeiganAi>::default(),
    );
}

/// One boss of [`naxxramas_slay_lines_react_to_player_kills_once_per_ten_seconds`]: `lines` are
/// its slay `broadcast_text` ids, loaded so a reaction is heard.
fn assert_slay_reaction(name: &str, entry: u32, lines: &[u32], script: Box<dyn CreatureScript>) {
    // Arrange
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_broadcast_texts(lines.iter().map(|&id| (id, "Slay line")));
    let player = map.spawn_player();
    let boss = map.spawn_scripted(entry, script, |_| {});
    let bystander = map.spawn_creature(NPC_ZOMBIE_CHOW, |_| {});

    // Act / Assert
    crate::base::combat_ai::assert_reacts_to_player_kills_once_per_ten_seconds(
        &mut map, boss, player, bystander, name,
    );
}

/// Noth's on-kill pool holds both of his slay lines, not the first one twice.
/// upstream: `boss_noth.cpp` `AddOnKillText(SAY_SLAY1, SAY_SLAY1)` (fixed here; see
/// `UPSTREAM_BUGS.md`, Noth's second slay line is never said).
#[test]
fn noth_slay_pool_holds_both_lines() {
    assert_eq!(
        NOTH_ON_KILL,
        [
            KillReaction::Text(SAY_NOTH_SLAY_1),
            KillReaction::Text(SAY_NOTH_SLAY_2),
        ]
    );
}

// ── Triggered self-casts: `CastSpell(this, …)` names the caster, `CastSpell(nullptr, …)` nothing ──

/// What a triggered cast's `SpellCastTargets` named, read off two probes of the same spell id:
/// `(exclude_caster, named_unit)` — whether an exclude-caster self aura landed (it lands only for a
/// cast that names no unit, upstream's selfTargeting cast; one naming its own caster is refused),
/// and whether a `TARGET_UNIT` aura landed (it needs a named unit; a cast naming none is
/// `BAD_TARGETS`).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1494-1495) →
/// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4802-4815 selfTargeting, :4902-4908 the
/// exclude-caster arm, :5046-5094 the check-targets loop)
type Marking = (bool, bool);
/// `CastSpell(nullptr, …)` / `DoCastSpellIfCan(nullptr, …)`.
const NAMES_NOTHING: Marking = (true, false);
/// `CastSpell(this, …)` / `DoCastSpellIfCan(m_creature, …)`.
const NAMES_ITSELF: Marking = (false, true);

/// The two probes for `id`: an exclude-caster self aura, then a `TARGET_UNIT` aura.
fn probes(id: u32) -> [SpellTemplate; 2] {
    let mut excluding = marker(id, TARGET_CASTER);
    excluding.attributes_ex |= world_core::spells::SPELL_ATTR_EX_EXCLUDE_CASTER;
    [excluding, marker(id, world_core::spells::TARGET_UNIT)]
}

/// Runs `scenario` once per probe of `spells` (each loaded as that probe) and reads whether any of
/// them landed on the unit the scenario returns.
fn marking(
    spells: &[u32],
    scenario: impl Fn(ScriptHarness) -> (ScriptHarness, ObjectGuid),
) -> Marking {
    let landed = |probe: usize| {
        let templates = spells
            .iter()
            .filter_map(|&id| probes(id).into_iter().nth(probe));
        let (mut map, holder) = scenario(
            ScriptHarness::new()
                .with_map_id(533, 1)
                .with_spells(templates),
        );
        spells
            .iter()
            .any(|&id| !map.aura_casters(holder, id).is_empty())
    };
    (landed(0), landed(1))
}

/// Anub'Rekhan's Reset Double Attack names nothing; his aggro aura names himself.
/// upstream: `boss_anubrekhan.cpp` `Reset` (`DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, …)`) /
/// `Aggro` (`DoCastSpellIfCan(m_creature, SPELL_ANUB_AURA, …)`)
#[tokio::test]
async fn anubrekhan_names_nothing_for_double_attack_and_himself_for_his_aura() {
    let reset = marking(&[SPELL_DOUBLE_ATTACK], |mut map| {
        let anub = map.spawn_scripted(15_956, Box::<AnubrekhanAi>::default(), boss);
        (map, anub)
    });
    assert_eq!(reset, NAMES_NOTHING, "Double Attack");
    let aggro = marking(&[SPELL_ANUB_AURA], |mut map| {
        let player = map.spawn_player();
        let anub = map.spawn_scripted(15_956, Box::<AnubrekhanAi>::default(), boss);
        map.engage(anub, player);
        (map, anub)
    });
    assert_eq!(aggro, NAMES_ITSELF, "Anub'Rekhan's Aura");
}

/// Faerlina's Widow's Embrace starts its cooldown handler naming nothing.
/// upstream: `boss_faerlina.cpp` `WidowEmbrace::OnApply` (`target->CastSpell(nullptr,
/// SPELL_WIDOWS_EMBRACE_CD, …)`)
#[tokio::test]
async fn widows_embrace_starts_its_cooldown_naming_nothing() {
    let cooldown = marking(&[SPELL_WIDOWS_EMBRACE_CD], |mut map| {
        let faerlina = map.spawn_creature(NPC_FAERLINA, boss);
        WidowEmbrace.on_apply(&mut map.ctx(faerlina), faerlina, 0);
        (map, faerlina)
    });
    assert_eq!(cooldown, NAMES_NOTHING);
}

/// Each burst Mutating Injection leaves is triggered BY the injection: the holder it builds records
/// the injection as what triggered it. upstream: `boss_grobbulus.cpp` `MutatingInjection::OnApply`
/// (`target->CastSpell(target, …, TRIGGERED_OLD_TRIGGERED, nullptr, aura)`) →
/// classic/src/game/Entities/Unit.cpp `Unit::CastSpell` (:1484-1490, `triggeredBy =
/// triggeredByAura->GetSpellProto()`) → `SpellAuraHolder::m_triggeredBy`.
#[tokio::test]
async fn mutating_injections_bursts_are_triggered_by_the_injection() {
    const SPELL_MUTATING_INJECTION: u32 = 28_169;
    for (mode, burst) in [
        (AuraRemoveMode::Expire, SPELL_EMBALMING_CLOUD),
        (AuraRemoveMode::Dispel, SPELL_MUTAGEN_EXPLOSION),
    ] {
        let mut map = naxx(&[
            SPELL_EMBALMING_CLOUD,
            SPELL_MUTAGEN_EXPLOSION,
            SPELL_GROBBULUS_POISON_CLOUD,
        ]);
        let raider = map.spawn_player();
        // Grobbulus (15931).
        let grobbulus = map.spawn_creature(15_931, boss);

        MutatingInjection.on_remove(&mut map.ctx(raider), grobbulus, mode, 0);

        for spell in [burst, SPELL_GROBBULUS_POISON_CLOUD] {
            assert_eq!(
                map.aura_triggered_by(raider, spell),
                vec![Some(SPELL_MUTATING_INJECTION)],
                "{mode:?} {spell}"
            );
        }
    }
}

/// Mutating Injection's expiry leaves its Embalming Cloud from a cast naming the injected raider.
/// upstream: `boss_grobbulus.cpp` `MutatingInjection::OnApply` (`target->CastSpell(target,
/// SPELL_EMBALMING_CLOUD, …)`)
#[tokio::test]
async fn mutating_injection_names_the_injected_raider() {
    let cloud = marking(&[SPELL_EMBALMING_CLOUD], |mut map| {
        let player = map.spawn_player();
        MutatingInjection.on_remove(&mut map.ctx(player), player, AuraRemoveMode::Expire, 0);
        (map, player)
    });
    assert_eq!(cloud, NAMES_ITSELF);
}

/// Maexxna's Reset Double Attack names nothing; a Web Wrap's self-stun names itself.
/// upstream: `boss_maexxna.cpp` `boss_maexxnaAI::Reset` (`DoCastSpellIfCan(nullptr,
/// SPELL_DOUBLE_ATTACK, …)`) / `npc_web_wrapAI::Reset` (`DoCastSpellIfCan(m_creature,
/// SPELL_SELF_STUN, CAST_TRIGGERED)`)
#[tokio::test]
async fn maexxna_names_nothing_and_her_web_wrap_names_itself() {
    let double_attack = marking(&[SPELL_MAEXXNA_DOUBLE_ATTACK], |mut map| {
        let maexxna = map.spawn_scripted(15_952, Box::new(MaexxnaAi), boss);
        (map, maexxna)
    });
    assert_eq!(double_attack, NAMES_NOTHING, "Double Attack");
    let stun = marking(&[SPELL_WEB_WRAP_SELF_STUN], |mut map| {
        let wrap = map.spawn_scripted(16_486, Box::<WebWrapAi>::default(), |_| {});
        (map, wrap)
    });
    assert_eq!(stun, NAMES_ITSELF, "Web Wrap self-stun");
}

/// Gluth's Reset Double Attack names nothing.
/// upstream: `boss_gluth.cpp` `Reset` (`DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, …)`)
#[tokio::test]
async fn gluth_names_nothing_for_double_attack() {
    let double_attack = marking(&[SPELL_GLUTH_DOUBLE_ATTACK], |mut map| {
        let gluth = map.spawn_scripted(15_932, Box::<GluthAi>::default(), boss);
        (map, gluth)
    });
    assert_eq!(double_attack, NAMES_NOTHING);
}

/// Sapphiron's Frost Aura names nothing; the Icebolt tick's immunity and a struck raider's Blizzard
/// name the raider.
/// upstream: `boss_sapphiron.cpp` `Aggro` (`DoCastSpellIfCan(nullptr, SPELL_FROST_AURA, …)`) /
/// `PeriodicIceBolt` (`target->CastSpell(target, SPELL_ICEBOLT_IMMUNITY, …)`) / `SummonBlizzard`
/// (`unitTarget->CastSpell(unitTarget, SPELL_SUMMON_BLIZZARD, …, originalCaster)`)
#[tokio::test]
async fn sapphiron_names_nothing_for_his_aura_and_the_raider_for_ice_and_blizzard() {
    let aura = marking(&[SPELL_FROST_AURA], |mut map| {
        let player = map.spawn_player();
        let sapphiron = map.spawn_scripted(NPC_SAPPHIRON, Box::<SapphironAi>::default(), boss);
        map.engage(sapphiron, player);
        (map, sapphiron)
    });
    assert_eq!(aura, NAMES_NOTHING, "Frost Aura");
    let immunity = marking(&[SPELL_ICEBOLT_IMMUNITY], |mut map| {
        let player = map.spawn_player();
        PeriodicIceBolt.on_periodic_trigger(&mut map.ctx(player), player);
        (map, player)
    });
    assert_eq!(immunity, NAMES_ITSELF, "Icebolt immunity");
    let blizzard = marking(&[SPELL_SUMMON_BLIZZARD], |mut map| {
        let player = map.spawn_player();
        let sapphiron = map.spawn_scripted(NPC_SAPPHIRON, Box::<SapphironAi>::default(), boss);
        SummonBlizzard.on_effect(&mut map.ctx(player), sapphiron);
        (map, player)
    });
    assert_eq!(blizzard, NAMES_ITSELF, "Summon Blizzard");
}

/// Polarity Shift hands a raider a charge from a cast naming the raider; the charge's pulse names
/// nothing, so its exclude-caster damage (28062 / 28085 carry `SPELL_ATTR_EX_EXCLUDE_CASTER`) is not
/// refused at its own holder, as upstream's holder-naming periodic trigger is.
/// upstream: `boss_thaddius.cpp` `PolarityShift` (`unitTarget->CastSpell(unitTarget, …)`) and the
/// charge aura's periodic trigger (`Aura::CastTriggeredSpell` → `setUnitTarget(holder)`) — fixed
/// here, `UPSTREAM_BUGS.md` (Thaddius's polarity charges never pulse their damage).
#[tokio::test]
async fn polarity_shift_names_the_raider_and_the_charge_pulse_names_nothing() {
    let charge = marking(
        &[SPELL_POSITIVE_CHARGE, SPELL_NEGATIVE_CHARGE],
        |mut map| {
            let player = map.spawn_player();
            PolarityShift.on_effect(&mut map.ctx(player), player);
            (map, player)
        },
    );
    assert_eq!(charge, NAMES_ITSELF, "the charge");
    let pulse = marking(&[SPELL_POSITIVE_CHARGE_DAMAGE], |mut map| {
        let player = map.spawn_player();
        ThaddiusCharge::positive().on_periodic_trigger(&mut map.ctx(player), player);
        (map, player)
    });
    assert_eq!(pulse, NAMES_NOTHING, "the charge's damage pulse");
}

/// One Polarity Shift hands the first two raiders it strikes OPPOSITE charges — the first a random
/// one, the second the other — however the first roll falls.
/// upstream: `boss_thaddius.cpp` `PolarityShift::OnEffectExecute` (`case 0` → random and
/// `SetScriptValue(charge)`; `case SPELL_POSITIVE_CHARGE` / `SPELL_NEGATIVE_CHARGE` → the other
/// and `SetScriptValue(1)`)
#[tokio::test]
async fn polarity_shift_charges_its_first_two_raiders_oppositely() {
    let mut map = ScriptHarness::new()
        .with_map_id(533, 1)
        .with_spell_radius(RADIUS_100, 100.0)
        .with_spells([
            area(28_089, EFFECT_DUMMY, TARGET_ENEMY_AOE_AT_SRC),
            marker(SPELL_POSITIVE_CHARGE, TARGET_CASTER),
            marker(SPELL_NEGATIVE_CHARGE, TARGET_CASTER),
        ])
        .with_spell_scripts([(28_089, Box::new(PolarityShift) as Box<dyn SpellScript>)]);
    let raid = [map.spawn_player(), map.spawn_player()];
    // Thaddius (15928).
    let thaddius = map.spawn_creature(15_928, boss);
    // A random first charge passes by chance half the time: shift often enough that a per-raider
    // roll could not pass every time. Each shift strips the previous charges first.
    for shift in 0..24 {
        map.ctx(thaddius).cast_triggered_untargeted(28_089);
        let charged = |map: &mut ScriptHarness, charge: u32| {
            raid.iter()
                .filter(|&&raider| !map.aura_casters(raider, charge).is_empty())
                .count()
        };
        assert_eq!(
            (
                charged(&mut map, SPELL_POSITIVE_CHARGE),
                charged(&mut map, SPELL_NEGATIVE_CHARGE)
            ),
            (1, 1),
            "shift {shift}: one raider of each charge"
        );
    }
}

/// An alcove trigger struck by Kel'Thuzad's periodic raises his add naming nothing.
/// upstream: `boss_kelthuzad.cpp` `TriggerKTAdd` (`unitTarget->CastSpell(nullptr, summonId, …,
/// originalCaster)`)
#[tokio::test]
async fn kelthuzads_alcove_trigger_raises_his_add_naming_nothing() {
    let summon = marking(&[SPELL_KT_SUMMON_TYPE_A], |mut map| {
        let kelthuzad = map.spawn_scripted(NPC_KELTHUZAD, Box::<KelthuzadAi>::default(), boss);
        let trigger = map.spawn_creature(NPC_WORLD_TRIGGER, |_| {});
        TriggerKtAdd::soldier().on_effect(&mut map.ctx(trigger), kelthuzad);
        (map, trigger)
    });
    assert_eq!(summon, NAMES_NOTHING);
}

/// A Living Poison bursts from a cast naming itself.
/// upstream: `naxxramas.cpp` `npc_living_poisonAI::MoveInLineOfSight` (`DoCastSpellIfCan(m_creature,
/// SPELL_EXPLODE, CAST_TRIGGERED)`)
#[tokio::test]
async fn a_living_poison_bursts_naming_itself() {
    let explode = marking(&[SPELL_LIVING_POISON_EXPLODE], |mut map| {
        let player = map.spawn_player();
        let poison = map.spawn_creature(NPC_LIVING_POISON, |creature| {
            creature.position.x = LIVING_POISON_RANGE / 2.0;
        });
        LivingPoisonAi.move_in_line_of_sight(&mut map.ctx(poison), player);
        (map, poison)
    });
    assert_eq!(explode, NAMES_ITSELF);
}

// ── Trigger flags: the untriggered and aura-gated casts ─────────────────────────────────────────

/// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off unannounced.
const SMSG_SPELL_START: u16 = 0x0131;
/// `SMSG_SPELL_GO`: any cast of a spell with a visual that goes off.
const SMSG_SPELL_GO: u16 = 0x0132;

/// Whether `observer` saw a cast start since the last read (draining its queue).
fn saw_cast_start(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
    map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
}

/// The Reset/Aggro self-buffs upstream casts `CAST_AURA_NOT_PRESENT` go out only while the boss
/// lacks the aura: one another unit already put on him is left alone, not joined by his own.
/// upstream: `boss_anubrekhan.cpp` / `boss_maexxna.cpp` / `boss_gluth.cpp` / `boss_sapphiron.cpp`
/// `Reset` (`DoCastSpellIfCan(nullptr, SPELL_DOUBLE_ATTACK, CAST_TRIGGERED |
/// CAST_AURA_NOT_PRESENT)`), `boss_sapphiron.cpp` `Aggro` (`SPELL_FROST_AURA`, the same flags),
/// `boss_thaddius.cpp` `Reset` (`SPELL_THADIUS_SPAWN`, the same flags), `boss_kelthuzad.cpp`
/// `npc_icecrown_guardianAI::Reset` (`SPELL_GUARDIAN_PASSIVE`, `CAST_AURA_NOT_PRESENT`),
/// `boss_anubrekhan.cpp` `Aggro` (`DoCastSpellIfCan(m_creature, SPELL_ANUB_AURA, CAST_TRIGGERED |
/// CAST_AURA_NOT_PRESENT)`), `naxxramas.cpp` `npc_stoneskin_gargoyleAI::Reset` / `TryStoneForm`
/// (`SPELL_STEALTH_DETECTION`, `SPELL_STONEFORM`, the same flags)
#[tokio::test]
async fn naxxramas_reset_buffs_are_cast_only_while_absent() {
    type Cast = fn(&mut ScriptCtx<'_>);
    let cases: [(&str, u32, Cast); 10] = [
        ("Anub'Rekhan Double Attack", SPELL_DOUBLE_ATTACK, |ctx| {
            AnubrekhanAi::default().reset(ctx);
        }),
        ("Anub'Rekhan's Aura", SPELL_ANUB_AURA, |ctx| {
            let me = ctx.me();
            AnubrekhanAi::default().aggro(ctx, me);
        }),
        ("Gargoyle stoneform", SPELL_GARGOYLE_STONEFORM, |ctx| {
            StoneskinGargoyleAi::default().reset(ctx);
        }),
        (
            "Gargoyle stealth detection",
            SPELL_GARGOYLE_STEALTH_DETECTION,
            |ctx| {
                StoneskinGargoyleAi::default().reset(ctx);
            },
        ),
        (
            "Maexxna Double Attack",
            SPELL_MAEXXNA_DOUBLE_ATTACK,
            |ctx| {
                MaexxnaAi.reset(ctx);
            },
        ),
        ("Gluth Double Attack", SPELL_GLUTH_DOUBLE_ATTACK, |ctx| {
            GluthAi::default().reset(ctx);
        }),
        (
            "Sapphiron Double Attack",
            SPELL_SAPPH_DOUBLE_ATTACK,
            |ctx| {
                SapphironAi::default().reset(ctx);
            },
        ),
        ("Sapphiron Frost Aura", SPELL_FROST_AURA, |ctx| {
            let me = ctx.me();
            SapphironAi::default().aggro(ctx, me);
        }),
        ("Thaddius spawn stun", SPELL_THADDIUS_SPAWN, |ctx| {
            ThaddiusAi::go_dormant(ctx);
        }),
        (
            "Guardian of Icecrown passive",
            SPELL_GUARDIAN_PASSIVE,
            |ctx| {
                IcecrownGuardianAi::default().reset(ctx);
            },
        ),
    ];
    for (name, spell, cast) in cases {
        // A visual, so a cast that goes out is seen (`SMSG_SPELL_GO`).
        let mut visible = marker(spell, TARGET_CASTER);
        visible.spell_visual = 1;
        let mut map = naxx(&[]).with_spells([visible]);
        let player = map.spawn_player();
        let unit = map.spawn_creature(NPC_WORLD_TRIGGER, boss);
        map.apply_aura(unit, unit, spell);
        assert_eq!(map.aura_casters(unit, spell), vec![unit], "{name}: set up");
        let _ = map.sent_opcodes(player);

        cast(&mut map.ctx(unit));

        assert!(
            !map.sent_opcodes(player)
                .into_iter()
                .any(|op| op == SMSG_SPELL_START || op == SMSG_SPELL_GO),
            "{name}: the aura already up keeps the cast from going out"
        );
    }
}

/// The casts upstream makes untriggered are announced with `SMSG_SPELL_START`, which a triggered
/// cast never sends.
/// upstream: `boss_patchwerk.cpp` `HatefulStrikePrimer::OnEffectExecute` (`CastSpell(unitTarget,
/// SPELL_HATEFULSTRIKE, TRIGGERED_NONE)`), `boss_noth.cpp` `SpellHit` (`DoCastSpellIfCan(nullptr,
/// SPELL_CRIPPLE)`), `boss_four_horsemen.cpp` `*_SHIELD_WALL_*` (`DoCastSpellIfCan(nullptr,
/// SPELL_SHIELDWALL)`), `boss_kelthuzad.cpp` `npc_icecrown_guardianAI::Reset` (`SPELL_GUARDIAN_PASSIVE`,
/// `CAST_AURA_NOT_PRESENT` only), `boss_heigan.cpp` `HandlePlatformPhase` / `HandleChanneling`
/// (`DoCastSpellIfCan(nullptr, SPELL_TELEPORT_SELF)`, `(nullptr, SPELL_PLAGUE_CLOUD)`)
#[tokio::test]
async fn naxxramas_untriggered_casts_are_announced() {
    // Hateful Strike, at the raider the primer picks.
    let mut map = naxx(&[]).with_spells([spell(
        SPELL_HATEFULSTRIKE,
        2, /* SCHOOL_DAMAGE */
        TARGET_ENEMY,
    )]);
    let player = map.spawn_player();
    let patchwerk = map.spawn_scripted(16_028, Box::<PatchwerkAi>::default(), boss);
    map.engage(patchwerk, player);
    let _ = map.sent_opcodes(player);
    HatefulStrikePrimer.on_effect(&mut map.ctx(patchwerk), patchwerk);
    assert!(saw_cast_start(&mut map, player), "Hateful Strike");

    // Noth's Cripple, as a blink lands him.
    let mut map = naxx(&[SPELL_CRIPPLE]);
    let player = map.spawn_player();
    let noth = map.spawn_scripted(15_954, Box::<NothAi>::default(), boss);
    map.engage(noth, player);
    let _ = map.sent_opcodes(player);
    NothAi::default().spell_hit(&mut map.ctx(noth), noth, SPELL_NOTH_BLINKS[0]);
    assert!(saw_cast_start(&mut map, player), "Cripple");

    // A Horseman's Shield Wall at half health.
    let mut map = naxx(&[SPELL_HORSEMEN_SHIELDWALL]);
    let player = map.spawn_player();
    let horseman = map.spawn_creature(16_064, |creature| {
        boss(creature);
        creature.max_health = 1_000;
        creature.health = 400;
    });
    map.engage(horseman, player);
    let _ = map.sent_opcodes(player);
    HorsemanAi::blaumeux().update(&mut map.ctx(horseman), 100);
    assert!(saw_cast_start(&mut map, player), "Shield Wall");

    // The Guardian of Icecrown's passive.
    let mut map = naxx(&[SPELL_GUARDIAN_PASSIVE]);
    let player = map.spawn_player();
    let guardian = map.spawn_creature(NPC_GUARDIAN, boss);
    let _ = map.sent_opcodes(player);
    IcecrownGuardianAi::default().reset(&mut map.ctx(guardian));
    assert!(saw_cast_start(&mut map, player), "Guardian passive");

    // Heigan's Teleport Self and Plague Cloud as the dance moves to the platform.
    for spell in [SPELL_HEIGAN_TELEPORT_SELF, SPELL_PLAGUE_CLOUD] {
        let mut map = naxx(&[SPELL_HEIGAN_TELEPORT_SELF, SPELL_PLAGUE_CLOUD]);
        let player = map.spawn_player();
        let heigan = map.spawn_creature(15_936, boss);
        map.engage(heigan, player);
        let _ = map.sent_opcodes(player);
        let mut ai = HeiganAi::default();
        ai.switch_phase(&mut map.ctx(heigan));
        // The channel follows the teleport by 100 ms. upstream: `ResetTimer(HEIGAN_CHANNELING,
        // 100u)`.
        ai.update(&mut map.ctx(heigan), 100);
        assert!(
            map.aura_casters(heigan, spell) == vec![heigan],
            "{spell} goes off"
        );
        assert!(saw_cast_start(&mut map, player), "{spell} is announced");
    }
}

/// A Horseman's Shield Wall refused because he is mid-cast stays armed and goes out once he is
/// free: upstream only disables the action on `CAST_OK`.
/// upstream: `boss_four_horsemen.cpp` `BLAUMEUX_SHIELD_WALL_50` (`if (DoCastSpellIfCan(nullptr,
/// SPELL_SHIELDWALL) == CAST_OK) DisableCombatAction(action)`)
#[tokio::test]
async fn a_horsemans_shield_wall_waits_out_his_cast() {
    let mut map = naxx(&[SPELL_HORSEMEN_SHIELDWALL]);
    let player = map.spawn_player();
    let horseman = map.spawn_creature(16_064, |creature| {
        boss(creature);
        creature.max_health = 1_000;
        creature.health = 400;
    });
    map.engage(horseman, player);
    let mut ai = HorsemanAi::blaumeux();
    map.begin_casting(horseman, 1, player, 10_000);

    ai.update(&mut map.ctx(horseman), 100);
    assert!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL)
            .is_empty(),
        "refused while he casts"
    );

    map.ctx(horseman).interrupt_non_melee_spells();
    ai.update(&mut map.ctx(horseman), 100);
    assert_eq!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL),
        vec![horseman],
        "the 50% Shield Wall is still owed"
    );
}

/// A Horseman's two Shield Walls wait for 50% and 20% health — none at the pull. Upstream's
/// timerless `*_SHIELD_WALL_50` / `_20` actions carry no health check and both fire as the fight
/// opens; fixed here — see `UPSTREAM_BUGS.md` (The Four Horsemen raise both Shield Walls at the
/// pull).
/// upstream: `boss_four_horsemen.cpp` `AddTimerlessCombatAction(BLAUMEUX_SHIELD_WALL_50, true)`
#[tokio::test]
async fn a_horsemans_shield_walls_wait_for_half_and_a_fifth_health() {
    // Arrange — the pull, at full health.
    let mut map = naxx(&[SPELL_HORSEMEN_SHIELDWALL]);
    let player = map.spawn_player();
    let horseman = map.spawn_creature(16_064, |creature| {
        boss(creature);
        creature.max_health = 1_000;
        creature.health = 1_000;
    });
    map.engage(horseman, player);
    let mut ai = HorsemanAi::blaumeux();

    // Act / Assert — no Shield Wall above half health.
    ai.update(&mut map.ctx(horseman), 100);
    map.ctx(horseman).set_creature_health(horseman, 510);
    ai.update(&mut map.ctx(horseman), 100);
    assert!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL)
            .is_empty()
    );

    // Act / Assert — the first at half health, once.
    map.ctx(horseman).set_creature_health(horseman, 500);
    ai.update(&mut map.ctx(horseman), 100);
    assert_eq!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL),
        vec![horseman]
    );
    map.remove_aura(horseman, SPELL_HORSEMEN_SHIELDWALL);
    map.ctx(horseman).set_creature_health(horseman, 210);
    ai.update(&mut map.ctx(horseman), 100);
    assert!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL)
            .is_empty()
    );

    // Act / Assert — the second at a fifth.
    map.ctx(horseman).set_creature_health(horseman, 200);
    ai.update(&mut map.ctx(horseman), 100);
    assert_eq!(
        map.aura_casters(horseman, SPELL_HORSEMEN_SHIELDWALL),
        vec![horseman]
    );
}

/// Noth Cripples the raid once his blink has landed him — on the blink striking himself, not as
/// his spell list picks it — while the threat wipe comes with the cast itself.
/// upstream: `boss_noth.cpp` `SpellHit` (`if (caster == m_creature &&
/// spellInfo->Effect[EFFECT_INDEX_0] == SPELL_EFFECT_LEAP) DoCastSpellIfCan(nullptr,
/// SPELL_CRIPPLE)`) and `OnSpellCast` (`DoResetThreat()` for the four blinks)
#[tokio::test]
async fn noth_cripples_as_his_blink_lands_him() {
    let mut map = naxx(&[SPELL_NOTH_BLINKS[0], SPELL_CRIPPLE]);
    let player = map.spawn_player();
    let noth = map.spawn_scripted(15_954, Box::<NothAi>::default(), boss);
    map.engage(noth, player);
    map.ctx(noth).add_threat(player, 1_000.0);

    // Act / Assert — the list picks the blink: threat goes, no Cripple yet.
    map.dispatch(noth, |script, ctx| {
        script.on_spell_cast(ctx, SPELL_NOTH_BLINKS[0], player);
    });
    assert_eq!(map.threat(noth, player), Some(0.0), "DoResetThreat");
    assert!(map.aura_casters(noth, SPELL_CRIPPLE).is_empty());

    // Act / Assert — someone else's blink landing on him is not his leap.
    map.dispatch(noth, |script, ctx| {
        script.spell_hit(ctx, player, SPELL_NOTH_BLINKS[0]);
    });
    assert!(map.aura_casters(noth, SPELL_CRIPPLE).is_empty());

    // Act / Assert — his own blink strikes him (lands him): Cripple.
    map.ctx(noth)
        .cast_with_flags(None, SPELL_NOTH_BLINKS[0], cast_flag::TRIGGERED);
    assert_eq!(map.aura_casters(noth, SPELL_CRIPPLE), vec![noth]);
}

/// Heigan whose Teleport Self is refused (he is mid-cast) stays on the ground: no Plague Cloud, no
/// fast eruptions, and the platform half of the clock still silences his taunts.
/// upstream: `boss_heigan.cpp` `HandlePlatformPhase` (the phase switch and its timers sit inside
/// `if (DoCastSpellIfCan(nullptr, SPELL_TELEPORT_SELF) == CAST_OK)`)
#[tokio::test]
async fn heigan_stays_on_the_ground_when_his_teleport_is_refused() {
    let mut map = naxx(&[SPELL_HEIGAN_TELEPORT_SELF, SPELL_PLAGUE_CLOUD]);
    let player = map.spawn_player();
    let heigan = map.spawn_creature(15_936, boss);
    map.begin_casting(heigan, 1, player, 10_000);
    let mut ai = HeiganAi::default();

    ai.switch_phase(&mut map.ctx(heigan));

    assert!(ai.phase == HeiganPhase::Ground, "he never left the ground");
    assert!(ai.clock == HeiganPhase::Platform, "the platform clock runs");
    assert!(map.aura_casters(heigan, SPELL_PLAGUE_CLOUD).is_empty());
}

/// Gothik's periodic wave summons are untriggered casts that take no cast slot: announced, and
/// going out even while he is mid-cast.
/// upstream: `boss_gothik.cpp` `ExecuteAction` (`m_creature->CastSpell(nullptr,
/// SPELL_SUMMON_*_PERIODIC, TRIGGERED_IGNORE_CURRENT_CASTED_SPELL)`)
#[tokio::test]
async fn gothiks_wave_summons_go_out_beside_his_cast() {
    let spells = [
        SPELL_SUMMON_TRAINEE_PERIODIC,
        SPELL_SUMMON_KNIGHT_PERIODIC,
        SPELL_SUMMON_MOUNTED_PERIODIC,
    ];
    let mut map = naxx(&spells);
    let player = map.spawn_player();
    let gothik = map.spawn_creature(NPC_GOTHIK, boss);
    map.begin_casting(gothik, 1, player, 10_000);
    let _ = map.sent_opcodes(player);
    let mut ai = GothikAi {
        trainee_ms: Some(0),
        knight_ms: Some(0),
        rider_ms: Some(0),
        ..GothikAi::default()
    };

    ai.update(&mut map.ctx(gothik), 100);

    for spell in spells {
        assert_eq!(map.aura_casters(gothik, spell), vec![gothik], "{spell}");
    }
    assert_eq!(map.casting(gothik), Some(1), "his own cast runs on");
    assert!(
        saw_cast_start(&mut map, player),
        "the summons are announced"
    );
}

/// Heigan's platform half is paced: the moment his Teleport Self goes off the ground sweep stops,
/// he channels Plague Cloud 100 ms later, and the fast sweep starts only 3 s in so the raid can
/// reach the first safe zone. Back on the ground he cuts his channel, the floor goes quiet for
/// 100 ms before the slow sweep resumes, and his first taunt comes 5 s later.
/// upstream: `boss_heigan.cpp` `HandlePlatformPhase` (`StopEruptions()`,
/// `ResetTimer(HEIGAN_ERUPTIONS, 3000u)`, `ResetTimer(HEIGAN_CHANNELING, 100u)`) and
/// `HandleGroundPhase` (`ResetCombatAction(HEIGAN_TAUNT, 5000)`, `InterruptNonMeleeSpells(true)`,
/// `StopEruptions()`, `ResetTimer(HEIGAN_ERUPTIONS, 100u)`)
#[tokio::test]
async fn heigans_platform_phase_waits_before_channelling_and_erupting() {
    // Arrange — mid ground phase, the slow sweep running.
    let mut map = naxx(&[
        SPELL_HEIGAN_TELEPORT_SELF,
        SPELL_PLAGUE_CLOUD,
        SPELL_PLAGUE_WAVE_SLOW,
        SPELL_PLAGUE_WAVE_FAST,
    ]);
    let player = map.spawn_player();
    let trigger = map.spawn_creature(NPC_PLAGUE_WAVE, |_| {});
    let heigan = map.spawn_creature(15_936, boss);
    map.engage(heigan, player);
    map.ctx(heigan)
        .creature_cast_triggered_at_self(trigger, SPELL_PLAGUE_WAVE_SLOW);
    let mut ai = HeiganAi::default();

    // Act — up to the platform.
    ai.switch_phase(&mut map.ctx(heigan));

    // Assert — the floor is quiet and he has not begun channelling.
    assert!(ai.phase == HeiganPhase::Platform);
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_SLOW).is_empty());
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_FAST).is_empty());
    assert!(map.aura_casters(heigan, SPELL_PLAGUE_CLOUD).is_empty());

    // Act / Assert — 100 ms on he channels Plague Cloud.
    ai.update(&mut map.ctx(heigan), 100);
    assert_eq!(map.aura_casters(heigan, SPELL_PLAGUE_CLOUD), vec![heigan]);
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_FAST).is_empty());

    // Act / Assert — the fast sweep waits out the full three seconds.
    ai.update(&mut map.ctx(heigan), 2_800);
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_FAST).is_empty());
    ai.update(&mut map.ctx(heigan), 100);
    assert_eq!(
        map.aura_casters(trigger, SPELL_PLAGUE_WAVE_FAST),
        vec![trigger]
    );

    // Act — back down, mid-cast.
    map.begin_casting(heigan, 1, player, 10_000);
    ai.switch_phase(&mut map.ctx(heigan));

    // Assert — his cast is cut, the floor quiet, the first taunt 5 s out.
    assert!(ai.phase == HeiganPhase::Ground);
    assert_eq!(
        map.casting(heigan),
        None,
        "HandleGroundPhase interrupts him"
    );
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_FAST).is_empty());
    assert!(map.aura_casters(trigger, SPELL_PLAGUE_WAVE_SLOW).is_empty());
    assert_eq!(ai.taunt_ms, 5_000);

    // Act / Assert — 100 ms on the slow sweep resumes.
    ai.update(&mut map.ctx(heigan), 100);
    assert_eq!(
        map.aura_casters(trigger, SPELL_PLAGUE_WAVE_SLOW),
        vec![trigger]
    );
}

// ── npc_stoneskin_gargoyle: Stone Form, its wake-up, Stoneskin and Acid Volley ──────────────────

/// A Naxxramas map holding the Stoneskin Gargoyle's four spells as self markers, plus a marker
/// `SPELL_AURA_FEIGN_DEATH` aura (id [`GARGOYLE_TEST_FEIGN`]) to lay on a raider.
fn gargoyle_map() -> ScriptHarness {
    let mut feign = marker(GARGOYLE_TEST_FEIGN, TARGET_CASTER);
    feign.apply_aura = [world_core::auras::AURA_FEIGN_DEATH, 0, 0];
    let spells = [
        SPELL_GARGOYLE_STONEFORM,
        SPELL_GARGOYLE_STEALTH_DETECTION,
        SPELL_GARGOYLE_ACID_VOLLEY,
        SPELL_GARGOYLE_STONESKIN,
    ];
    ScriptHarness::new().with_map_id(533, 1).with_spells(
        spells
            .iter()
            .map(|&id| marker(id, TARGET_CASTER))
            .chain([feign]),
    )
}

/// A Feign Death stand-in for the gargoyle tests.
const GARGOYLE_TEST_FEIGN: u32 = 5_384;

/// A hostile Stoneskin Gargoyle standing at `(x, y, z)` with default movement type `movement`.
fn spawn_gargoyle(map: &mut ScriptHarness, movement: u8, z: f32) -> ObjectGuid {
    map.spawn_scripted(16_168, Box::<StoneskinGargoyleAi>::default(), |creature| {
        boss(creature);
        creature.movement_type = movement;
        creature.position.z = z;
    })
}

fn unit_flags(map: &mut ScriptHarness, unit: ObjectGuid) -> u32 {
    map.creature(unit).map_or(0, |creature| creature.unit_flags)
}

/// Only a gargoyle standing idle takes Stone Form; a wandering one stays flesh, interactible and
/// aggressive. upstream: `npc_stoneskin_gargoyleAI::TryStoneForm`
/// (`GetDefaultMovementType() == IDLE_MOTION_TYPE`).
#[tokio::test]
async fn only_an_idle_stoneskin_gargoyle_takes_stone_form() {
    // Arrange / Act
    let mut map = gargoyle_map();
    let statue = spawn_gargoyle(&mut map, 0, 280.0);
    let wanderer = spawn_gargoyle(&mut map, 1, 280.0);

    // Assert — the statue is stone; the wanderer only gains its stealth detection.
    assert_eq!(
        map.aura_casters(statue, SPELL_GARGOYLE_STONEFORM),
        vec![statue]
    );
    assert!(
        map.aura_casters(wanderer, SPELL_GARGOYLE_STONEFORM)
            .is_empty()
    );
    assert_eq!(
        map.aura_casters(wanderer, SPELL_GARGOYLE_STEALTH_DETECTION),
        vec![wanderer]
    );
    assert_eq!(
        unit_flags(&mut map, wanderer) & (UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER),
        0
    );
    assert_eq!(
        map.react_state(wanderer),
        2,
        "nothing holds a wanderer passive"
    );
}

/// Stone Form makes the statue `UNINTERACTIBLE` and `IMMUNE_TO_PLAYER` — not passive — and the pull
/// lifts both. upstream: `TryStoneForm`'s `SetImmuneToPlayer(true)` and `Aggro`'s
/// `SetImmuneToPlayer(false)`.
#[tokio::test]
async fn a_stoned_gargoyle_is_immune_to_players_until_it_wakes() {
    // Arrange
    let mut map = gargoyle_map();
    let player = map.spawn_player();
    let statue = spawn_gargoyle(&mut map, 0, 280.0);
    let stone = UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER;
    assert_eq!(unit_flags(&mut map, statue) & stone, stone);
    assert_eq!(
        map.react_state(statue),
        2,
        "Stone Form is a flag, not a react state"
    );

    // Act
    map.engage(statue, player);

    // Assert
    assert_eq!(unit_flags(&mut map, statue) & stone, 0);
}

/// A gargoyle back home after an evade stones up again. upstream: `JustReachedHome` →
/// `TryStoneForm`.
#[tokio::test]
async fn a_gargoyle_reaching_home_takes_stone_form_again() {
    // Arrange — its stone has been stripped (the evade's aura sweep).
    let mut map = gargoyle_map();
    let statue = spawn_gargoyle(&mut map, 0, 280.0);
    map.remove_aura(statue, SPELL_GARGOYLE_STONEFORM);
    map.ctx(statue)
        .set_unit_flag(UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER, false);

    // Act
    map.reach_home(statue);

    // Assert
    assert_eq!(
        map.aura_casters(statue, SPELL_GARGOYLE_STONEFORM),
        vec![statue]
    );
    let stone = UNIT_FLAG_UNINTERACTIBLE | UNIT_FLAG_IMMUNE_TO_PLAYER;
    assert_eq!(unit_flags(&mut map, statue) & stone, stone);
}

/// Stoneskin is not a one-shot: below 30% the gargoyle re-hardens whenever the aura is gone.
/// upstream: `UpdateAI`'s `GetHealthPercent() < 30.0f && !HasAura(SPELL_STONESKIN)`.
#[tokio::test]
async fn a_gargoyle_rehardens_whenever_its_stoneskin_is_gone() {
    // Arrange — a wounded gargoyle in a fight.
    let mut map = gargoyle_map();
    let player = map.spawn_player();
    let gargoyle = spawn_gargoyle(&mut map, 0, 280.0);
    map.engage(gargoyle, player);
    if let Some(creature) = map.creature_mut(gargoyle) {
        creature.health = creature.max_health / 5;
    }
    map.update(gargoyle, 100);
    assert_eq!(
        map.aura_casters(gargoyle, SPELL_GARGOYLE_STONESKIN),
        vec![gargoyle]
    );

    // Act — the Stoneskin is dispelled.
    map.remove_aura(gargoyle, SPELL_GARGOYLE_STONESKIN);
    map.update(gargoyle, 100);

    // Assert
    assert_eq!(
        map.aura_casters(gargoyle, SPELL_GARGOYLE_STONESKIN),
        vec![gargoyle],
        "it hardens again"
    );
}

/// Acid Volley is cast only by an idle gargoyle or one whose spawn lies below the hall line (the
/// patrolling one on the upper ledge never volleys), and its timer fires strictly past zero.
/// upstream: `Aggro`'s `GetDefaultMovementType() == IDLE_MOTION_TYPE || respawnZ <
/// gargoyleResetCoords.z` and `UpdateAI`'s `acidVolleyTimer < diff`.
#[tokio::test]
async fn only_a_statue_or_a_low_gargoyle_casts_acid_volley() {
    for (movement, z, volleys) in [(0, 300.0, true), (1, 280.0, true), (1, 300.0, false)] {
        // Arrange
        let mut map = gargoyle_map();
        let player = map.spawn_player();
        let gargoyle = spawn_gargoyle(&mut map, movement, z);
        map.engage(gargoyle, player);

        // Act / Assert — exactly four seconds is not yet past the timer.
        map.update(gargoyle, 4_000);
        assert!(
            map.aura_casters(gargoyle, SPELL_GARGOYLE_ACID_VOLLEY)
                .is_empty(),
            "movement {movement}, z {z}: no volley on the 4000 ms boundary"
        );
        map.update(gargoyle, 1);
        assert_eq!(
            !map.aura_casters(gargoyle, SPELL_GARGOYLE_ACID_VOLLEY)
                .is_empty(),
            volleys,
            "movement {movement}, z {z}"
        );
    }
}

/// The stoned gargoyle wakes only for a player within 17 yd who is not feigning death, and only
/// while it is out of combat. upstream: the stoned `MoveInLineOfSight` (`who->IsPlayer() &&
/// !IsInCombat() && IsWithinDistInMap(who, 17) && !who->HasAuraType(SPELL_AURA_FEIGN_DEATH) &&
/// IsWithinLOSInMap(who)`).
#[tokio::test]
async fn a_stoned_gargoyle_ignores_a_feigning_raider() {
    // Arrange — a hunter feigning death beside the statue.
    let mut map = gargoyle_map();
    let hunter = map.spawn_player_at(5.0, 0.0, 280.0);
    let statue = spawn_gargoyle(&mut map, 0, 280.0);
    map.apply_aura(hunter, hunter, GARGOYLE_TEST_FEIGN);

    // Act
    map.dispatch(statue, |script, ctx| {
        script.move_in_line_of_sight(ctx, hunter);
    });

    // Assert
    assert_eq!(map.victim(statue), None, "feign death fools the statue");

    // Act / Assert — the feign drops and the statue wakes.
    map.remove_aura(hunter, GARGOYLE_TEST_FEIGN);
    map.dispatch(statue, |script, ctx| {
        script.move_in_line_of_sight(ctx, hunter);
    });
    assert_eq!(map.victim(statue), Some(hunter));
}

/// A gargoyle already in combat does not let its stone-form sight switch it to a fresh raider.
/// upstream: the stoned `MoveInLineOfSight`'s `!m_creature->IsInCombat()`.
#[tokio::test]
async fn a_stoned_gargoyle_in_combat_does_not_switch_to_a_newcomer() {
    // Arrange — fighting one raider while (still) uninteractible.
    let mut map = gargoyle_map();
    let tank = map.spawn_player();
    let newcomer = map.spawn_player_at(5.0, 0.0, 280.0);
    let statue = spawn_gargoyle(&mut map, 0, 280.0);
    map.engage(statue, tank);
    map.ctx(statue)
        .set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);

    // Act
    map.dispatch(statue, |script, ctx| {
        script.move_in_line_of_sight(ctx, newcomer);
    });

    // Assert
    assert_eq!(map.victim(statue), Some(tank));
}
