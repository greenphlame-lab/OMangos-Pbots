//! Duel-setup opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The duel-request / accept / cancel handlers a player runs off the opcode path (the
//! `SPELL_EFFECT_DUEL` challenge, `CMSG_DUEL_ACCEPTED`, `CMSG_DUEL_CANCELLED`) — never on the 20 Hz
//! tick. Grouped here as module free functions over `&mut MapState` (the proven free-fn relocation
//! pattern); the duel *state* types live in [`interaction_state`](super::interaction_state), and the
//! cross-cutting/tick-coupled duel core (`duel_of`, `duel_complete`, `in_duel_with`, `tick_duels`)
//! stays on `MapState`. Byte-identical bodies, doc comments, and `upstream:` provenance tags carried
//! unchanged.

use std::collections::HashMap;

use shared::ObjectGuid;
use tokio::time::Instant;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::{Duel, DuelEnd, DuelOutcome, MapState};
use crate::entities::Entity;
use crate::update;

/// `SPELL_EFFECT_DUEL` (Challenge to a Duel): plant the duel-flag object between the two
/// players, set their arbiter fields, and prompt both clients. `spell_id` is the challenge spell,
/// the one a no-duel area's `SPELL_FAILED_NO_DUELING` is reported against.
/// upstream: `Spell::EffectDuel`.
pub(crate) fn request_duel(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    go_entry: u32,
    spell_id: u32,
) {
    if caster == target || !caster.is_player() || !target.is_player() || go_entry == 0 {
        return;
    }
    if world.duel_of(caster).is_some() || world.duel_of(target).is_some() {
        return;
    }
    let (Some(Entity::Player(me)), Some(Entity::Player(other))) =
        (world.sim.map.get(caster), world.sim.map.get(target))
    else {
        return;
    };
    if me.health == 0 || other.health == 0 {
        return;
    }
    // A target ignoring the challenger silently refuses the duel — ahead of the area gate, so an
    // ignored challenge in a city reports nothing. upstream: the
    // `target->GetSocial()->HasIgnore(caster)` check in `EffectDuel`, in its first refusal.
    if other.ignores.contains(&caster) {
        return;
    }
    // Dueling is barred in cities and other no-duel areas. The gate reads each player's
    // fine-grained AreaTable id — the terrain area under their feet — NOT the coarse zone id the
    // client last sent in `CMSG_ZONEUPDATE`: an inner sub-area (an inn, a barracks, a
    // flight-master platform) carries its own `AreaTable` row whose `AREA_FLAG_DUEL` is
    // independent of the zone row it hangs off, and upstream reads `GetAreaId()`
    // (`GetTerrain()->GetAreaId(x, y, z)`), never `GetZoneId()`. An area with no `AreaTable` row
    // imposes no restriction, matching upstream's `casterAreaEntry && !(flags & AREA_FLAG_DUEL)`.
    // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel`
    // (`GetAreaEntryByAreaID(caster->GetAreaId())` → `SPELL_FAILED_NO_DUELING`)
    let (my_pos, other_pos) = (me.position, other.position);
    let my_area = crate::world::area_at_parts(
        world.nav.as_mut(),
        &mut world.sim.height,
        &world.sim.dbc,
        world.sim.map_id,
        my_pos.x,
        my_pos.y,
        my_pos.z,
    )
    .unwrap_or(0);
    let other_area = crate::world::area_at_parts(
        world.nav.as_mut(),
        &mut world.sim.height,
        &world.sim.dbc,
        world.sim.map_id,
        other_pos.x,
        other_pos.y,
        other_pos.z,
    )
    .unwrap_or(0);
    request_duel_in_areas(
        world,
        caster,
        target,
        go_entry,
        spell_id,
        (my_area, other_area),
    );
}

