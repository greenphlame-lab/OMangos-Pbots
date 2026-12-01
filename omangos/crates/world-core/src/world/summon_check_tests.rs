//! `Spell::CheckCast`'s `SPELL_EFFECT_SUMMON_PLAYER` arm on the caster's map task: the rungs it
//! answers itself, and the cast it holds — unpaid and unstarted — on the registry's verdict.

use shared::ObjectGuid;

use super::cast_state::{self, begin_cast};
use super::harness::TestMap;
use super::{MapCommand, Outgoing, WorldCommand};
use crate::spells::{CastFailure as Reason, SpellTemplate};

/// Ritual of Summoning Effect's shape: one `SPELL_EFFECT_SUMMON_PLAYER`, here instant and costing
/// mana so a cast that went off is visible on the caster's pool.
const SUMMON: u32 = 7720;
/// `SPELL_EFFECT_SUMMON_PLAYER`.
const EFFECT_SUMMON_PLAYER: i32 = 85;
/// A dungeon's `Map.dbc` id and `InstanceType` (`MAP_INSTANCE`).
const SCHOLOMANCE: u32 = 289;
const MAP_INSTANCE: u8 = 1;

fn summon_spell() -> SpellTemplate {
    let mut spell = SpellTemplate::test_zeroed();
    spell.id = SUMMON;
    spell.effect = [EFFECT_SUMMON_PLAYER, 0, 0];
    spell.power_type = 0;
    spell.mana_cost = 100;
    spell
}

/// The `SpellCastResult` bytes of every `SMSG_CAST_RESULT` failure `player` was sent.
fn failures(fixture: &mut TestMap, player: ObjectGuid) -> Vec<u8> {
    fixture
        .drain_packets(player)
        .into_iter()
        .filter_map(|packet| match packet {
            Outgoing::Packet { opcode, body } if opcode == crate::update::SMSG_CAST_RESULT => {
                body.get(5).copied()
            }
            _ => None,
        })
        .collect()
}

fn mana(fixture: &mut TestMap, who: ObjectGuid) -> u32 {
    match fixture.map().sim.map.get(who) {
        Some(super::Entity::Player(player)) => player.power,
        _ => 0,
    }
}

fn warlock(fixture: &mut TestMap) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.class = 9;
        player.spells.push(SUMMON);
        player.power = 1000;
        player.max_power = 1000;
    })
}

/// A summon check the map asked the registry for: `(caster, map, summonee)`.
type SummonRequest = (ObjectGuid, u32, ObjectGuid);
/// Where the registry's verdict on it goes.
type VerdictReply = tokio::sync::oneshot::Sender<Option<Reason>>;

/// The summon checks requested of the registry since the last drain: `(caster, map, summonee)`
/// and the reply channel.
fn summon_checks(fixture: &mut TestMap) -> Vec<(SummonRequest, VerdictReply)> {
    fixture
        .drain_world_commands()
        .into_iter()
        .filter_map(|command| match command {
            WorldCommand::SummonPlayerCheck {
                caster,
                map,
                target,
                reply,
            } => Some(((caster, map, target), reply)),
            _ => None,
        })
        .collect()
}

/// Waits for the registry's verdict to come back to the map and hands it to the map.
async fn deliver_verdict(fixture: &mut TestMap) {
    for _ in 0..16 {
        tokio::task::yield_now().await;
        for command in fixture.drain_self_commands() {
            if let MapCommand::SummonPlayerVerdict {
                caster,
                spell,
                target,
                verdict,
            } = command
            {
                fixture
                    .map()
                    .finish_summon_player_check(caster, spell, target, verdict);
                return;
            }
        }
    }
    panic!("the verdict never came back to the map");
}

