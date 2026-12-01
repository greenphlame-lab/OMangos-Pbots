//! `SCRIPT_COMMAND_CAST_SPELL` (15) pinned against `ScriptMgr`: its `datalong2` is the cast's
//! `TriggerCastFlags`, so a row without `TRIGGERED_OLD_TRIGGERED` is a NORMAL cast.

use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::cast_state;
use super::harness::TestMap;
use super::{Outgoing, PendingScriptStep};
use crate::{dbscripts, spells};

/// `SCRIPT_COMMAND_CAST_SPELL`.
const CAST_SPELL: u32 = 15;
/// `TRIGGERED_OLD_TRIGGERED`. upstream: SpellDefines.h (:432).
const TRIGGERED_OLD_TRIGGERED: u32 = 0x01;
/// upstream: SpellDefines.h `TRIGGERED_INSTANT_CAST`.
const TRIGGERED_INSTANT_CAST: u32 = 0x08;
/// `SpellCastTimes.dbc` row 4, the 1.5 s of Jezelle Pruitt's summoning teleports.
const CAST_TIME_INDEX: u32 = 4;
/// `SPELL_EFFECT_APPLY_AURA`.
const APPLY_AURA: i32 = 6;
/// `SPELL_AURA_DUMMY`.
const AURA_DUMMY: u32 = 4;
/// `TARGET_UNIT_CASTER`.
const TARGET_UNIT_CASTER: u32 = 1;

fn run_cast(fixture: &mut TestMap, actor: ObjectGuid, spell: u32, cast_flags: u32) {
    let now = Instant::now();
    fixture.map().run_script_step(
        &PendingScriptStep {
            fire_at: now,
            instance: 1,
            step: dbscripts::Step {
                delay: 0,
                condition_id: 0,
                speed: 0.0,
                command: CAST_SPELL,
                datalong: [spell, cast_flags, 0],
                buddy_entry: 0,
                search_radius: 0,
                data_flags: 0,
                dataint: [0; 4],
                x: 0.0,
                y: 0.0,
                z: 0.0,
                o: 0.0,
            },
            source: actor,
            target: actor,
            source_position: None,
            script: None,
        },
        now,
    );
}

/// Jezelle Pruitt's Summoning Class teleports (7794 / 7791, casting-time index 4) are cast from
/// `dbscripts` rows whose `datalong2` is 0: upstream starts a real 1.5 s cast with a cast bar. The
/// port resolved every command-15 cast on the spot as triggered, so the teleport fired with no
/// bar at all. 472 of the 493 command-15 rows are non-triggered like this one. A row with
/// `TRIGGERED_OLD_TRIGGERED` holds no bar but still waits its spell's cast time out, and one with
/// `TRIGGERED_INSTANT_CAST` too lands at once.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2199,
/// `CastSpell(spellCastTargets, spellInfo, castSpell.castFlags | TRIGGERED_DO_NOT_PROC)`),
/// classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3030-3035, :3088-3097)
#[tokio::test]
async fn a_script_cast_without_the_triggered_flag_is_a_timed_cast() {
    const SUMMON: u32 = 7794;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SUMMON;
    spell.casting_time_index = CAST_TIME_INDEX;
    spell.effect = [APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_DUMMY, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = TestMap::new()
        .with_spells([spell])
        .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_TIME_INDEX, 1500));
    let jezelle = fixture.spawn_creature(|_| {});
    let lands = |fixture: &mut TestMap, who: ObjectGuid| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .any(|aura| aura.spell == SUMMON)
    };

    run_cast(&mut fixture, jezelle, SUMMON, 0);
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&jezelle)
            .map(|cast| (cast.spell, cast.cast_ms)),
        Some((SUMMON, 1500)),
        "a castFlags-0 row holds a 1.5 s cast bar"
    );
    assert!(!lands(&mut fixture, jezelle), "and nothing has landed yet");

    // A triggered row holds no bar, and lands once the spell's 1.5 s have run.
    let other = fixture.spawn_creature(|_| {});
    run_cast(&mut fixture, other, SUMMON, TRIGGERED_OLD_TRIGGERED);
    assert!(!fixture.map().sim.cast.pending.contains_key(&other));
    assert!(!lands(&mut fixture, other), "it keeps its cast time");
    cast_state::land_delayed_triggered_casts(
        fixture.map(),
        Instant::now() + Duration::from_secs(2),
    );
    assert!(lands(&mut fixture, other), "and lands once it has run");

    // `TRIGGERED_INSTANT_CAST` beside it lands at once.
    let instant = fixture.spawn_creature(|_| {});
    run_cast(
        &mut fixture,
        instant,
        SUMMON,
        TRIGGERED_OLD_TRIGGERED | TRIGGERED_INSTANT_CAST,
    );
    assert!(lands(&mut fixture, instant));
}