/// The tail of [`request_duel`] once both players' `AreaTable` ids are known: the no-duel area
/// gate, then the flag and the prompts. A caster or target standing in an area without
/// `AREA_FLAG_DUEL` is refused with `SPELL_FAILED_NO_DUELING` — "Dueling isn't allowed here".
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4236-4248)
fn request_duel_in_areas(
    world: &mut MapState,
    caster: ObjectGuid,
    target: ObjectGuid,
    go_entry: u32,
    spell_id: u32,
    (my_area, other_area): (u32, u32),
) {
    if !world.sim.dbc.area_allows_dueling(my_area) || !world.sim.dbc.area_allows_dueling(other_area)
    {
        super::cast_state::send_cast_failure(
            world,
            caster,
            spell_id,
            crate::spells::CastFailure::NO_DUELING,
            0,
        );
        return;
    }
    let (Some(Entity::Player(me)), Some(Entity::Player(other))) =
        (world.sim.map.get(caster), world.sim.map.get(target))
    else {
        return;
    };
    let mut arbiter_pos = me.position;
    arbiter_pos.x = f32::midpoint(me.position.x, other.position.x);
    arbiter_pos.y = f32::midpoint(me.position.y, other.position.y);
    // Plant the flag: the challenger's own object (`m_caster->AddGameObject`), lasting the spell's
    // duration (`SetRespawnTime(m_duration > 0 ? m_duration / IN_MILLISECONDS : 0)`; the duel
    // removes it explicitly on completion), remembering its spell (`SetSpellId`), wearing the
    // challenger's faction and standing one level above them — the last two applied as it lands.
    // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4249-4275)
    let duration_ms = world.sim.spell_store.get(spell_id).map_or(0, |spell| {
        world.sim.dbc.spell_duration_ms(spell.duration_index)
    });
    let arbiter = world.summon_object_at(
        go_entry,
        arbiter_pos,
        super::spell_object_lifetime(duration_ms),
        Some(caster),
    );
    world.sim.go_spell.insert(arbiter, spell_id);
    let faction = world.sim.unit_faction(caster);
    world.sim.summons.object_faction.insert(arbiter, faction);
    let level = u32::from(world.unit_level(caster)) + 1;
    world.sim.summons.object_level.insert(arbiter, level);
    world.sim.interactions.duels.insert(
        caster,
        Duel {
            initiator: caster,
            opponent: target,
            arbiter,
            arbiter_pos,
            start_timer: None,
            started: false,
            out_of_bound: HashMap::new(),
            arbiter_placed: false,
        },
    );
    for who in [caster, target] {
        let (opcode, body) = update::duel_fields_update(who, arbiter, 0);
        world.broadcast_near_raw(who, opcode, &body);
    }
    // upstream sends the duel-flag's guid then the caster's.
    let (opcode, body) = wire::server::duel::duel_requested(arbiter.raw(), caster.raw());
    world.send_raw(caster, opcode, body.clone());
    world.send_raw(target, opcode, body);
    // upstream Eluna: PLAYER_EVENT_ON_DUEL_REQUEST — the target was challenged by the caster.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::DuelRequest {
            target,
            challenger: caster,
        });
}

/// `CMSG_DUEL_ACCEPTED`: the challenged player accepts; the 3 s countdown starts for both.
/// upstream: `WorldSession::HandleDuelAcceptedOpcode`.
pub(crate) fn duel_accepted(world: &mut MapState, player: ObjectGuid) {
    let Some(key) = world.duel_of(player) else {
        return;
    };
    let Some(duel) = world.sim.interactions.duels.get_mut(&key) else {
        return;
    };
    // Only the challenged opponent accepts, and only before the countdown / start.
    if player == duel.initiator || duel.start_timer.is_some() || duel.started {
        return;
    }
    duel.start_timer = Some(Instant::now());
    let (initiator, opponent) = (duel.initiator, duel.opponent);
    // The wire field is the countdown in MILLISECONDS; every upstream caller passes the literal
    // 3000 (a 3 s countdown). upstream: `SendDuelCountdown(3000)`.
    let (opcode, body) = wire::server::duel::duel_countdown(3000);
    world.send_raw(initiator, opcode, body.clone());
    world.send_raw(opponent, opcode, body);
}

