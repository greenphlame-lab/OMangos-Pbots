//! A gameobject as a spell's caster: `GameObject::CastSpell` with `TRIGGERED_NONE` (the object's
//! `Spell::CheckCast` / `Spell::Prepare` pipeline) and with `TRIGGERED_OLD_TRIGGERED` (every scripted
//! object cast), and the empty caster guid both announce.

use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use super::cast_state;
use super::harness::TestMap;
use super::{Entity, Outgoing};
use crate::scripts::MapEffect;
use crate::spells::SpellTemplate;

/// `GAMEOBJECT_TYPE_BUTTON`.
const GO_TYPE_BUTTON: u8 = 1;
/// `GAMEOBJECT_TYPE_TRAP`.
const GO_TYPE_TRAP: u8 = 6;
/// `GAMEOBJECT_TYPE_FLAGSTAND`.
const GO_TYPE_FLAGSTAND: u8 = 24;
/// The instant (0 ms) `SpellCastTimes.dbc` row.
const CAST_INSTANT: u32 = 1;
/// A 3-second `SpellCastTimes.dbc` row.
const CAST_3S: u32 = 16;
/// `SpellRange.dbc` row 1, "Self Only" (0 yd).
const RANGE_SELF: u32 = 1;
/// `SpellRange.dbc` row 13, "Anywhere" (50,000 yd).
const RANGE_ANYWHERE: u32 = 13;
/// `SpellRadius.dbc` row 9, 20 yd.
const RADIUS_20: u32 = 9;
/// `SpellRadius.dbc` row 10, 30 yd.
const RADIUS_30: u32 = 10;
/// `UNIT_FLAG_UNTARGETABLE`.
const UNIT_FLAG_UNTARGETABLE: u32 = 0x0001_0000;

/// The Warsong Gulch Silverwing Flag stand (`gameobject_template` 179830): type 24 FLAGSTAND,
/// faction 1314, `data1` (`flagstand.pickupSpell`) 23383.
const SILVERWING_FLAG: u32 = 179_830;
/// Alliance Flag Click (23383) — the flag stand's pickup spell, which `GameObject::Use` has the
/// stand itself cast at the user with `triggeredFlags = 0`.
const ALLIANCE_FLAG_CLICK: u32 = 23_383;
/// The Dire Maul Bell of Dethmoora (`gameobject_template` 179674): type 1 BUTTON, faction 35.
const BELL_OF_DETHMOORA: u32 = 179_674;
/// Ritual Bell Aura (23117), the bell's six-second pulse.
const RITUAL_BELL_AURA: u32 = 23_117;
/// The Blackwing Lair Suppression Device (`gameobject_template` 179784): type 6 TRAP, faction 14,
/// `data3` 22247.
const SUPPRESSION_DEVICE: u32 = 179_784;
/// Suppression Aura (22247), the device's pulse.
const SUPPRESSION_AURA: u32 = 22_247;

/// Alliance Flag Click, transcribed from `spell_template` 23383: an instant, anywhere-range
/// `SPELL_EFFECT_DUMMY` on `TARGET_UNIT` (25) with no spell visual.
fn alliance_flag_click() -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = ALLIANCE_FLAG_CLICK;
    spell.casting_time_index = CAST_INSTANT;
    spell.range_index = RANGE_ANYWHERE;
    spell.effect = [3, 0, 0];
    spell.implicit_target_a = [25, 0, 0];
    spell.attributes = 0x0000_0100;
    spell.attributes_ex2 = 0x0000_0004;
    spell.spell_visual = 0;
    spell
}

/// Ritual Bell Aura, transcribed from `spell_template` 23117: an instant self-range
/// `SPELL_EFFECT_HEAL` (10, base points 149) and `SPELL_EFFECT_ENERGIZE` (30), both on
/// `TARGET_LOCATION_CASTER_SRC` (22) / `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC` (30) over a 30-yd
/// radius, school 5, spell visual 3542.
fn ritual_bell_aura() -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = RITUAL_BELL_AURA;
    spell.casting_time_index = CAST_INSTANT;
    spell.range_index = RANGE_SELF;
    spell.school = 5;
    spell.effect = [10, 30, 0];
    spell.implicit_target_a = [22, 22, 0];
    spell.implicit_target_b = [30, 30, 0];
    spell.radius_index = [RADIUS_30, RADIUS_30, 0];
    spell.base_points = [149, 0, 0];
    spell.spell_visual = 3542;
    spell
}