/// A script's cast and a possessed creature's commanded one are raw: `Unit::CastSpell` and
/// `new Spell`, which ask nothing of the cast on the caster's bar. Each takes the bar over and
/// interrupts what was there, where the AI's own `DoCastSpellIfCan` would wait. Live: 142
/// command-15 rows in `dbscripts_on_relay` and `dbscripts_on_creature_movement`.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2199),
/// classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` (:389-391),
/// classic/src/game/Entities/Unit.cpp `Unit::SetCurrentCastedSpell` (:4226)
#[tokio::test]
async fn a_raw_script_or_possessed_cast_takes_the_bar_over() {
    const RUNNING: u32 = 900_200;
    const SCRIPTED: u32 = 900_201;
    const COMMANDED: u32 = 900_202;
    let timed = |id: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.casting_time_index = CAST_TIME_INDEX;
        spell.effect = [APPLY_AURA, 0, 0];
        spell.apply_aura = [AURA_DUMMY, 0, 0];
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell
    };
    let mut fixture = TestMap::new()
        .with_spells([timed(RUNNING), timed(SCRIPTED), timed(COMMANDED)])
        .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_TIME_INDEX, 1500));
    let caster = fixture.spawn_creature(|_| {});
    let barred = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell)
    };
    let now = Instant::now();
    fixture
        .map()
        .start_creature_cast(caster, RUNNING, caster, now, false, false)
        .expect("the first cast starts");
    assert_eq!(barred(&mut fixture), Some(RUNNING));

    run_cast(&mut fixture, caster, SCRIPTED, 0);
    assert_eq!(barred(&mut fixture), Some(SCRIPTED), "the script's cast");

    cast_state::possessed_cast(
        fixture.map(),
        caster,
        COMMANDED,
        Some(caster),
        &cast_state::CastPoints::default(),
    );
    assert_eq!(
        barred(&mut fixture),
        Some(COMMANDED),
        "the player's command"
    );
}

/// One `SCRIPT_COMMAND_CAST_SPELL` step from `source` at `target`, with `data_flags`.
fn run_cast_at(
    fixture: &mut TestMap,
    source: ObjectGuid,
    target: ObjectGuid,
    spell: u32,
    cast_flags: u32,
    data_flags: u32,
    now: Instant,
) {
    fixture.map().run_script_step(
        &PendingScriptStep {
            fire_at: now,
            instance: 1,
            step: dbscripts::Step {
                delay: 0,
                condition_id: 0,
                speed: 0.0,
                command: CAST_SPELL,
                datalong: [spell, cast_flags, 0],
                buddy_entry: 0,
                search_radius: 0,
                data_flags,
                dataint: [0; 4],
                x: 0.0,
                y: 0.0,
                z: 0.0,
                o: 0.0,
            },
            source,
            target,
            source_position: None,
            script: None,
        },
        now,
    );
}