/// Out in the world, the arm is answered on the caster's own task when the summonee stands on it:
/// a caster with no selection, a caster selecting himself, and a summonee outside the caster's
/// group are each refused `BAD_TARGETS` before anything is paid; a grouped summonee is offered
/// the summon. The registry is never asked.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5698-5709)
#[tokio::test]
async fn a_summon_needs_a_selected_group_member() {
    let mut fixture = TestMap::new().with_spells([summon_spell()]);
    let caster = warlock(&mut fixture);
    let friend = fixture.spawn_player(|_| {});
    let _ = fixture.drain_packets(caster);
    let offered = |fixture: &mut TestMap| fixture.map().sim.summons.pending.contains_key(&friend);

    for selection in [None, Some(caster), Some(friend)] {
        match selection {
            Some(selected) => fixture.map().sim.selections.insert(caster, selected),
            None => fixture.map().sim.selections.remove(&caster),
        };
        assert!(!begin_cast(
            fixture.map(),
            caster,
            SUMMON,
            Some(friend),
            None,
            None,
            None
        ));
        assert_eq!(
            failures(&mut fixture, caster),
            vec![Reason::BAD_TARGETS.get()],
            "{selection:?}"
        );
        assert_eq!(mana(&mut fixture, caster), 1000, "nothing is paid");
        assert!(!offered(&mut fixture));
    }

    fixture
        .map()
        .sim
        .group_rosters
        .insert(caster, vec![caster, friend]);
    fixture
        .map()
        .sim
        .group_rosters
        .insert(friend, vec![caster, friend]);
    assert!(begin_cast(
        fixture.map(),
        caster,
        SUMMON,
        Some(friend),
        None,
        None,
        None
    ));
    assert!(
        offered(&mut fixture),
        "a grouped summonee is offered the summon"
    );
    assert!(
        summon_checks(&mut fixture).is_empty(),
        "the caster's own task answered"
    );
}

/// A summon cast from inside a dungeon is the registry's to judge (the summonee's level against
/// the instance's band, their binds, the entrance's lock ladder): the cast is held — no cast
/// result, no mana, no offer — until the verdict comes back. A refusal fails it with the arm's
/// reason; an admission runs it then.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5711-5735)
#[tokio::test]
async fn a_summon_into_a_dungeon_waits_for_the_registry() {
    let mut fixture = TestMap::new()
        .with_map_id(SCHOLOMANCE, 1)
        .with_dbc(|dbc| dbc.push_map(SCHOLOMANCE, MAP_INSTANCE, false))
        .with_spells([summon_spell()]);
    let caster = warlock(&mut fixture);
    // The summonee is outside, on another task.
    let summonee = ObjectGuid::from_raw(0x0000_0000_0000_7777);
    fixture.map().sim.selections.insert(caster, summonee);
    let _ = fixture.drain_packets(caster);

    for (verdict, goes_off) in [(Some(Reason::LOWLEVEL), false), (None, true)] {
        assert!(!begin_cast(
            fixture.map(),
            caster,
            SUMMON,
            Some(summonee),
            None,
            None,
            None
        ));
        assert!(failures(&mut fixture, caster).is_empty(), "no result yet");
        assert_eq!(mana(&mut fixture, caster), 1000, "nothing paid yet");
        let mut asked = summon_checks(&mut fixture);
        assert_eq!(asked.len(), 1, "the registry is asked once");
        let (request, reply) = asked.remove(0);
        assert_eq!(request, (caster, SCHOLOMANCE, summonee));
        let _ = reply.send(verdict);
        deliver_verdict(&mut fixture).await;

        let offer_sent = fixture.drain_world_commands().into_iter().any(|command| {
            matches!(command, WorldCommand::OfferSummon { target, .. } if target == summonee)
        });
        assert_eq!(offer_sent, goes_off, "{verdict:?}");
        if goes_off {
            assert_eq!(mana(&mut fixture, caster), 900, "the admitted cast is paid");
            assert!(failures(&mut fixture, caster).is_empty());
        } else {
            assert_eq!(
                failures(&mut fixture, caster),
                vec![Reason::LOWLEVEL.get()],
                "the refusal is the cast's result"
            );
            assert_eq!(mana(&mut fixture, caster), 1000);
        }
        assert!(
            fixture.map().sim.cast.summon_checks.is_empty(),
            "no grant outlives its cast"
        );
    }
}