/// Suppression Aura, transcribed from `spell_template` 22247: an instant self-range triple
/// `SPELL_EFFECT_APPLY_AURA` (33 `MOD_DECREASE_SPEED` at -81 on effect 0) on
/// `TARGET_LOCATION_CASTER_SRC`-family 18 / `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` (16) over a
/// 20-yd radius, school 2, spell visual 6459.
fn suppression_aura() -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = SUPPRESSION_AURA;
    spell.casting_time_index = CAST_INSTANT;
    spell.range_index = RANGE_SELF;
    spell.school = 2;
    spell.effect = [6, 6, 6];
    spell.apply_aura = [33, 138, 0];
    spell.implicit_target_a = [18, 18, 18];
    spell.implicit_target_b = [16, 16, 16];
    spell.radius_index = [RADIUS_20, RADIUS_20, RADIUS_20];
    spell.base_points = [-81, 0, 0];
    spell.spell_visual = 6459;
    spell
}

/// The DBC rows the three spells read.
fn fixture(spells: impl IntoIterator<Item = SpellTemplate>) -> TestMap {
    TestMap::new().with_spells(spells).with_dbc(|dbc| {
        dbc.push_spell_cast_time(CAST_3S, 3000);
        dbc.push_spell_range(RANGE_SELF, 0.0, 0.0);
        dbc.push_spell_range(RANGE_ANYWHERE, 0.0, 50_000.0);
        dbc.push_spell_radius(RADIUS_20, 20.0);
        dbc.push_spell_radius(RADIUS_30, 30.0);
    })
}

/// An object of `entry`, `go_type` and `faction` at the origin.
fn object(fixture: &mut TestMap, entry: u32, go_type: u8, faction: u32) -> ObjectGuid {
    fixture.spawn_gameobject(|object| {
        object.entry = entry;
        object.go_type = go_type;
        object.faction = faction;
    })
}

/// A level-60 player five yards from the origin.
fn player_nearby(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.level = 60;
        player.position.x = 5.0;
    })
}

/// One decoded `SMSG_SPELL_START` / `SMSG_SPELL_GO` head: the packed cast source, the packed
/// caster, the spell id and the cast flags.
#[derive(Debug, PartialEq, Eq)]
struct CastHead {
    source: u64,
    caster: u64,
    spell: u32,
    flags: u16,
}

/// Reads one packed guid off the front of `body`.
fn packed_guid(body: &[u8]) -> Option<(u64, &[u8])> {
    let (&mask, mut rest) = body.split_first()?;
    let mut raw = [0_u8; 8];
    for (bit, byte) in raw.iter_mut().enumerate() {
        if mask & (1 << bit) != 0 {
            let (&value, tail) = rest.split_first()?;
            *byte = value;
            rest = tail;
        }
    }
    Some((u64::from_le_bytes(raw), rest))
}

/// The heads of every `opcode` packet `observer` was sent since the last drain.
fn heads(fixture: &mut TestMap, observer: ObjectGuid, opcode: wire::ServerOpcode) -> Vec<CastHead> {
    fixture
        .drain_packets(observer)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode: sent, body } if sent == opcode => {
                let (source, rest) = packed_guid(&body)?;
                let (caster, rest) = packed_guid(rest)?;
                let spell = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?);
                let flags = u16::from_le_bytes(rest.get(4..6)?.try_into().ok()?);
                Some(CastHead {
                    source,
                    caster,
                    spell,
                    flags,
                })
            }
            _ => None,
        })
        .collect()
}

/// Every opcode `observer` was sent since the last drain.
fn opcodes(fixture: &mut TestMap, observer: ObjectGuid) -> Vec<wire::ServerOpcode> {
    fixture.sent_opcodes(observer)
}