/// A `TARGET_FLAG_DEST_LOCATION` spell a script casts UNTRIGGERED carries the script target's
/// position as its destination, as the triggered one does, so its `…_AOE_AT_DEST_LOC` area lands
/// around the target and not around the caster — at once, or when its bar runs out, where the
/// target stood when the script ran. Gnome Engineer's Flash Bomb (5134, `Targets = 0x40`, an aura on
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`) is cast this way from `dbscripts_on_creature_movement`
/// 601303 with `datalong2 = 0`.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2184-2199 —
/// `setDestination` before `CastSpell(spellCastTargets, …, castSpell.castFlags | …)`)
#[tokio::test]
async fn an_untriggered_script_cast_carries_the_targets_position_as_its_destination() {
    const FLASH_BOMB: u32 = 5134;
    const TIMED_BOMB: u32 = 905_134;
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`.
    const ENEMY_AOE_AT_DEST: u32 = 16;
    /// `SpellRadius.dbc` row 13, ten yards.
    const RADIUS_10: u32 = 13;
    /// `SpellRange.dbc` row 3, twenty yards: Flash Bomb's.
    const RANGE_20: u32 = 3;
    let bomb = |id: u32, cast_time: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [APPLY_AURA, 0, 0];
        spell.apply_aura = [AURA_DUMMY, 0, 0];
        spell.implicit_target_a = [ENEMY_AOE_AT_DEST, 0, 0];
        spell.radius_index = [RADIUS_10, 0, 0];
        spell.targets = spells::TARGET_FLAG_DEST_LOCATION;
        spell.casting_time_index = cast_time;
        spell.range_index = RANGE_20;
        spell
    };
    let mut fixture = TestMap::new()
        .with_spells([bomb(FLASH_BOMB, 0), bomb(TIMED_BOMB, CAST_TIME_INDEX)])
        .with_dbc(|dbc| {
            dbc.push_spell_radius(RADIUS_10, 10.0);
            dbc.push_spell_range(RANGE_20, 0.0, 20.0);
            dbc.push_spell_cast_time(CAST_TIME_INDEX, 1500);
        });
    let lands = |fixture: &mut TestMap, who: ObjectGuid, spell: u32| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .any(|aura| aura.spell == spell)
    };
    let at = |x: f32| {
        move |player: &mut crate::entities::Player| {
            player.position.x = x;
            player.position.y = 0.0;
        }
    };
    let engineer = fixture.spawn_creature(|_| {});
    let beside_caster = fixture.spawn_player(at(2.0));
    let target = fixture.spawn_player(at(18.0));
    let beside_target = fixture.spawn_player(at(21.0));
    let now = Instant::now();

    run_cast_at(&mut fixture, engineer, target, FLASH_BOMB, 0, 0, now);
    assert!(
        lands(&mut fixture, beside_target, FLASH_BOMB),
        "the area is centred on the script target"
    );
    assert!(
        !lands(&mut fixture, beside_caster, FLASH_BOMB),
        "not on the caster"
    );

    // The destination is where the target stood when the script ran: a target that steps to the
    // caster's other side during the bar leaves the area behind.
    run_cast_at(&mut fixture, engineer, target, TIMED_BOMB, 0, 0, now);
    assert!(
        fixture.map().sim.cast.pending.contains_key(&engineer),
        "a timed bomb holds a cast bar"
    );
    let beside_new_spot = fixture.spawn_player(at(-21.0));
    if let Some(crate::entities::Entity::Player(player)) = fixture.map().sim.map.get_mut(target) {
        player.position.x = -18.0;
    }
    cast_state::finish_casts(fixture.map(), now + Duration::from_millis(1600));
    assert!(
        lands(&mut fixture, beside_target, TIMED_BOMB),
        "the destination rides the cast bar"
    );
    assert!(
        !lands(&mut fixture, beside_new_spot, TIMED_BOMB),
        "and does not follow the target"
    );
    assert!(!lands(&mut fixture, beside_caster, TIMED_BOMB));
}

/// A gameobject-sourced `SCRIPT_COMMAND_CAST_SPELL` has the script TARGET cast the spell on
/// itself — unless `SCRIPT_FLAG_COMMAND_ADDITIONAL` dropped that target, when there is no unit to
/// cast it and nothing happens.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2168-2179 —
/// `pTarget = nullptr` then `if (LogIfNotUnit(pTarget)) break;`)
#[tokio::test]
async fn a_gameobject_script_cast_whose_target_was_dropped_casts_nothing() {
    const BLESSING: u32 = 905_135;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = BLESSING;
    spell.effect = [APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_DUMMY, 0, 0];
    spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut fixture = TestMap::new().with_spells([spell]);
    let altar = fixture.spawn_gameobject(|_| {});
    let pilgrim = fixture.spawn_player(|_| {});
    let blessed = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(pilgrim)
            .iter()
            .any(|aura| aura.spell == BLESSING)
    };
    let now = Instant::now();

    run_cast_at(
        &mut fixture,
        altar,
        pilgrim,
        BLESSING,
        TRIGGERED_OLD_TRIGGERED,
        dbscripts::flag::COMMAND_ADDITIONAL,
        now,
    );
    assert!(!blessed(&mut fixture), "a dropped target casts nothing");

    run_cast_at(
        &mut fixture,
        altar,
        pilgrim,
        BLESSING,
        TRIGGERED_OLD_TRIGGERED,
        0,
        now,
    );
    assert!(
        blessed(&mut fixture),
        "the script target casts it on itself"
    );
}