/// The ritual's own summon is a triggered cast (`GameObject::TriggerSummoningRitual`), and its
/// `CheckCast(true)` runs the same arm: held on the registry from inside a dungeon, then run.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::TriggerSummoningRitual`
/// (:2508) → classic/src/game/Spells/Spell.cpp `Spell::SpellStart` (:3011-3016) →
/// `Spell::CheckCast` (:5698-5736)
#[tokio::test]
async fn a_triggered_summon_into_a_dungeon_waits_for_the_registry() {
    let mut fixture = TestMap::new()
        .with_map_id(SCHOLOMANCE, 1)
        .with_dbc(|dbc| dbc.push_map(SCHOLOMANCE, MAP_INSTANCE, false))
        .with_spells([summon_spell()]);
    let caster = warlock(&mut fixture);
    let summonee = ObjectGuid::from_raw(0x0000_0000_0000_7777);
    fixture.map().sim.selections.insert(caster, summonee);
    let _ = fixture.drain_packets(caster);

    assert!(!cast_state::execute_cast_reporting(
        fixture.map(),
        caster,
        SUMMON,
        summonee,
        0,
        None,
        None,
        true
    ));
    assert!(
        failures(&mut fixture, caster).is_empty(),
        "held, not refused"
    );
    let mut asked = summon_checks(&mut fixture);
    assert_eq!(asked.len(), 1);
    let (_, reply) = asked.remove(0);
    let _ = reply.send(None);
    deliver_verdict(&mut fixture).await;
    assert!(
        fixture.drain_world_commands().into_iter().any(|command| {
            matches!(command, WorldCommand::OfferSummon { target, .. } if target == summonee)
        }),
        "the admitted summon is offered"
    );
}

/// Only a player summons: a creature's cast of a summon-player spell is `BAD_TARGETS`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (:5700-5701)
#[tokio::test]
async fn a_creature_cannot_summon_a_player() {
    let mut spell = summon_spell();
    spell.mana_cost = 0;
    let mut fixture = TestMap::new().with_spells([spell]);
    let mob = fixture.spawn_creature(|_| {});
    let player = fixture.spawn_player(|_| {});
    let now = tokio::time::Instant::now();
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(mob, SUMMON, player, now, false, false),
        Err(Reason::BAD_TARGETS)
    );
    assert!(!fixture.map().sim.summons.pending.contains_key(&player));
}