/// The flag stand's pickup cast is the object's own untriggered cast: `Spell::Prepare` announces it
/// with `SMSG_SPELL_START` — the stand's guid leading, the caster slot EMPTY — before it lands, and
/// its `SMSG_SPELL_GO` names the stand the same way.
///
/// Live: `gameobject_template` 179830 (Silverwing Flag, FLAGSTAND, `data1` 23383), `spell_template`
/// 23383 (Alliance Flag Click).
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (FLAGSTAND, :1966-1969;
/// `new Spell(this, …, triggeredFlags = 0)`, :2026) → classic/src/game/Spells/Spell.cpp
/// `Spell::Prepare` (:3067-3076), `Spell::SendSpellStart` (:3916-3925), `Spell::SendSpellGo`
/// (:3962-3972)
#[tokio::test]
async fn a_flag_stands_untriggered_click_is_announced_from_the_stand() {
    let mut fixture = fixture([alliance_flag_click()]);
    let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 1314);
    let player = player_nearby(&mut fixture);
    let _ = fixture.drain_packets(player);

    fixture
        .map()
        .cast_untriggered(stand, ALLIANCE_FLAG_CLICK, player);

    let packets = fixture.drain_packets(player);
    let start_at = packets.iter().position(|packet| {
        matches!(packet, Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_START)
    });
    let go_at = packets.iter().position(|packet| {
        matches!(packet, Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_GO)
    });
    assert!(
        start_at.is_some(),
        "an object's untriggered cast is announced with SMSG_SPELL_START"
    );
    assert!(go_at.is_some(), "and goes off at once: it is an instant");
    assert!(start_at < go_at, "the start precedes the landing");
    for packet in packets {
        if let Outgoing::Packet { opcode, body } = packet
            && (opcode == wire::opcodes::SMSG_SPELL_START || opcode == wire::opcodes::SMSG_SPELL_GO)
        {
            let (source, rest) = packed_guid(&body).expect("a cast source");
            let (caster, _) = packed_guid(rest).expect("a caster slot");
            assert_eq!(source, stand.raw(), "the stand leads the packet");
            assert_eq!(caster, 0, "and the caster slot is empty for a gameobject");
        }
    }
}

/// `CheckCast` vets the object's untriggered cast before anything is announced: an untargetable
/// user is `SPELL_FAILED_BAD_TARGETS`, so no `SMSG_SPELL_START`, no `SMSG_SPELL_GO`, and — the true
/// caster being an object — no `SMSG_CAST_RESULT` to anyone.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4906-4907),
/// `Spell::SpellStart` (:3011-3016), `Spell::SendCastResult` (:3819-3830)
#[tokio::test]
async fn an_untargetable_user_refuses_the_objects_untriggered_cast() {
    let mut fixture = fixture([alliance_flag_click()]);
    let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 1314);
    let player = player_nearby(&mut fixture);
    if let Some(Entity::Player(user)) = fixture.map().sim.map.get_mut(player) {
        user.unit_flags |= UNIT_FLAG_UNTARGETABLE;
    }
    let _ = fixture.drain_packets(player);

    assert!(
        !fixture
            .map()
            .begin_gameobject_cast(stand, ALLIANCE_FLAG_CLICK, player, Instant::now()),
        "the cast never starts"
    );
    let sent = opcodes(&mut fixture, player);
    assert!(!sent.contains(&wire::opcodes::SMSG_SPELL_START));
    assert!(!sent.contains(&wire::opcodes::SMSG_SPELL_GO));
    assert!(
        !sent.contains(&crate::update::SMSG_CAST_RESULT),
        "an object's refusal reports to no one"
    );
}