/// A gameobject-sourced `SCRIPT_COMMAND_CAST_SPELL` passes the object as the cast's original
/// caster, so the object is the cast's casting object (`Spell::GetCastingObject`): a sweep around
/// the caster's own spot (`TARGET_LOCATION_CASTER_SRC` → `…_AOE_AT_SRC_LOC`) is centred on the
/// object, not on the script target that casts it. The target still casts it: its own neighbours
/// outside the object's reach are spared, and the cast's `SMSG_SPELL_GO` leads with the target.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2173-2180 —
/// `CastSpell(pTarget, spellId, TRIGGERED_OLD_TRIGGERED | TRIGGERED_DO_NOT_PROC, nullptr, nullptr,
/// pSource->GetObjectGuid())`) over classic/src/game/Spells/Spell.cpp `Spell::GetCastingObject`
/// (:7387-7397), `Spell::SetTargetMap` (`TARGET_LOCATION_CASTER_SRC`, :2407-2413)
#[tokio::test]
async fn a_gameobject_script_cast_is_cast_from_the_object() {
    const SHOCKWAVE: u32 = 905_136;
    /// `TARGET_LOCATION_CASTER_SRC`.
    const LOCATION_CASTER_SRC: u32 = 22;
    /// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`.
    const ENEMY_AOE_AT_SRC_LOC: u32 = 15;
    /// `SpellRadius.dbc` row 13, ten yards.
    const RADIUS_10: u32 = 13;
    let mut spell = spells::SpellTemplate::test_zeroed();
    spell.id = SHOCKWAVE;
    spell.effect = [APPLY_AURA, 0, 0];
    spell.apply_aura = [AURA_DUMMY, 0, 0];
    spell.implicit_target_a = [LOCATION_CASTER_SRC, 0, 0];
    spell.implicit_target_b = [ENEMY_AOE_AT_SRC_LOC, 0, 0];
    spell.radius_index = [RADIUS_10, 0, 0];
    // A visual, so the triggered cast is announced (`Spell::IsNeedSendToClient`).
    spell.spell_visual = 1;
    let mut fixture = TestMap::new()
        .with_spells([spell])
        .with_dbc(|dbc| dbc.push_spell_radius(RADIUS_10, 10.0));
    let at = |x: f32| {
        move |player: &mut crate::entities::Player| {
            player.position.x = x;
            player.position.y = 0.0;
        }
    };
    let altar = fixture.spawn_gameobject(|_| {});
    let warden = fixture.spawn_creature(|creature| creature.position.x = 20.0);
    let by_the_altar = fixture.spawn_player(at(3.0));
    let by_the_warden = fixture.spawn_player(at(23.0));
    let struck = |fixture: &mut TestMap, who: ObjectGuid| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .any(|aura| aura.spell == SHOCKWAVE)
    };
    let _ = fixture.drain_packets(by_the_altar);

    run_cast_at(
        &mut fixture,
        altar,
        warden,
        SHOCKWAVE,
        TRIGGERED_OLD_TRIGGERED,
        0,
        Instant::now(),
    );
    assert!(
        struck(&mut fixture, by_the_altar),
        "the sweep is centred on the object"
    );
    assert!(
        !struck(&mut fixture, by_the_warden),
        "not on the script target that casts it"
    );
    // `SMSG_SPELL_GO` opens with the packed casting unit: one mask byte, then its non-zero bytes.
    let go_caster =
        fixture
            .drain_packets(by_the_altar)
            .into_iter()
            .find_map(|packet| match packet {
                Outgoing::Packet { opcode, body } if opcode == wire::SMSG_SPELL_GO => {
                    let (&mask, mut rest) = body.split_first()?;
                    let mut raw = [0_u8; 8];
                    for (bit, byte) in raw.iter_mut().enumerate() {
                        if mask & (1 << bit) != 0 {
                            let (&value, tail) = rest.split_first()?;
                            *byte = value;
                            rest = tail;
                        }
                    }
                    Some(u64::from_le_bytes(raw))
                }
                _ => None,
            });
    assert_eq!(
        go_caster,
        Some(warden.raw()),
        "the script target is the cast's caster"
    );
}