/// Grovel (spell 7267) — the 3-second `SPELL_AURA_MOD_STUN` the forfeiter grovels under, so a
/// `/forfeit` cannot be used to break away mid-fight and immediately re-engage.
/// upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelCancelledOpcode`
/// (`self->CastSpell(self, 7267, TRIGGERED_OLD_TRIGGERED); // beg`)
const SPELL_GROVEL: u32 = 7267;

/// `CMSG_DUEL_CANCELLED`: a forfeit (`/forfeit`, duel live) hands the win to the opponent; a
/// pre-start cancel just interrupts the request. upstream: `HandleDuelCancelledOpcode`.
pub(crate) fn duel_cancelled(world: &mut MapState, player: ObjectGuid) {
    let Some(key) = world.duel_of(player) else {
        return;
    };
    let Some(duel) = world.sim.interactions.duels.get(&key) else {
        return;
    };
    if !duel.started {
        world.duel_complete(key, DuelOutcome::Interrupted);
        return;
    }
    // The opponent is the other side of the pair; upstream reads `self->duel->opponent` and bails
    // when it is missing. upstream: `Player* opponent = self->duel->opponent; if (!opponent) return;`
    let opponent = if player == duel.initiator {
        duel.opponent
    } else {
        duel.initiator
    };
    concede_duel(world, key, player, opponent);
}

/// A duellist concedes — a `/forfeit`, or the opponent's blow taking them to 1 HP: the fight
/// stops for BOTH sides — and their pets, guardians and charms — interrupting whatever any of them
/// is casting; the loser grovels; and the duel is decided against them. Without the combat stop
/// the loser kept their combat deadline (and a cast in flight) and walked away still flagged in
/// combat.
///
/// upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelCancelledOpcode`
/// and classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (:1253-1267) — both run
/// `opponent->CombatStopWithPets(true); loser->CombatStopWithPets(true);
/// loser->CastSpell(loser, 7267, TRIGGERED_OLD_TRIGGERED); loser->DuelComplete(DUEL_WON);`
pub(super) fn concede_duel(
    world: &mut MapState,
    key: ObjectGuid,
    loser: ObjectGuid,
    opponent: ObjectGuid,
) {
    world.combat_stop_with_pets(loser, true);
    world.combat_stop_with_pets(opponent, true);
    // Then the beg: a triggered self-cast, so it lands past the stun/silence gates the fight may
    // have left on the loser. It is cast while the duel is still live, but survives
    // [`MapState::duel_complete`]'s debuff purge — that only strips auras the OPPONENT applied.
    super::cast_state::mark_next_cast_at_unit(world);
    super::cast_state::execute_cast(world, loser, SPELL_GROVEL, loser, 0, None, None, true);
    world.duel_complete(key, DuelOutcome::Decided(loser, DuelEnd::WON));
}