/// An object's untriggered cast with a cast time waits it out: announced with its timer, it lands
/// only when the bar completes, and takes no global cooldown or cast slot of a unit. (No 1.12 row
/// gives an object's untriggered cast a cast time — the flag clicks are instant — so the click is
/// given the 3-second row here.)
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3031-3035, :3065-3076) and
/// `Spell::update` (:3552-3569)
#[tokio::test]
async fn an_objects_timed_untriggered_cast_lands_when_its_bar_completes() {
    let mut timed = alliance_flag_click();
    timed.casting_time_index = CAST_3S;
    timed.spell_visual = 1;
    let mut fixture = fixture([timed]);
    let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 1314);
    let player = player_nearby(&mut fixture);
    let _ = fixture.drain_packets(player);
    let now = Instant::now();

    assert!(
        fixture
            .map()
            .begin_gameobject_cast(stand, ALLIANCE_FLAG_CLICK, player, now)
    );
    let packets = fixture.drain_packets(player);
    let bar_ms = packets.iter().find_map(|packet| match packet {
        Outgoing::Packet { opcode, body } if *opcode == wire::opcodes::SMSG_SPELL_START => {
            let (_, rest) = packed_guid(body)?;
            let (_, rest) = packed_guid(rest)?;
            Some(u32::from_le_bytes(rest.get(6..10)?.try_into().ok()?))
        }
        _ => None,
    });
    assert_eq!(bar_ms, Some(3000), "the start carries the three-second bar");
    assert!(
        !packets.iter().any(|packet| matches!(packet,
            Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_GO)),
        "nothing lands while the bar runs"
    );

    cast_state::finish_casts(fixture.map(), now + Duration::from_millis(2_999));
    assert!(heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO).is_empty());
    cast_state::finish_casts(fixture.map(), now + Duration::from_secs(3));
    assert_eq!(
        heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO),
        vec![CastHead {
            source: stand.raw(),
            caster: 0,
            spell: ALLIANCE_FLAG_CLICK,
            flags: wire::server::spell_cast::CAST_FLAG_UNKNOWN9,
        }],
        "the bar completes and the cast lands, from the stand"
    );
}

/// A despawned object takes its running bar with it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3007-3008, the spell event
/// lives on `m_trueCaster->m_events`)
#[tokio::test]
async fn a_despawned_object_never_finishes_its_bar() {
    // The click made to leave a mark: an inert aura on its target, so a cast that lands anyway
    // shows on the user even with no caster left to announce it.
    let mut timed = alliance_flag_click();
    timed.casting_time_index = CAST_3S;
    timed.spell_visual = 1;
    timed.effect = [6, 0, 0];
    timed.apply_aura = [4, 0, 0];
    let mut fixture = fixture([timed]);
    let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 1314);
    let player = player_nearby(&mut fixture);
    let now = Instant::now();
    assert!(
        fixture
            .map()
            .begin_gameobject_cast(stand, ALLIANCE_FLAG_CLICK, player, now)
    );
    fixture.map().sim.map.remove(stand);
    let _ = fixture.drain_packets(player);

    cast_state::finish_casts(fixture.map(), now + Duration::from_secs(3));
    assert!(heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO).is_empty());
    assert!(
        !fixture
            .map()
            .sim
            .cast
            .object_pending
            .iter()
            .any(|(object, _)| *object == stand)
    );
    assert!(
        !fixture
            .map()
            .sim
            .aura
            .book
            .of(player)
            .iter()
            .any(|aura| aura.spell == ALLIANCE_FLAG_CLICK),
        "nothing of the cast lands on its target"
    );
}

/// The Dire Maul ritual bell's pulse is `TRIGGERED_OLD_TRIGGERED`: it lands at once, and its
/// `SMSG_SPELL_GO` — the bell leading, the caster slot empty — rides `CAST_FLAG_HIDDEN_COMBATLOG`,
/// with no `SMSG_SPELL_START` before it. The player who lit the bell stands in as the cast's unit
/// caster, yet the packet still names the bell as its true caster.
///
/// Live: `gameobject_template` 179674 (Bell of Dethmoora), `spell_template` 23117 (Ritual Bell
/// Aura).
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/dire_maul.cpp`
/// `go_dreadsteed_quest_objects::UpdateAI` (`m_go->CastSpell(target, nullptr, spellId,
/// TRIGGERED_OLD_TRIGGERED)`, :275) → classic/src/game/Spells/Spell.cpp `Spell::Spell`
/// (`m_hideInCombatLog`, :471), `Spell::SendSpellGo` (:3946-3948, :3967-3970 — `m_trueCaster`
/// leads and an empty guid fills the caster slot when it is a gameobject)
#[tokio::test]
async fn the_ritual_bells_pulse_is_a_triggered_object_cast() {
    let mut fixture = fixture([ritual_bell_aura()]);
    let bell = object(&mut fixture, BELL_OF_DETHMOORA, GO_TYPE_BUTTON, 35);
    let player = player_nearby(&mut fixture);
    let _ = fixture.drain_packets(player);

    fixture
        .map()
        .apply_queued_map_effects(vec![MapEffect::GameObjectCastSpellAs {
            object: bell,
            temporary_caster: player,
            spell: RITUAL_BELL_AURA,
        }]);

    let packets = fixture.drain_packets(player);
    assert!(
        !packets.iter().any(|packet| matches!(packet,
            Outgoing::Packet { opcode, .. } if *opcode == wire::opcodes::SMSG_SPELL_START)),
        "a triggered cast is never announced"
    );
    let go = packets
        .iter()
        .find_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if *opcode == wire::opcodes::SMSG_SPELL_GO => {
                let (source, rest) = packed_guid(body)?;
                let (caster, rest) = packed_guid(rest)?;
                Some((
                    source,
                    caster,
                    u16::from_le_bytes(rest.get(4..6)?.try_into().ok()?),
                ))
            }
            _ => None,
        })
        .expect("the pulse lands");
    assert_eq!(go.0, bell.raw(), "the bell leads the packet");
    assert_eq!(go.1, 0, "and the caster slot is empty for a gameobject");
    assert_ne!(
        go.2 & wire::server::spell_cast::CAST_FLAG_HIDDEN_COMBATLOG,
        0,
        "a triggered cast is hidden from the combat log"
    );
}