/// Every `SCRIPT_COMMAND_CAST_SPELL` cast carries `TRIGGERED_DO_NOT_PROC`: the triggered row, the
/// timed one whose bar runs out later, and the gameobject-sourced one the script target casts on
/// itself alike raise no proc off what they land, so the victim's charged "when struck" aura keeps
/// every charge. The same bolt cast outside a script spends one.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_CAST_SPELL` (:2178,
/// :2200 — `… | TRIGGERED_DO_NOT_PROC`) over classic/src/game/Spells/Spell.cpp `Spell::Spell`
/// (:463, `m_doNotProc`), `Spell::prepareDataForTriggerSystem` (:797-798, `m_canTrigger = false`)
/// and the `m_canTrigger` gates of `Spell::DoAllEffectOnTarget` (:1318, :1329)
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario: the proc aura, then each of the script's three cast paths and the control"
)]
async fn a_script_cast_raises_no_procs() {
    const THORNS: u32 = 905_137;
    const RETORT: u32 = 905_138;
    const BOLT: u32 = 905_139;
    const TIMED_BOLT: u32 = 905_140;
    const SELF_BURN: u32 = 905_141;
    /// `SPELL_EFFECT_SCHOOL_DAMAGE`.
    const SCHOOL_DAMAGE: i32 = 2;
    /// `TARGET_UNIT_ENEMY`.
    const TARGET_UNIT_ENEMY: u32 = 6;
    let mut thorns = spells::SpellTemplate::test_zeroed();
    thorns.id = THORNS;
    thorns.effect = [APPLY_AURA, 0, 0];
    thorns.apply_aura = [crate::auras::AURA_PROC_TRIGGER_SPELL, 0, 0];
    thorns.effect_trigger_spell = [RETORT, 0, 0];
    thorns.proc_flags = spells::PROC_FLAG_TAKE_ANY_DAMAGE;
    thorns.proc_chance = 100;
    thorns.proc_charges = 5;
    let mut retort = spells::SpellTemplate::test_zeroed();
    retort.id = RETORT;
    let bolt = |id: u32, cast_time: u32, target: u32| {
        let mut spell = spells::SpellTemplate::test_zeroed();
        spell.id = id;
        spell.school = 2;
        spell.dmg_class = 1;
        spell.effect = [SCHOOL_DAMAGE, 0, 0];
        spell.base_points = [9, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.implicit_target_a = [target, 0, 0];
        spell.casting_time_index = cast_time;
        // No miss roll, so each cast below is known to land.
        spell.attributes_ex3 = spells::SPELL_ATTR_EX3_ALWAYS_HIT;
        spell
    };
    let mut fixture = TestMap::new()
        .with_spells([
            thorns.clone(),
            retort,
            bolt(BOLT, 0, TARGET_UNIT_ENEMY),
            bolt(TIMED_BOLT, CAST_TIME_INDEX, TARGET_UNIT_ENEMY),
            bolt(SELF_BURN, 0, TARGET_UNIT_CASTER),
        ])
        .with_dbc(|dbc| dbc.push_spell_cast_time(CAST_TIME_INDEX, 1500));
    let engineer = fixture.spawn_player(|_| {});
    let altar = fixture.spawn_gameobject(|_| {});
    let mob = fixture.spawn_creature(|c| {
        c.health = 10_000;
        c.max_health = 10_000;
    });
    fixture.map().sim.aura.book.apply_passive(
        mob,
        &thorns,
        [
            (crate::auras::AURA_PROC_TRIGGER_SPELL, RETORT),
            (0, 0),
            (0, 0),
        ],
        Instant::now().into(),
        None,
        None,
    );
    let charges = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(mob)
            .iter()
            .find(|aura| aura.spell == THORNS)
            .map(|aura| aura.charges)
    };
    let health = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .map
            .get(mob)
            .map_or(0, crate::entities::Entity::health)
    };
    let before = charges(&mut fixture);
    let now = Instant::now();

    // The triggered row lands at once.
    run_cast_at(
        &mut fixture,
        engineer,
        mob,
        BOLT,
        TRIGGERED_OLD_TRIGGERED,
        0,
        now,
    );
    assert!(health(&mut fixture) < 10_000, "the triggered bolt lands");
    assert_eq!(
        charges(&mut fixture),
        before,
        "a triggered script cast procs nothing"
    );

    // The timed row lands when its bar runs out.
    let struck = health(&mut fixture);
    run_cast_at(&mut fixture, engineer, mob, TIMED_BOLT, 0, 0, now);
    cast_state::finish_casts(fixture.map(), now + Duration::from_millis(1600));
    assert!(health(&mut fixture) < struck, "the timed bolt lands");
    assert_eq!(charges(&mut fixture), before, "nor does a timed one");

    // A gameobject's script has the target burn itself.
    let struck = health(&mut fixture);
    run_cast_at(
        &mut fixture,
        altar,
        mob,
        SELF_BURN,
        TRIGGERED_OLD_TRIGGERED,
        0,
        now,
    );
    assert!(health(&mut fixture) < struck, "the object's burn lands");
    assert_eq!(charges(&mut fixture), before, "nor a gameobject's");

    // The same bolt outside a script procs the aura.
    cast_state::execute_cast(fixture.map(), engineer, BOLT, mob, 0, None, None, true);
    assert_ne!(
        charges(&mut fixture),
        before,
        "the same bolt cast outside a script spends a charge"
    );
}