/// A held creature-path summon re-runs with the trigger flags it was cast with: a
/// `TRIGGERED_IGNORE_CURRENT_CASTED_SPELL` cast takes no cast slot, so when the registry admits it
/// the re-run goes off beside the caster's running cast instead of being refused
/// `SPELL_FAILED_SPELL_IN_PROGRESS`, and the running cast stays on its bar.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:469, `m_ignoreConcurrentCasts`
/// lives on the `Spell` the check re-runs), `Spell::Prepare` (:3072)
#[tokio::test]
async fn a_held_summon_reruns_with_its_ignore_current_casted_spell_flag() {
    /// A 3-second self-cast the caster is busy with.
    const MEDITATE: u32 = 7721;
    /// A 3-second `SpellCastTimes.dbc` row.
    const CAST_3S: u32 = 16;
    let mut meditate = SpellTemplate::test_zeroed();
    meditate.id = MEDITATE;
    meditate.effect = [3, 0, 0];
    meditate.implicit_target_a = [1, 0, 0];
    meditate.casting_time_index = CAST_3S;
    let mut fixture = TestMap::new()
        .with_map_id(SCHOLOMANCE, 1)
        .with_dbc(|dbc| {
            dbc.push_map(SCHOLOMANCE, MAP_INSTANCE, false);
            dbc.push_spell_cast_time(CAST_3S, 3000);
        })
        .with_spells([summon_spell(), meditate]);
    let caster = warlock(&mut fixture);
    let summonee = ObjectGuid::from_raw(0x0000_0000_0000_7777);
    fixture.map().sim.selections.insert(caster, summonee);
    let now = tokio::time::Instant::now();
    fixture
        .map()
        .start_creature_cast(caster, MEDITATE, caster, now, false, false)
        .expect("the caster starts its 3-second cast");
    let _ = fixture.drain_packets(caster);

    fixture.map().sim.cast.next_ignore_current_cast = true;
    cast_state::mark_next_cast_untargeted(fixture.map());
    assert_eq!(
        fixture
            .map()
            .start_creature_cast(caster, SUMMON, caster, now, false, false),
        Ok(()),
        "the summon is held on the registry"
    );
    let mut asked = summon_checks(&mut fixture);
    assert_eq!(asked.len(), 1);
    let (_, reply) = asked.remove(0);
    let _ = reply.send(None);
    deliver_verdict(&mut fixture).await;

    let sent = fixture.drain_packets(caster);
    assert!(
        !sent
            .iter()
            .any(|packet| matches!(packet, Outgoing::Packet { opcode, body }
            if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2))),
        "the re-run is not refused SPELL_IN_PROGRESS"
    );
    assert!(
        sent.iter()
            .any(|packet| matches!(packet, Outgoing::Packet { opcode, body }
            if *opcode == wire::opcodes::SMSG_SPELL_START
                && body.windows(4).any(|word| word == SUMMON.to_le_bytes()))),
        "the admitted summon goes off"
    );
    assert_eq!(
        fixture
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|cast| cast.spell),
        Some(MEDITATE),
        "the running cast keeps its bar"
    );
}

/// A held summon re-runs with the spell it was cast from (`triggeredBy`): the trigger parent lives
/// on the `Spell` the summon arm holds, so the admitted re-run — a client cast or a creature-path
/// one — starts its bar still naming it, and its landing is handed it back.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Spell` (:396, `m_triggeredBySpellInfo`),
/// the `Spell` `Spell::CheckCast` (:5698-5736) holds
#[tokio::test]
async fn a_held_summon_reruns_with_its_trigger_parent() {
    /// The spell the summon is cast from.
    const PARENT: u32 = 7722;
    /// A 3-second `SpellCastTimes.dbc` row.
    const CAST_3S: u32 = 16;
    let mut timed = summon_spell();
    timed.casting_time_index = CAST_3S;
    let mut fixture = TestMap::new()
        .with_map_id(SCHOLOMANCE, 1)
        .with_dbc(|dbc| {
            dbc.push_map(SCHOLOMANCE, MAP_INSTANCE, false);
            dbc.push_spell_cast_time(CAST_3S, 3000);
        })
        .with_spells([timed]);
    let summonee = ObjectGuid::from_raw(0x0000_0000_0000_7777);
    let client = warlock(&mut fixture);
    let scripted = warlock(&mut fixture);
    let now = tokio::time::Instant::now();

    for caster in [client, scripted] {
        fixture.map().sim.selections.insert(caster, summonee);
        fixture.map().sim.cast.next_triggered_by = Some(PARENT);
        if caster == client {
            assert!(!begin_cast(
                fixture.map(),
                caster,
                SUMMON,
                Some(summonee),
                None,
                None,
                None
            ));
        } else {
            cast_state::mark_next_cast_untargeted(fixture.map());
            assert_eq!(
                fixture
                    .map()
                    .start_creature_cast(caster, SUMMON, caster, now, false, false),
                Ok(()),
                "the creature-path summon is held on the registry"
            );
        }
        let mut asked = summon_checks(&mut fixture);
        assert_eq!(asked.len(), 1);
        let (_, reply) = asked.remove(0);
        let _ = reply.send(None);
        deliver_verdict(&mut fixture).await;

        assert_eq!(
            fixture
                .map()
                .sim
                .cast
                .pending
                .get(&caster)
                .map(|cast| (cast.spell, cast.triggered_by)),
            Some((SUMMON, Some(PARENT))),
            "the re-run's bar still names the spell it was cast from"
        );
    }
}