/// Ritual Candle Aura (23226), the Doomsday Candle's pulse.
const RITUAL_CANDLE_AURA: u32 = 23_226;
/// `SpellDuration.dbc` row 32, the candle aura's.
const DURATION_CANDLE: u32 = 32;

/// Ritual Candle Aura, transcribed from `spell_template` 23226: an instant self-range
/// `SPELL_EFFECT_APPLY_AURA` of `SPELL_AURA_PERIODIC_DAMAGE` (3, base points 249, every 1000 ms)
/// on `TARGET_LOCATION_CASTER_SRC` (22) / `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` (15) over a
/// 30-yd radius, school 2, spell visual 4101.
fn ritual_candle_aura() -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = RITUAL_CANDLE_AURA;
    spell.casting_time_index = CAST_INSTANT;
    spell.range_index = RANGE_SELF;
    spell.duration_index = DURATION_CANDLE;
    spell.school = 2;
    spell.effect = [6, 0, 0];
    spell.apply_aura = [3, 0, 0];
    spell.implicit_target_a = [22, 0, 0];
    spell.implicit_target_b = [15, 0, 0];
    spell.radius_index = [RADIUS_30, 0, 0];
    spell.base_points = [249, 0, 0];
    spell.amplitude = [1000, 0, 0];
    spell.spell_visual = 4101;
    spell
}

/// The Dire Maul ritual objects cast through the player who lit them: `m_go->CastSpell(target,
/// nullptr, …)` passes that player as the TEMPORARY CASTER, with no victim. So the candle's pulse
/// sweeps the PLAYER's enemies around the candle — a creature hostile to the player is struck, and
/// the burning aura is the player's.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/dire_maul.cpp`
/// `go_dreadsteed_quest_objects::UpdateAI` (:271-275) → classic/src/game/Entities/GameObject.cpp
/// `GameObject::CastSpell` (:2656-2657 — `new Spell(this, …)`, `SetFakeCaster(temporaryCaster)`)
#[tokio::test]
async fn the_ritual_candle_burns_the_players_enemies_as_the_player() {
    /// A creature faction hostile to a human player.
    const HOSTILE_FACTION: u32 = 21;
    let mut fixture = fixture([ritual_candle_aura()]).with_dbc(|dbc| {
        dbc.spell_durations
            .rows
            .push(wow_dbc::vanilla_tables::spell_duration::SpellDurationRow {
                id: wow_dbc::vanilla_tables::spell_duration::SpellDurationKey::new(DURATION_CANDLE),
                duration: 6_000,
                duration_per_level: 0,
                max_duration: 6_000,
            });
    });
    let candle = object(&mut fixture, 179_673, GO_TYPE_BUTTON, 35);
    let player = fixture.spawn_player(|player| {
        player.level = 60;
        player.race = 1;
        player.position.x = 5.0;
    });
    let mob = fixture.spawn_creature(|creature| {
        creature.level = 60;
        creature.faction = HOSTILE_FACTION;
        creature.max_health = 50_000;
        creature.health = 50_000;
        creature.position.x = 3.0;
    });

    fixture
        .map()
        .apply_queued_map_effects(vec![MapEffect::GameObjectCastSpellAs {
            object: candle,
            temporary_caster: player,
            spell: RITUAL_CANDLE_AURA,
        }]);

    let burn = fixture
        .map()
        .sim
        .aura
        .book
        .of(mob)
        .iter()
        .find(|aura| aura.spell == RITUAL_CANDLE_AURA)
        .map(|aura| aura.caster);
    assert_eq!(
        burn,
        Some(player),
        "the player's enemy burns, and the burn is the player's"
    );
}