/// An ownerless gameobject's script cast builds its auras with no caster to calculate them: the
/// script target casts the spell on itself on the object's behalf, and the object's owner — none —
/// is the aura's affective caster, so the target's own `SPELLMOD_ACTIVATION_TIME` does not shorten
/// the tick period. The same spell the target casts on its own takes the modifier.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectApplyAura` (:1741-1746, "GO
/// auras have caster == nullptr") over classic/src/game/Spells/Spell.h `Spell::GetAffectiveCaster`
/// (:616) and classic/src/game/Spells/Spell.cpp `Spell::UpdateOriginalCasterPointer`
/// (:6885-6893, `go->GetOwner()`); classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (:273-286)
#[tokio::test]
async fn an_ownerless_object_script_aura_has_no_caster_to_calculate_it() {
    const BLESSING: u32 = 905_142;
    const QUICKENING: u32 = 905_143;
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const PERIODIC_TRIGGER_SPELL: u32 = 23;
    const FAMILY_FLAG: u32 = 0x20;
    let mut blessing = spells::SpellTemplate::test_zeroed();
    blessing.id = BLESSING;
    blessing.family_name = spells::SPELLFAMILY_SHAMAN;
    blessing.family_flags = u64::from(FAMILY_FLAG);
    blessing.effect = [APPLY_AURA, 0, 0];
    blessing.apply_aura = [PERIODIC_TRIGGER_SPELL, 0, 0];
    blessing.effect_trigger_spell = [905_144, 0, 0];
    blessing.amplitude = [4_000, 0, 0];
    blessing.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut quickening = spells::SpellTemplate::test_zeroed();
    quickening.id = QUICKENING;
    quickening.family_name = spells::SPELLFAMILY_SHAMAN;
    quickening.apply_aura[0] = crate::auras::AURA_ADD_FLAT_MODIFIER;
    quickening.misc_value[0] = i32::try_from(spells::SPELLMOD_ACTIVATION_TIME).expect("op fits");
    quickening.item_type = [FAMILY_FLAG, 0, 0];
    let mut fixture = TestMap::new().with_spells([blessing, quickening.clone()]);
    let altar = fixture.spawn_gameobject(|_| {});
    let pilgrim = fixture.spawn_player(|_| {});
    fixture.map().sim.aura.book.apply_passive(
        pilgrim,
        &quickening,
        [
            (
                crate::auras::AURA_ADD_FLAT_MODIFIER,
                (-2_000_i32).cast_unsigned(),
            ),
            (0, 0),
            (0, 0),
        ],
        std::time::Instant::now(),
        None,
        None,
    );
    let period = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(pilgrim)
            .iter()
            .find(|aura| aura.spell == BLESSING)
            .and_then(|aura| aura.periodic.first().map(|entry| entry.3))
    };

    run_cast_at(
        &mut fixture,
        altar,
        pilgrim,
        BLESSING,
        TRIGGERED_OLD_TRIGGERED,
        0,
        Instant::now(),
    );
    assert_eq!(
        period(&mut fixture),
        Some(Duration::from_secs(4)),
        "the ownerless altar's blessing keeps its own period"
    );

    crate::world::aura_state::remove_aura(fixture.map(), pilgrim, BLESSING);
    cast_state::execute_cast(
        fixture.map(),
        pilgrim,
        BLESSING,
        pilgrim,
        0,
        None,
        None,
        true,
    );
    assert_eq!(
        period(&mut fixture),
        Some(Duration::from_secs(2)),
        "the pilgrim's own cast takes their modifier"
    );
}