#[cfg(test)]
mod tests {
    use super::{duel_accepted, request_duel};
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// The bodies of every `opcode` packet in `seen`, decoded through benilla's
    /// independently-written client parser rather than checked against our own encoder.
    fn raw_bodies(seen: &[Outgoing], opcode: wire::ServerOpcode) -> Vec<Vec<u8>> {
        seen.iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode: sent, body } if *sent == opcode => Some(body.clone()),
                _ => None,
            })
            .collect()
    }

    /// Any non-zero `gameobject_template` entry: `request_duel` only needs it to be non-zero to
    /// reserve the arbiter guid. The flag object itself is loaded off-task and never arrives here,
    /// which is the same state a duel is in during its first tick on the live server.
    const DUEL_FLAG_GO_ENTRY: u32 = 21680;
    /// Challenge to a Duel — the spell a refusal is reported against.
    const DUEL_SPELL: u32 = 7266;

    /// A challenge from or into an area without `AREA_FLAG_DUEL` (a capital, an inn) is refused
    /// with `SPELL_FAILED_NO_DUELING` ("Dueling isn't allowed here") rather than dropped silently,
    /// and no duel is registered.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4236-4248)
    #[tokio::test]
    async fn a_duel_in_a_no_duel_area_reports_no_dueling() {
        const STORMWIND: u32 = 1519;
        /// `SPELL_FAILED_NO_DUELING`.
        const NO_DUELING: u8 = 0x47;
        let mut map = TestMap::new().with_dbc(|dbc| {
            dbc.area_tables = area_table_with(STORMWIND, 0);
        });
        let challenger = map.spawn_player(|player| player.name = "Challenger".to_owned());
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
        });
        let _ = map.drain_packets(challenger);

        super::request_duel_in_areas(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
            (STORMWIND, STORMWIND),
        );

        let refusal = map
            .drain_packets(challenger)
            .iter()
            .find_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if *opcode == crate::update::SMSG_CAST_RESULT && body.get(4) == Some(&2) =>
                {
                    body.get(5).copied()
                }
                _ => None,
            });
        assert_eq!(refusal, Some(NO_DUELING), "the challenger hears why");
        assert!(
            !map.map().sim.interactions.duels.contains_key(&challenger),
            "and no duel is registered"
        );
    }

    /// A one-row `AreaTable` holding `area` with `flags` verbatim, built from the on-disk `.dbc`
    /// bytes because the `AreaFlags` value type lives in a crate `world-core` does not name.
    /// Twenty-five 4-byte fields make the 100-byte record `AreaTable::read` demands; the id is
    /// field 0 and the flags are field 4, and the one-byte string block is the empty string every
    /// `area_name` locale ref points at.
    fn area_table_with(area: u32, flags: u32) -> wow_dbc::vanilla_tables::area_table::AreaTable {
        use dbc::DbcTable;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"WDBC");
        bytes.extend_from_slice(&1_u32.to_le_bytes()); // record count
        bytes.extend_from_slice(&25_u32.to_le_bytes()); // field count
        bytes.extend_from_slice(&100_u32.to_le_bytes()); // record size
        bytes.extend_from_slice(&1_u32.to_le_bytes()); // string block size
        for field in 0..25_u32 {
            let value = match field {
                0 => area,
                4 => flags,
                _ => 0,
            };
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.push(0);
        wow_dbc::vanilla_tables::area_table::AreaTable::read(&mut std::io::Cursor::new(bytes))
            .expect("the hand-built AreaTable.dbc record parses")
    }

    /// `EffectDuel` gates on `GetAreaEntryByAreaID(caster->GetAreaId())` — the fine-grained
    /// `AreaTable` id from the terrain under the player — not `GetZoneId()`, the coarse zone the
    /// client last reported. Keying the gate on the zone refuses duels in every sub-area of a
    /// no-duel zone even where the sub-area's own row allows them (and, symmetrically, permits them
    /// in no-duel sub-areas of a permissive zone).
    ///
    /// Here the zone row carries no `AREA_FLAG_DUEL` while the terrain reports no area at all — an
    /// unknown area, which upstream leaves unrestricted (`casterAreaEntry &&` short-circuits). The
    /// duel must therefore go ahead.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel`
    #[tokio::test]
    async fn the_no_duel_gate_reads_the_area_id_not_the_zone_id() {
        // Arrange: a zone whose AreaTable row lacks AREA_FLAG_DUEL (0x40), with both duellists
        // standing in it. The harness carries no terrain tiles, so the AREA id under them is
        // unknown — the only id that differs from the zone here.
        const NO_DUEL_ZONE: u32 = 1519;
        let mut map = TestMap::new().with_dbc(|dbc| {
            dbc.area_tables = area_table_with(NO_DUEL_ZONE, 0);
        });
        assert!(
            !map.map().sim.dbc.area_allows_dueling(NO_DUEL_ZONE),
            "the fixture zone row must actually forbid dueling, or this proves nothing"
        );
        let challenger = map.spawn_player(|player| {
            player.name = "Challenger".to_owned();
            player.position.zone = NO_DUEL_ZONE;
        });
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
            player.position.zone = NO_DUEL_ZONE;
        });
        assert_eq!(
            map.map().area_at(0.0, 0.0, 0.0),
            None,
            "the harness reports no terrain area, so the area id is the unknown 0"
        );

        // Act
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );

        // Assert: the unknown AREA imposes no restriction, so the challenge stands.
        assert!(
            map.map().sim.interactions.duels.contains_key(&challenger),
            "the duel must be registered: the gate reads the area id, not the zone id"
        );
    }

    /// Upstream's `Player::CleanupsBeforeDelete` calls `DuelComplete(DUEL_FLED)` unconditionally
    /// (Player.cpp:706-712), and `Player::DuelComplete` early-outs only on `!duel`
    /// (Player.cpp:7020-7040) — so a logout during the 3 s countdown, before the duel has started,
    /// still tells nearby clients that the leaver fled. The port's `drop_session_state` used to
    /// gate that on `duel.started` and resolve a countdown logout as `DUEL_INTERRUPTED`, sending
    /// `SMSG_DUEL_COMPLETE` alone with no winner packet.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CleanupsBeforeDelete`
    #[tokio::test]
    async fn a_logout_during_the_countdown_still_declares_the_leaver_fled() {
        // Arrange: two players in a duel that has been accepted but not yet counted down.
        let mut map = TestMap::new();
        let challenger = map.spawn_player(|player| player.name = "Challenger".to_owned());
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
        });
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        duel_accepted(map.map(), opponent);
        assert!(
            map.map()
                .sim
                .interactions
                .duels
                .get(&challenger)
                .is_some_and(|duel| !duel.started),
            "the duel must still be in its countdown for this to be the countdown case"
        );
        let _ = map.drain_packets(challenger);
        let _ = map.drain_packets(opponent);

        // Act: the challenger's session drops mid-countdown.
        map.map().drop_session_state(challenger);

        // Assert: the surviving opponent is told the duel ended without interruption, and that the
        // leaver fled — winner is Opponent, loser is Challenger.
        let seen = map.drain_packets(opponent);
        let complete_bodies = raw_bodies(&seen, wire::SMSG_DUEL_COMPLETE);
        assert_eq!(
            complete_bodies,
            vec![vec![1]],
            "expected SMSG_DUEL_COMPLETE(ended_without_interruption = true)"
        );
        let winner_bodies = raw_bodies(&seen, wire::SMSG_DUEL_WINNER);
        let [winner_body] = winner_bodies.as_slice() else {
            panic!("expected exactly one SMSG_DUEL_WINNER, got {winner_bodies:?}");
        };
        let parsed = wire::messages::parse_server(wire::SMSG_DUEL_WINNER.get(), winner_body)
            .expect("the winner line parses");
        match parsed {
            wire::messages::ServerPacket::DuelWinner {
                fled,
                winner,
                loser,
            } => {
                assert!(fled, "the challenger fled by logging out");
                assert_eq!(winner, "Opponent");
                assert_eq!(loser, "Challenger");
            }
            other => panic!("expected DuelWinner, got {}", other.name()),
        }
    }

    /// `/forfeit` on a duel that has actually started does three things upstream, in this order:
    /// it stops combat for BOTH duellists and everything they command (interrupting whatever is
    /// being cast), casts Grovel (7267) on the forfeiter, and only then completes the duel.
    ///
    /// The port used to call `duel_complete` alone, so a forfeiter walked away with their
    /// out-of-combat deadline still running — flagged in combat, unable to regenerate, mount, or
    /// log out instantly — with the cast they were mid-way through still in flight, and no beg.
    ///
    /// upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelCancelledOpcode`
    /// (`self->CombatStopWithPets(true); opponent->CombatStopWithPets(true);
    ///   self->CastSpell(self, 7267, TRIGGERED_OLD_TRIGGERED); self->DuelComplete(DUEL_WON);`)
    #[tokio::test]
    async fn a_forfeit_begs_and_stops_combat_on_both_sides() {
        use crate::{auras, spells};
        use tokio::time::{Duration as TokioDuration, Instant as TokioInstant};

        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// Grovel, as `vanilla.spell_template` row 7267 carries it: `effect1 = APPLY_AURA`,
        /// `effectapplyauraname1 = SPELL_AURA_MOD_STUN`, `durationindex = 27` (3 s).
        const GROVEL: u32 = 7267;

        let mut grovel = spells::SpellTemplate::test_zeroed();
        grovel.id = GROVEL;
        grovel.effect = [APPLY_AURA, 0, 0];
        grovel.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        grovel.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];

        // Arrange: two players in a duel that has counted down and begun, both holding a live
        // out-of-combat deadline the way a real fight leaves them.
        let mut map = TestMap::new().with_spells([grovel]);
        let challenger = map.spawn_player(|player| player.name = "Challenger".to_owned());
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
        });
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        duel_accepted(map.map(), opponent);
        map.map()
            .sim
            .interactions
            .duels
            .get_mut(&challenger)
            .expect("the duel was just created")
            .started = true;
        let deadline = TokioInstant::now() + TokioDuration::from_mins(1);
        for who in [challenger, opponent] {
            map.map().sim.player_combat_until.insert(who, deadline);
        }

        // Act: the challenger types /forfeit.
        super::duel_cancelled(map.map(), challenger);

        // Assert: the beg landed on the forfeiter, and only on them.
        assert!(
            map.map()
                .sim
                .aura
                .book
                .of(challenger)
                .iter()
                .any(|aura| aura.spell == GROVEL),
            "the forfeiter grovels (7267), got {:?}",
            map.map()
                .sim
                .aura
                .book
                .of(challenger)
                .iter()
                .map(|aura| aura.spell)
                .collect::<Vec<_>>()
        );
        assert!(
            !map.map()
                .sim
                .aura
                .book
                .of(opponent)
                .iter()
                .any(|aura| aura.spell == GROVEL),
            "the winner does not beg"
        );

        // And both sides are out of combat — the deadline is stopped, not merely allowed to lapse.
        for who in [challenger, opponent] {
            assert!(
                !map.map().sim.player_combat_until.contains_key(&who),
                "CombatStopWithPets stops the combat timer on both duellists"
            );
        }

        // The duel itself is over, with the forfeiter as the loser.
        assert!(
            !map.map().sim.interactions.duels.contains_key(&challenger),
            "the duel is completed, not left standing"
        );
    }

    /// A duel lost to the opponent's damage ends the way a forfeit does: the loser is held at 1 HP,
    /// combat stops for BOTH duellists and their pets (interrupting casts), the loser grovels
    /// under Grovel (7267, a 3 s stun), and only then is the duel completed.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleDamageDealt` (:1253-1267 —
    /// `he->SetHealth(1); he->duel->opponent->CombatStopWithPets(true);
    /// he->CombatStopWithPets(true); he->CastSpell(he, 7267, TRIGGERED_OLD_TRIGGERED);
    /// he->DuelComplete(DUEL_WON);`)
    #[tokio::test]
    async fn losing_a_duel_to_damage_begs_and_stops_combat_on_both_sides() {
        use crate::{auras, spells};
        use tokio::time::{Duration as TokioDuration, Instant as TokioInstant};

        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const APPLY_AURA: i32 = 6;
        /// Grovel, as `vanilla.spell_template` row 7267 carries it.
        const GROVEL: u32 = 7267;
        /// `SPELL_SCHOOL_MASK_NORMAL`.
        const PHYSICAL: u32 = 1;

        let mut grovel = spells::SpellTemplate::test_zeroed();
        grovel.id = GROVEL;
        grovel.effect = [APPLY_AURA, 0, 0];
        grovel.apply_aura = [auras::AURA_MOD_STUN, 0, 0];
        grovel.implicit_target_a = [spells::TARGET_UNIT_CASTER, 0, 0];

        // Arrange: a live duel, both in combat, the challenger at 50 HP.
        let mut map = TestMap::new().with_spells([grovel]);
        let challenger = map.spawn_player(|player| {
            player.name = "Challenger".to_owned();
            player.health = 50;
        });
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
        });
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        duel_accepted(map.map(), opponent);
        map.map()
            .sim
            .interactions
            .duels
            .get_mut(&challenger)
            .expect("the duel was just created")
            .started = true;
        let deadline = TokioInstant::now() + TokioDuration::from_mins(1);
        for who in [challenger, opponent] {
            map.map().sim.player_combat_until.insert(who, deadline);
        }

        // Act: the opponent's blow would kill.
        map.map().apply_damage(
            challenger,
            500,
            opponent,
            crate::world::DamageKind::Direct,
            PHYSICAL,
            TokioInstant::now(),
        );

        // Assert: held at 1 HP, grovelling, both out of combat, duel over.
        assert_eq!(
            map.map()
                .sim
                .map
                .get(challenger)
                .map(crate::entities::Entity::health),
            Some(1),
            "the loser yields at 1 HP"
        );
        assert!(
            map.map()
                .sim
                .aura
                .book
                .of(challenger)
                .iter()
                .any(|aura| aura.spell == GROVEL),
            "the loser grovels (7267)"
        );
        assert!(
            !map.map()
                .sim
                .aura
                .book
                .of(opponent)
                .iter()
                .any(|aura| aura.spell == GROVEL),
            "the winner does not beg"
        );
        for who in [challenger, opponent] {
            assert!(
                !map.map().sim.player_combat_until.contains_key(&who),
                "CombatStopWithPets stops the combat timer on both duellists"
            );
        }
        assert!(
            !map.map().sim.interactions.duels.contains_key(&challenger),
            "the duel is completed"
        );
    }

    /// A duel request plants its flag, as the live server's off-task load does once it lands.
    fn plant_requested_flag(map: &mut TestMap, challenger: shared::ObjectGuid) {
        let (arbiter, at) = map
            .map()
            .sim
            .interactions
            .duels
            .get(&challenger)
            .map(|duel| (duel.arbiter, duel.arbiter_pos))
            .expect("the duel was requested");
        let spawned = map.spawn_gameobject(|object| {
            object.entry = DUEL_FLAG_GO_ENTRY;
            object.position = at;
        });
        // The harness numbers its own objects; the flag carries the guid the request reserved.
        let Some(crate::entities::Entity::GameObject(mut flag)) = map.map().sim.map.remove(spawned)
        else {
            panic!("the flag was just spawned");
        };
        flag.guid = arbiter;
        map.map()
            .sim
            .map
            .add(crate::entities::Entity::GameObject(flag));
    }

    /// An unanswered duel request is held to the flag's bounds too: walking more than 50 yd from
    /// it warns the player, and ten seconds out of bounds ends the duel as fled — the request does
    /// not survive any distance.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Update` (:1425-1427, an unguarded
    /// `CheckDuelDistance(now)`) → `Player::CheckDuelDistance` (:6904-6941, guarded only by
    /// `if (!duel) return;`).
    #[tokio::test]
    async fn an_unanswered_duel_request_still_ends_when_a_player_walks_off() {
        // Arrange: a challenge the opponent never answers.
        let mut map = TestMap::new();
        let challenger = map.spawn_player(|player| player.name = "Challenger".to_owned());
        let opponent = map.spawn_player(|player| {
            player.name = "Opponent".to_owned();
            player.position.x = 3.0;
        });
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        plant_requested_flag(&mut map, challenger);
        let _ = map.drain_packets(opponent);

        // Act: the opponent walks 200 yd away.
        if let Some(unit) = map.map().sim.map.get_mut(opponent) {
            let mut at = unit.position();
            at.x = 200.0;
            unit.set_position(at);
        }
        let now = tokio::time::Instant::now();
        map.map().tick_duels(now);

        // Assert: warned…
        assert_eq!(
            raw_bodies(&map.drain_packets(opponent), wire::SMSG_DUEL_OUTOFBOUNDS).len(),
            1,
            "the straying player is told they left the bounds"
        );

        // …and ten seconds later the duel is over.
        map.map()
            .tick_duels(now + std::time::Duration::from_secs(10));
        assert!(
            !map.map().sim.interactions.duels.contains_key(&challenger),
            "the pending duel ends as fled"
        );
    }

    /// The duel flag is the challenger's own object: it carries the challenger's faction, stands
    /// one level above them, and remembers the challenge spell.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4264-4271 —
    /// `SetUInt32Value(GAMEOBJECT_FACTION, m_caster->GetFaction())`, `SetUInt32Value(
    /// GAMEOBJECT_LEVEL, m_caster->GetLevel() + 1)`, `SetSpellId(m_spellInfo->Id)`,
    /// `m_caster->AddGameObject(pGameObj)`)
    #[tokio::test]
    async fn the_duel_flag_wears_its_challengers_faction_and_stands_a_level_above() {
        let mut map = TestMap::new();
        // A faction the test DBC can resolve without a ChrRaces table.
        let challenger = map.spawn_player(|player| {
            player.level = 20;
            player.charm_faction = Some(1);
        });
        let opponent = map.spawn_player(|player| player.position.x = 3.0);
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        let arbiter = map
            .map()
            .sim
            .interactions
            .duels
            .get(&challenger)
            .map(|duel| duel.arbiter)
            .expect("the duel was requested");
        assert_eq!(
            map.map().sim.go_spell.get(&arbiter).copied(),
            Some(DUEL_SPELL),
            "the flag remembers the challenge spell"
        );

        // The flag lands as the live server's off-task load delivers it.
        let staged = map.spawn_gameobject(|object| object.entry = DUEL_FLAG_GO_ENTRY);
        let Some(crate::entities::Entity::GameObject(mut flag)) = map.map().sim.map.remove(staged)
        else {
            panic!("the flag was just spawned");
        };
        flag.guid = arbiter;
        map.map().finish_temp_object(flag, None, Some(challenger));

        let faction = map.map().sim.unit_faction(challenger);
        assert_ne!(faction, 0, "arrange: the challenger has a faction");
        let Some(crate::entities::Entity::GameObject(flag)) = map.map().sim.map.get(arbiter) else {
            panic!("the flag stands");
        };
        assert_eq!(
            flag.faction, faction,
            "the flag carries the challenger's faction"
        );
        assert_eq!(
            flag.level, 21,
            "the flag stands a level above the challenger"
        );
    }

    /// A pending duel whose flag has vanished (its owner left the map) ends as fled.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CheckDuelDistance` (the
    /// `if (!obj) { DuelComplete(DUEL_FLED); return; }` arm, reached with `duel` merely requested).
    #[tokio::test]
    async fn a_pending_duel_whose_flag_vanished_ends() {
        let mut map = TestMap::new();
        let challenger = map.spawn_player(|_| {});
        let opponent = map.spawn_player(|player| player.position.x = 3.0);
        request_duel(
            map.map(),
            challenger,
            opponent,
            DUEL_FLAG_GO_ENTRY,
            DUEL_SPELL,
        );
        plant_requested_flag(&mut map, challenger);
        let now = tokio::time::Instant::now();
        map.map().tick_duels(now);
        assert!(
            map.map().sim.interactions.duels.contains_key(&challenger),
            "arrange: a planted flag with both players beside it keeps the request open"
        );

        // Act: the flag goes.
        let arbiter = map
            .map()
            .sim
            .interactions
            .duels
            .get(&challenger)
            .map(|duel| duel.arbiter)
            .expect("still pending");
        map.map().sim.map.remove(arbiter);
        map.map().tick_duels(now);

        // Assert
        assert!(
            !map.map().sim.interactions.duels.contains_key(&challenger),
            "the duel ends once its flag is gone"
        );
    }
}