/// The Suppression Device's pulse is triggered too, and an object never casts a channeled spell:
/// `GameObject::CastSpell` refuses one before building the `Spell`.
///
/// Live: `gameobject_template` 179784 (Suppression Device, TRAP, `data3` 22247), `spell_template`
/// 22247 (Suppression Aura).
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackwing_lair/blackwing_lair.cpp`
/// `go_ai_suppression` (`m_go->CastSpell(nullptr, nullptr, trap.spellId,
/// TRIGGERED_OLD_TRIGGERED)`, :771); classic/src/game/Entities/GameObject.cpp
/// `GameObject::CastSpell` (:2638-2642)
#[tokio::test]
async fn the_suppression_pulse_is_triggered_and_a_channel_is_refused() {
    /// `SPELL_ATTR_EX_IS_CHANNELED`.
    const SPELL_ATTR_EX_IS_CHANNELED: u32 = 0x0000_0004;
    let mut channeled = suppression_aura();
    channeled.attributes_ex |= SPELL_ATTR_EX_IS_CHANNELED;
    for (spell, lands) in [(suppression_aura(), true), (channeled, false)] {
        let mut fixture = fixture([spell]);
        let device = object(&mut fixture, SUPPRESSION_DEVICE, GO_TYPE_TRAP, 14);
        let player = player_nearby(&mut fixture);
        let _ = fixture.drain_packets(player);
        assert_eq!(
            fixture
                .map()
                .gameobject_cast_triggered(device, SUPPRESSION_AURA, device),
            lands
        );
        let landed = heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO);
        if lands {
            assert_eq!(
                landed,
                vec![CastHead {
                    source: device.raw(),
                    caster: 0,
                    spell: SUPPRESSION_AURA,
                    flags: wire::server::spell_cast::CAST_FLAG_UNKNOWN9
                        | wire::server::spell_cast::CAST_FLAG_HIDDEN_COMBATLOG,
                }]
            );
        } else {
            assert!(
                landed.is_empty(),
                "a channeled spell is never cast by an object"
            );
        }
    }
}

/// An object has no pet and belongs to no group: its untriggered cast of a spell aimed at the
/// caster's pet, or at a party or raid member, is refused — where upstream dereferences the absent
/// unit caster. `UPSTREAM_BUGS.md` (A gameobject's untriggered cast checks a pet or group target
/// through its absent unit caster).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5055-5089)
#[tokio::test]
async fn an_objects_cast_at_a_pet_or_party_target_is_refused() {
    // `TARGET_UNIT_CASTER_PET`, `TARGET_UNIT_PARTY`, `TARGET_UNIT_RAID`.
    for mode in [5, 35, 57] {
        let mut aimed = alliance_flag_click();
        aimed.implicit_target_a = [mode, 0, 0];
        let mut fixture = fixture([aimed]);
        let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 35);
        let player = player_nearby(&mut fixture);
        assert!(
            !fixture.map().begin_gameobject_cast(
                stand,
                ALLIANCE_FLAG_CLICK,
                player,
                Instant::now()
            ),
            "target mode {mode} is refused for an object caster"
        );
    }
}

/// A stamina buff (`SPELL_AURA_MOD_STAT`, misc 2) on `TARGET_UNIT` (25), instant and
/// anywhere-range, worth `points + 1`, in one priest-family rank chain.
fn stamina_buff(id: u32, points: i32) -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = id;
    spell.casting_time_index = CAST_INSTANT;
    spell.range_index = RANGE_ANYWHERE;
    spell.effect = [6, 0, 0];
    spell.apply_aura = [29, 0, 0];
    spell.misc_value = [2, 0, 0];
    spell.implicit_target_a = [25, 0, 0];
    spell.base_points = [points, 0, 0];
    spell.base_dice = [1, 0, 0];
    spell.family_name = 6;
    spell.family_flags = 0x8;
    spell
}