/// A cast relayed on behalf of a unit original caster (`CastSpell(target, spell, flags, nullptr,
/// nullptr, originalCaster)`: Kel'Thuzad's relays, the battleground relays) builds its auras with
/// that original caster as their affective caster, so the ORIGINAL caster's
/// `SPELLMOD_ACTIVATION_TIME` shortens the tick period — not the relaying unit's. Once the
/// original caster has left the map there is no caster to calculate the aura at all.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectApplyAura` (:1741-1746) over
/// classic/src/game/Spells/Spell.h `Spell::GetAffectiveCaster` (:616) and
/// classic/src/game/Spells/Spell.cpp `Spell::UpdateOriginalCasterPointer` (:6894-6898);
/// classic/src/game/Spells/SpellAuras.cpp `Aura::Aura` (:273-286)
#[tokio::test]
async fn a_relayed_aura_is_calculated_by_its_original_caster() {
    const BLESSING: u32 = 905_145;
    const QUICKENING: u32 = 905_146;
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const PERIODIC_TRIGGER_SPELL: u32 = 23;
    const FAMILY_FLAG: u32 = 0x20;
    let mut blessing = spells::SpellTemplate::test_zeroed();
    blessing.id = BLESSING;
    blessing.family_name = spells::SPELLFAMILY_SHAMAN;
    blessing.family_flags = u64::from(FAMILY_FLAG);
    blessing.effect = [APPLY_AURA, 0, 0];
    blessing.apply_aura = [PERIODIC_TRIGGER_SPELL, 0, 0];
    blessing.effect_trigger_spell = [905_147, 0, 0];
    blessing.amplitude = [4_000, 0, 0];
    blessing.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
    let mut quickening = spells::SpellTemplate::test_zeroed();
    quickening.id = QUICKENING;
    quickening.family_name = spells::SPELLFAMILY_SHAMAN;
    quickening.apply_aura[0] = crate::auras::AURA_ADD_FLAT_MODIFIER;
    quickening.misc_value[0] = i32::try_from(spells::SPELLMOD_ACTIVATION_TIME).expect("op fits");
    quickening.item_type = [FAMILY_FLAG, 0, 0];
    let mut fixture = TestMap::new().with_spells([blessing, quickening.clone()]);
    let relay = fixture.spawn_creature(|_| {});
    let shaman = fixture.spawn_player(|_| {});
    fixture.map().sim.aura.book.apply_passive(
        shaman,
        &quickening,
        [
            (
                crate::auras::AURA_ADD_FLAT_MODIFIER,
                (-2_000_i32).cast_unsigned(),
            ),
            (0, 0),
            (0, 0),
        ],
        std::time::Instant::now(),
        None,
        None,
    );
    let period = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(relay)
            .iter()
            .find(|aura| aura.spell == BLESSING)
            .and_then(|aura| aura.periodic.first().map(|entry| entry.3))
    };

    cast_state::mark_next_cast_at_unit(fixture.map());
    fixture
        .map()
        .cast_triggered_for(relay, BLESSING, relay, shaman);
    assert_eq!(
        period(&mut fixture),
        Some(Duration::from_secs(2)),
        "the relayed blessing is the shaman's, and takes his modifier"
    );

    crate::world::aura_state::remove_aura(fixture.map(), relay, BLESSING);
    fixture.map().sim.map.remove(shaman);
    cast_state::mark_next_cast_at_unit(fixture.map());
    fixture
        .map()
        .cast_triggered_for(relay, BLESSING, relay, shaman);
    assert_eq!(
        period(&mut fixture),
        Some(Duration::from_secs(4)),
        "with the shaman gone nobody calculates it"
    );
}

/// A relayed cast that travels keeps its original caster to impact: the `Spell` that
/// `handle_delayed` finishes is the one cast, its `m_originalCasterGUID` intact, so the aura the
/// bolt lands is still calculated by the original caster (the shaman's
/// `SPELLMOD_ACTIVATION_TIME` halves its period), however long after the relay the bolt arrives.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::handle_delayed` (:3393-3416) →
/// `Spell::DoAllEffectOnTarget` → classic/src/game/Spells/SpellEffects.cpp
/// `Spell::EffectApplyAura` (:1741-1746, `GetAffectiveCaster`)
#[tokio::test]
async fn a_relayed_projectiles_aura_is_calculated_by_its_original_caster_on_impact() {
    const BOLT: u32 = 905_148;
    const QUICKENING: u32 = 905_149;
    /// `SPELL_AURA_PERIODIC_TRIGGER_SPELL`.
    const PERIODIC_TRIGGER_SPELL: u32 = 23;
    const FAMILY_FLAG: u32 = 0x40;
    let mut bolt = spells::SpellTemplate::test_zeroed();
    bolt.id = BOLT;
    bolt.family_name = spells::SPELLFAMILY_SHAMAN;
    bolt.family_flags = u64::from(FAMILY_FLAG);
    bolt.speed = 20.0;
    bolt.effect = [APPLY_AURA, 0, 0];
    bolt.apply_aura = [PERIODIC_TRIGGER_SPELL, 0, 0];
    bolt.effect_trigger_spell = [905_150, 0, 0];
    bolt.amplitude = [4_000, 0, 0];
    bolt.implicit_target_a = [spells::TARGET_UNIT, 0, 0];
    let mut quickening = spells::SpellTemplate::test_zeroed();
    quickening.id = QUICKENING;
    quickening.family_name = spells::SPELLFAMILY_SHAMAN;
    quickening.apply_aura[0] = crate::auras::AURA_ADD_FLAT_MODIFIER;
    quickening.misc_value[0] = i32::try_from(spells::SPELLMOD_ACTIVATION_TIME).expect("op fits");
    quickening.item_type = [FAMILY_FLAG, 0, 0];
    let mut fixture = TestMap::new().with_spells([bolt, quickening.clone()]);
    let relay = fixture.spawn_creature(|creature| creature.faction = 35);
    let ally = fixture.spawn_creature(|creature| {
        creature.faction = 35;
        creature.position.x += 20.0;
    });
    let shaman = fixture.spawn_player(|_| {});
    fixture.map().sim.aura.book.apply_passive(
        shaman,
        &quickening,
        [
            (
                crate::auras::AURA_ADD_FLAT_MODIFIER,
                (-2_000_i32).cast_unsigned(),
            ),
            (0, 0),
            (0, 0),
        ],
        std::time::Instant::now(),
        None,
        None,
    );
    let period = |fixture: &mut TestMap| {
        fixture
            .map()
            .sim
            .aura
            .book
            .of(ally)
            .iter()
            .find(|aura| aura.spell == BOLT)
            .and_then(|aura| aura.periodic.first().map(|entry| entry.3))
    };

    cast_state::mark_next_cast_at_unit(fixture.map());
    fixture.map().cast_triggered_for(relay, BOLT, ally, shaman);
    assert_eq!(period(&mut fixture), None, "the bolt is still in flight");
    fixture
        .map()
        .land_traveling_spells(Instant::now() + Duration::from_secs(5));
    assert_eq!(
        period(&mut fixture),
        Some(Duration::from_secs(2)),
        "the landed bolt is the shaman's, and takes his modifier"
    );
}