/// "Check if more powerful spell applied on target" for an object's untriggered cast: a lower rank
/// bounces off the higher rank its target wears and never starts; with no unit caster the
/// similar-strength test answers "not stronger", so a STRONGER copy of the same spell from a player
/// does not refuse the object's weaker one.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:4952-4994) over
/// classic/src/game/Spells/SpellMgr.h `IsSimilarExistingAuraStronger` (:1604, `if (!caster ...)
/// return false`)
#[tokio::test]
async fn an_objects_lower_rank_buff_bounces_off_a_higher_rank() {
    const RANK_1: u32 = 90_101;
    const RANK_2: u32 = 90_102;
    let mut map = fixture([stamina_buff(RANK_1, 2), stamina_buff(RANK_2, 7)]);
    let mut store = crate::spells::SpellStore::from_templates([
        stamina_buff(RANK_1, 2),
        stamina_buff(RANK_2, 7),
    ]);
    store.augment_chains([(RANK_1, RANK_2)].into_iter());
    map.map().sim.spell_store = std::sync::Arc::new(store);
    let bell = object(&mut map, BELL_OF_DETHMOORA, GO_TYPE_BUTTON, 35);
    let player = player_nearby(&mut map);
    cast_state::execute_cast(map.map(), player, RANK_2, player, 0, None, None, true);
    let wears = |map: &mut TestMap, spell: u32| {
        map.map()
            .sim
            .aura
            .book
            .of(player)
            .iter()
            .any(|aura| aura.spell == spell)
    };
    assert!(wears(&mut map, RANK_2), "rank 2 holds");

    assert!(
        !map.map()
            .begin_gameobject_cast(bell, RANK_1, player, Instant::now()),
        "rank 1 bounces off rank 2"
    );
    assert!(!wears(&mut map, RANK_1));

    // A stronger copy of the SAME spell (no rank between them) does not bounce an object's cast.
    let mut map = fixture([stamina_buff(RANK_1, 2)]);
    let bell = object(&mut map, BELL_OF_DETHMOORA, GO_TYPE_BUTTON, 35);
    let player = player_nearby(&mut map);
    map.map()
        .sim
        .pending_custom_base_points
        .insert((player, RANK_1), [Some(40), None, None]);
    cast_state::execute_cast(map.map(), player, RANK_1, player, 0, None, None, true);
    map.map()
        .sim
        .pending_custom_base_points
        .remove(&(player, RANK_1));
    assert!(
        map.map()
            .begin_gameobject_cast(bell, RANK_1, player, Instant::now()),
        "an object's cast is weighed by rank alone"
    );
}

/// An object has no current-spell slot: a second timed cast started while the first bar runs is a
/// `Spell` event of its own, announced and waited out beside the first, and both land, each when
/// its own bar completes. (No 1.12 row reaches this; the click is given the 3-second row.)
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Prepare` (:3074-3087, no
/// `SetCurrentCastedSpell` for an object), `Spell::SpellStart` (:3007-3008, one event per `Spell`)
#[tokio::test]
async fn an_object_runs_two_timed_casts_side_by_side() {
    let mut timed = alliance_flag_click();
    timed.casting_time_index = CAST_3S;
    timed.spell_visual = 1;
    let mut fixture = fixture([timed]);
    let stand = object(&mut fixture, SILVERWING_FLAG, GO_TYPE_FLAGSTAND, 1314);
    let player = player_nearby(&mut fixture);
    let _ = fixture.drain_packets(player);
    let now = Instant::now();
    let later = now + Duration::from_secs(1);

    assert!(
        fixture
            .map()
            .begin_gameobject_cast(stand, ALLIANCE_FLAG_CLICK, player, now)
    );
    assert!(
        fixture
            .map()
            .begin_gameobject_cast(stand, ALLIANCE_FLAG_CLICK, player, later),
        "the second bar starts beside the first"
    );
    assert_eq!(
        heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_START).len(),
        2
    );

    cast_state::finish_casts(fixture.map(), now + Duration::from_secs(3));
    assert_eq!(
        heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO).len(),
        1,
        "the first bar lands on time"
    );
    cast_state::finish_casts(fixture.map(), later + Duration::from_secs(3));
    assert_eq!(
        heads(&mut fixture, player, wire::opcodes::SMSG_SPELL_GO).len(),
        1,
        "and the second on its own"
    );
}
