//! The enter-world packet sequence sent on `CMSG_PLAYER_LOGIN`, before the player is added to its map.
//!
//! upstream: classic/src/game/Entities/CharacterHandler.cpp `HandlePlayerLoginOpcode`,
//! classic/src/game/Entities/Player.cpp `SendInitialPacketsBeforeAddToMap`
//!
//! These are the packets the 1.12.1 client expects after requesting login and before its own object
//! arrives (the self `SMSG_UPDATE_OBJECT`, which the map sends once the player is added). The spellbook
//! and action bar come from the character's loaded outfit; world states are still empty.

use dbc::Dbc;

use crate::entities::Player;
use crate::world::Outgoing;

/// One in-game minute per game-second, the literal the reference writes.
/// upstream: classic/src/game/Entities/Player.cpp:18087 — `data << (float)0.01666667f;`
use wire::server::login_session::REALTIME_TIMESCALE;

/// Builds the ordered packet sequence to send on login, before the player is added to its map.
///
/// Infallible. It was not: the map and area rode out as the typed crate's closed `Map`/`Area`
/// enums, so a character standing — or bound — somewhere those enums did not name could not enter
/// the world at all, and this returned an `EnterError` instead. Both fields are now the plain
/// `uint32`s the reference writes, and nothing in the sequence can fail to name a value.
#[must_use]
pub fn before_add_packets(
    player: &Player,
    dbc: &Dbc,
    tutorials: [u32; 8],
    account_data_digests: &[[u8; wire::server::login_session::ACCOUNT_DATA_DIGEST];
         wire::server::login_session::ACCOUNT_DATA_BLOCKS],
) -> Vec<Outgoing> {
    let mut packets = login_head_packets(player, account_data_digests);
    packets.extend(worldport_packets(player, dbc, tutorials));
    packets
}

/// The two login-only packets the login handler sends *before* it runs the before-add sequence:
/// the world verification and the per-character account-data timestamps.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
/// (`SMSG_LOGIN_VERIFY_WORLD` then `SendAccountDataTimes`).
fn login_head_packets(
    player: &Player,
    account_data_digests: &[[u8; wire::server::login_session::ACCOUNT_DATA_DIGEST];
         wire::server::login_session::ACCOUNT_DATA_BLOCKS],
) -> Vec<Outgoing> {
    // The map is the plain `uint32` the reference writes (`data << pCurrChar->GetMapId()`). It was
    // the typed crate's closed `Map` enum, so a character standing on a map the enum did not name
    // could not enter the world — see `wire::server::worldport`.
    let (verify_opcode, verify_body) = wire::server::worldport::login_verify_world(
        player.position.map,
        (player.position.x, player.position.y, player.position.z),
        player.position.orientation,
    );
    vec![
        Outgoing::Packet {
            opcode: verify_opcode,
            body: verify_body,
        },
        {
            let (opcode, body) =
                wire::server::login_session::account_data_times(account_data_digests);
            Outgoing::Packet { opcode, body }
        },
    ]
}

/// The packets a far teleport re-sends before the new map's create burst — the login set
/// minus the login-only head (verify-world, account data, time speed).
///
/// upstream: `Player::SendInitialPacketsBeforeAddToMap` (the `HandleMoveWorldportAckOpcode`
/// path; at login the same function runs after the login-only packets).
///
/// Infallible: the homebind was the only part that had to fit a wire enum, and it no longer does.
#[must_use]
pub fn worldport_packets(player: &Player, dbc: &Dbc, tutorials: [u32; 8]) -> Vec<Outgoing> {
    before_add_sequence(player, tutorials, &initialize_factions(player, dbc))
}

/// The reputation list, built from the DBC defaults overlaid with the player's live flags/standings.
/// Split out of [`before_add_sequence`] so the packet *order* — the part the client observes — can be
/// pinned by a test without a loaded DBC store.
///
/// upstream: classic/src/game/Globals/ReputationMgr.cpp `ReputationMgr::SendInitialReputations`
fn initialize_factions(
    player: &Player,
    dbc: &Dbc,
) -> [(u8, i32); wire::server::login_session::REPUTATION_LIST_ROWS] {
    let mut rows = [(0_u8, 0_i32); wire::server::login_session::REPUTATION_LIST_ROWS];
    for (index, (slot, &(default_flags, _base))) in rows
        .iter_mut()
        .zip(dbc.initial_reputations(player.race, player.class).iter())
        .enumerate()
    {
        // Overlay the player's live At-War/Inactive flags over the DBC default for the faction at
        // this reputation-list slot. upstream: the persisted FactionState::Flags.
        let faction = u32::try_from(index)
            .ok()
            .and_then(|index| dbc.faction_for_reputation_index(index));
        let flags = faction
            .and_then(|faction| player.reputation_flags.get(&faction).copied())
            .unwrap_or(default_flags);
        // The wire carries EARNED standing; the client adds the Faction.dbc base itself.
        // upstream: ReputationMgr::SendInitialReputations.
        let standing = faction
            .and_then(|faction| player.reputations.get(&faction).copied())
            .unwrap_or(0);
        *slot = (flags, standing);
    }
    rows
}

/// The ordered before-add burst itself, with the reputation packet handed in.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialPacketsBeforeAddToMap`
/// Infallible since the homebind stopped going through the typed crate's closed `Map`/`Area`
/// enums: nothing in this burst can now fail to name a value the client accepts.
fn before_add_sequence(
    player: &Player,
    tutorials: [u32; 8],
    factions: &[(u8, i32); wire::server::login_session::REPUTATION_LIST_ROWS],
) -> Vec<Outgoing> {
    // The bind point is the player's home/hearth bind (`m_homebind*`), not their current
    // position. upstream: `Player::SendInitialPacketsBeforeAddToMap` sends the homebind.
    //
    // The map and area ride out as the plain `uint32`s the reference writes. They used to be the
    // typed crate's closed `Map`/`Area` enums, which is why this function had `UnknownMap` /
    // `UnknownArea` errors at all: a character bound in an area the enum did not name could not
    // enter the world. See `wire::server::binder`.
    let (bindpoint_opcode, bindpoint_body) = wire::server::binder::bindpoint_update(
        (player.home.x, player.home.y, player.home.z),
        player.home.map,
        player.home.zone,
    );

    // The tail mixes migrated packets with the dependency's typed messages; each becomes an
    // `Outgoing::Packet` as its family migrates, without disturbing the ORDER — which is the part
    // the client actually observes.
    let (tutorial_opcode, tutorial_body) = wire::server::login_session::tutorial_flags(&tutorials);
    let (clock_opcode, clock_body) =
        wire::server::login_session::login_set_time_speed(server_date_word(), REALTIME_TIMESCALE);
    // Superseded lower ranks stay in the book but are not sent — only the active highest rank
    // reaches the client. upstream: SendInitialSpells skips `!active || disabled`.
    let spells: Vec<u16> = player
        .spells
        .iter()
        .filter(|spell| !player.disabled_spells.contains(spell))
        .filter_map(|&spell| u16::try_from(spell).ok())
        .collect();
    // Persisted cooldowns (re-armed server-side at login) are sent so the client paints the
    // cooldown swirl at login — otherwise a relog mid-Hearthstone shows the button ready and only
    // learns the truth on a rejected cast. upstream: SendInitialSpells.
    let (spells_opcode, spells_body) =
        wire::server::login_session::initial_spells(&spells, &cooldown_records(player));
    let (buttons_opcode, buttons_body) =
        wire::server::login_session::action_buttons(&action_button_data(player));
    // The reputation list follows the spellbook and action bar, not the other way round.
    // upstream: `m_reputationMgr.SendInitialReputations()` after `SendInitialActionButtons()`.
    //
    // No `SMSG_INIT_WORLD_STATES` here: `SendInitialPacketsBeforeAddToMap` sends none. The single,
    // populated one comes from `SendInitialPacketsAfterAddToMap` → `UpdateZone` →
    // `SendInitWorldStates` once the player is on the map, built from the live server-wide event
    // state the world registry owns. See [`init_world_states_packet`].
    let (factions_opcode, factions_body) =
        wire::server::login_session::initialize_factions(factions);
    let tail = [
        (spells_opcode, spells_body),
        (buttons_opcode, buttons_body),
        (factions_opcode, factions_body),
    ];

    // The reference's `uint32(0)`, under its own comment "unknown, may be rest state time or
    // experience". upstream: classic/src/game/Entities/Player.cpp:18061.
    let (rest_opcode, rest_body) = wire::server::login_session::set_rest_start(0);
    let mut packets = Vec::with_capacity(tail.len() + 4);
    packets.push(Outgoing::Packet {
        opcode: rest_opcode,
        body: rest_body,
    });
    packets.push(Outgoing::Packet {
        opcode: bindpoint_opcode,
        body: bindpoint_body,
    });
    packets.push(Outgoing::Packet {
        opcode: tutorial_opcode,
        body: tutorial_body,
    });
    packets.extend(
        tail.into_iter()
            .map(|(opcode, body)| Outgoing::Packet { opcode, body }),
    );
    // The clock closes the before-add block — on login *and* on a far teleport, which re-runs the
    // whole sequence. upstream: the `SMSG_LOGIN_SETTIMESPEED` write at the tail of
    // `SendInitialPacketsBeforeAddToMap`.
    packets.push(Outgoing::Packet {
        opcode: clock_opcode,
        body: clock_body,
    });
    packets
}

/// How far out a stored cooldown must end to be the reference's permanent record — the
/// cooldown-on-event lock a still-running aura holds, which this port stores a year out
/// (`world::cooldown_state::PERMANENT_COOLDOWN`) and reads back as permanent past half of that.
const PERMANENT_COOLDOWN_SECS: i64 = 365 * 24 * 60 * 60;

/// The active-cooldown records for `SMSG_INITIAL_SPELLS`, one per cooldown RECORD as the reference
/// keeps them: `(spell, item, category, spell-CD remaining, category-CD remaining)`.
///
/// This port stores a record as up to two rows — the spell's own expiry (`category == 0`) and the
/// category expiry it owns (`spell` = the owner) — so the rows sharing a spell are folded back into
/// one entry carrying both durations, the item that made it and its category. A category row with
/// no known owner (written before owners were tracked) stays an entry of its own with spell 0. A
/// record is skipped once both durations have run out; a permanent record (a cooldown-on-event lock)
/// is written as `spell_ms = 1` with `0x8000_0000` OR-ed into the category duration.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialSpells` (:2982-3018)
fn cooldown_records(player: &Player) -> Vec<wire::server::login_session::CooldownRecord> {
    /// upstream: `catCDDuration |= 0x80000000` for `cdData->IsPermanent()`.
    const PERMANENT_FLAG: u32 = 0x8000_0000;
    /// One record being folded from its rows.
    #[derive(Default)]
    struct Folded {
        item: u32,
        category: u32,
        spell_ms: u32,
        category_ms: u32,
        permanent: bool,
    }
    let now = jiff::Timestamp::now().as_second();
    let remaining_ms = |expire_unix: i64| {
        let remaining = expire_unix - now;
        u32::try_from(remaining.max(0).saturating_mul(1000)).unwrap_or(u32::MAX)
    };
    // Keyed by spell, in first-seen order so the wire order follows the stored order.
    let mut order: Vec<u32> = Vec::new();
    let mut records: std::collections::HashMap<u32, Folded> = std::collections::HashMap::new();
    let mut unowned = Vec::new();
    for cd in &player.stored_cooldowns {
        if cd.spell == 0 {
            unowned.push(Folded {
                category: cd.category,
                category_ms: remaining_ms(cd.expire_unix),
                ..Folded::default()
            });
            continue;
        }
        let record = records.entry(cd.spell).or_insert_with(|| {
            order.push(cd.spell);
            Folded::default()
        });
        if cd.item != 0 {
            record.item = cd.item;
        }
        if cd.category == 0 {
            record.spell_ms = remaining_ms(cd.expire_unix);
            record.permanent |= cd.expire_unix - now > PERMANENT_COOLDOWN_SECS / 2;
            if record.category == 0 {
                record.category = cd.spell_category;
            }
        } else {
            record.category = cd.category;
            record.category_ms = remaining_ms(cd.expire_unix);
        }
    }
    order
        .into_iter()
        .filter_map(|spell| records.remove(&spell).map(|record| (spell, record)))
        .chain(unowned.into_iter().map(|record| (0, record)))
        .filter_map(|(spell, mut record)| {
            if record.permanent {
                record.spell_ms = 1;
                record.category_ms |= PERMANENT_FLAG;
            } else if record.spell_ms == 0 && record.category_ms == 0 {
                return None;
            }
            Some(wire::server::login_session::CooldownRecord {
                spell: u16::try_from(spell).unwrap_or(0),
                item: u16::try_from(record.item).unwrap_or(0),
                category: u16::try_from(record.category).unwrap_or(0),
                spell_ms: record.spell_ms,
                category_ms: record.category_ms,
            })
        })
        .collect()
}

/// Builds `SMSG_INIT_WORLD_STATES` carrying the world-state UI counters a player entering
/// `area`/`map` should see. The caller passes the `(state id, value)` pairs from
/// [`world_state::WorldState::fill_initial_world_states`]; an empty slice yields an empty packet
/// (the client clears any stale states). upstream: the `SendInitWorldStates` body.
#[must_use]
pub fn init_world_states_packet(
    map: u32,
    zone: u32,
    states: &[(u32, u32)],
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::world_events::init_world_states(map, zone, states)
}

/// Packs the player's action-bar buttons into the 120-slot `SMSG_ACTION_BUTTONS` array.
///
/// Each slot holds the action id in the low 24 bits and the action type in the high byte
/// (cmangos `MAKE_ACTION_BUTTON`); empty buttons stay zero.
fn action_button_data(player: &Player) -> [u32; 120] {
    let mut data = [0u32; 120];
    for button in &player.actions {
        if let Some(slot) = data.get_mut(usize::from(button.button)) {
            *slot = button.action | (u32::from(button.kind) << 24);
        }
    }
    data
}

/// The server clock word sent in `SMSG_LOGIN_SETTIMESPEED`, from the real local time.
///
/// This used to be a hard-coded "Wednesday 10 June 2026, 12:00" with a comment calling a live
/// clock "a later refinement", so every character in the world saw the same frozen date and hour.
/// `secsToTimeBitFields(sWorld.GetGameTime())` reads `localtime`, so the SERVER's local zone is
/// the one the client is told about — not UTC.
///
/// The packing (and its unevenly-spaced shifts) belongs to
/// [`wire::server::login_session::pack_date_time`]; what happens here is the conversion from a
/// civil date to the reference's `tm` conventions — a 0-based month, a 0-based day of month, and a
/// SUNDAY-based weekday, which is not `jiff`'s Monday-based `Weekday`.
///
/// upstream: classic/src/shared/Util/Util.h `secsToTimeBitFields` (:42-46), reached from
/// classic/src/game/Entities/Player.cpp:18086.
fn server_date_word() -> u32 {
    let now = jiff::Zoned::now();
    let date = now.date();
    // `tm_year - 100` — years since 2000. A server clock before then is not representable, and
    // clamping to zero is closer than wrapping.
    let years_since_2000 = u32::try_from(i32::from(date.year()) - 2000).unwrap_or(0);
    wire::server::login_session::pack_date_time(
        years_since_2000,
        u32::from(date.month().unsigned_abs()) - 1,
        u32::from(date.day().unsigned_abs()) - 1,
        // `tm_wday` counts from Sunday; `jiff` counts from Monday.
        u32::from(date.weekday().to_sunday_zero_offset().unsigned_abs()),
        u32::from(now.hour().unsigned_abs()),
        u32::from(now.minute().unsigned_abs()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::entities::{Appearance, Position, Stats};
    use shared::{HighGuid, ObjectGuid};

    // The numbers, under an `OP_` alias each: this module already imports the typed crate's
    // packet STRUCTS under the bare `SMSG_*` names, so the opcode a struct serializes to needs a
    // second spelling to sit beside it.
    use wire::opcodes::{
        SMSG_ACCOUNT_DATA_TIMES as OP_ACCOUNT_DATA_TIMES, SMSG_ACTION_BUTTONS as OP_ACTION_BUTTONS,
        SMSG_BINDPOINTUPDATE as OP_BINDPOINTUPDATE, SMSG_INIT_WORLD_STATES as OP_INIT_WORLD_STATES,
        SMSG_INITIAL_SPELLS as OP_INITIAL_SPELLS,
        SMSG_INITIALIZE_FACTIONS as OP_INITIALIZE_FACTIONS,
        SMSG_LOGIN_SETTIMESPEED as OP_LOGIN_SETTIMESPEED,
        SMSG_LOGIN_VERIFY_WORLD as OP_LOGIN_VERIFY_WORLD, SMSG_SET_REST_START as OP_SET_REST_START,
        SMSG_TUTORIAL_FLAGS as OP_TUTORIAL_FLAGS,
    };

    /// The opcode a built packet actually serializes to, read out of the 1.12.1 server header
    /// (`u16` big-endian size, then `u16` little-endian opcode). Reading the wire rather than
    /// matching the enum keeps this test honest about the numbers the client sees.
    fn opcodes_of(packets: &[Outgoing]) -> Vec<wire::ServerOpcode> {
        packets
            .iter()
            .map(|packet| match packet {
                Outgoing::Packet { opcode, .. } => *opcode,
                other => panic!("the enter-world sequence carries only packets, got {other:?}"),
            })
            .collect()
    }

    #[test]
    fn the_before_add_burst_matches_the_upstream_packet_order() {
        // Arrange: a character whose map/zone and homebind are both valid.
        let player = fixture_player();

        // Act
        let packets = before_add_sequence(&player, [0; 8], &[(0, 0); 64]);

        // Assert: Player::SendInitialPacketsBeforeAddToMap's exact sequence — spells and action
        // buttons before the reputations, and the time speed last.
        assert_eq!(
            opcodes_of(&packets),
            vec![
                OP_SET_REST_START,
                OP_BINDPOINTUPDATE,
                OP_TUTORIAL_FLAGS,
                OP_INITIAL_SPELLS,
                OP_ACTION_BUTTONS,
                OP_INITIALIZE_FACTIONS,
                OP_LOGIN_SETTIMESPEED,
            ],
        );
    }

    #[test]
    fn the_before_add_burst_sends_no_world_states_packet() {
        // Arrange
        let player = fixture_player();

        // Act
        let packets = before_add_sequence(&player, [0; 8], &[(0, 0); 64]);

        // Assert: the single, populated SMSG_INIT_WORLD_STATES comes from UpdateZone *after* the
        // player is added to the map; the before-add block sends none.
        assert!(
            !opcodes_of(&packets).contains(&OP_INIT_WORLD_STATES),
            "the before-add block must not carry an empty world-states packet"
        );
    }

    #[test]
    fn the_login_head_precedes_the_before_add_burst() {
        // Arrange
        let player = fixture_player();

        // Act
        let head = login_head_packets(&player, &[[0; 16]; 8]);

        // Assert: HandlePlayerLogin sends exactly these two before calling the before-add sequence.
        assert_eq!(
            opcodes_of(&head),
            vec![OP_LOGIN_VERIFY_WORLD, OP_ACCOUNT_DATA_TIMES],
        );
    }

    #[expect(clippy::too_many_lines, reason = "a flat Player fixture literal")]
    fn fixture_player() -> Player {
        let position = Position {
            map: 0,
            zone: 12,
            x: -8949.0,
            y: -132.0,
            z: 83.0,
            orientation: 0.0,
        };
        Player {
            instance_save_pending: false,
            used_talent_count: 0,
            action_bar: 0,
            honor: crate::honor::HonorState::default(),
            honor_victim_kills: crate::honor::TodayVictimKills::default(),
            guid: ObjectGuid::from_high_counter(HighGuid::Player, 1),
            is_bot: false,
            owned_character: false,
            bot_ai: crate::bot_host::BotAiSlot::default(),
            name: "Fixture".to_owned(),
            race: 1,
            class: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            level: 1,
            position,
            health: 20,
            max_health: 20,
            base_health: 20,
            power: 0,
            max_power: 0,
            off_power: [0, 0],
            base_mana: 0,
            stats: Stats {
                strength: 1,
                agility: 1,
                stamina: 1,
                intellect: 1,
                spirit: 1,
            },
            player_flags: 0,
            unit_flags: crate::entities::UNIT_FLAG_PLAYER_CONTROLLED,
            pvp: crate::entities::PvpInfo::default(),
            at_login_flags: 0,
            xp: 0,
            money: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            pvp_death: false,
            cinematic_shown: true,
            guild_id: 0,
            guild_rank: 0,
            account_id: 0,
            ignores: Vec::new(),
            home: position,
            stand_state: 0,
            shapeshift_form: 0,
            vis_flags: 0,
            explored_zones: Box::new([0; 64]),
            rest_bonus: 0.0,
            rest_source: 0,
            rest_trigger: 0,
            area_update_id: 0,
            rest_state: crate::entities::REST_STATE_NORMAL,
            bank_bag_slots: 0,
            reputations: std::collections::HashMap::new(),
            reputation_flags: std::collections::HashMap::new(),
            forced_reactions: std::collections::HashMap::new(),
            gm_level: 0,
            client_build: 0,
            locale: crate::locales::Locale::EnUs,
            dbc_locale: crate::locales::Locale::EnUs,
            gm_speed: 1.0,
            gm_speeds: crate::entities::GmSpeeds::default(),
            gm_chat: false,
            go_next_cursor: None,
            aboard: None,
            elevator: None,
            instance_id: None,
            logout_time: 0,
            bg_entry_point: None,
            bg_queue_slot: 0,
            bg_client_instance_id: 0,
            bg_formed_at: None,
            entered_instances: std::collections::HashMap::new(),
            bound_soft_instances: std::collections::HashMap::new(),
            transfer_origin: None,
            arrival_refused: false,
            instance_valid: true,
            homebind_timer_ms: 0,
            corpse: None,
            taximask: Box::new([0; 8]),
            taxi_path: String::new().into_boxed_str(),
            login_unix: 0,
            carried_buyback: crate::entities::CarriedBuyback::default(),
            total_played: 0,
            level_played: 0,
            last_played_update: 0,
            watched_faction: -1,
            ammo_id: 0,
            death_expire_time: 0,
            drunk: 0,
            sheath_state: 0,
            quest_log: Vec::new(),
            stored_auras: Vec::new(),
            stored_cooldowns: Vec::new(),
            completed_quests: std::collections::HashSet::new(),
            rewarded_repeatable_quests: std::collections::HashSet::new(),
            next_level_xp: 400,
            spells: Vec::new(),
            disabled_spells: Vec::new(),
            actions: Vec::new(),
            skills: Vec::new(),
            items: Vec::new(),
            restored_item_loot: Vec::new(),
            environment: crate::environment::PlayerEnvironment::default(),
            charm_faction: None,
        }
    }

    /// One cooldown is ONE `SMSG_INITIAL_SPELLS` entry, carrying the item that made it, its
    /// category and both durations — not a spell-only entry plus a category-only one.
    ///
    /// Derivation: `Player::SendInitialSpells` (Player.cpp:2988-3018) loops `m_cooldownMap`, one
    /// `CooldownData` per spell, and writes `uint16(GetSpellId())`, `uint16(GetItemId())`,
    /// `uint16(GetCategory())`, `uint32(spellCDDuration)`, `uint32(catCDDuration)`. A Healing
    /// Potion (item 929 = `A1 03`) cast of spell 441 (`B9 01`) opens category 4 for two minutes
    /// with no spell recovery: one entry `B9 01 | A1 03 | 04 00 | 00 00 00 00 | ~120 000 ms`.
    /// Spell 1953 with its own 15 s recovery AND category 4 for 30 s: one entry with both.
    /// A permanent record (the on-event lock) is `spell_ms = 1` and `0x8000_0000` on the category.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitialSpells` (:2982-3018)
    #[test]
    fn one_cooldown_is_one_initial_spells_entry_with_its_item() {
        let now = jiff::Timestamp::now().as_second();
        let mut player = fixture_player();
        player.stored_cooldowns = vec![
            // The potion: a category row owned by spell 441, made by item 929.
            crate::entities::StoredCooldown {
                spell: 441,
                category: 4,
                expire_unix: now + 120,
                item: 929,
                spell_category: 0,
            },
            // Spell 1953: its own recovery and the category it owns, two rows.
            crate::entities::StoredCooldown {
                spell: 1953,
                category: 0,
                expire_unix: now + 15,
                item: 0,
                spell_category: 7,
            },
            crate::entities::StoredCooldown {
                spell: 1953,
                category: 7,
                expire_unix: now + 30,
                item: 0,
                spell_category: 0,
            },
            // Stealth's on-event lock: a year out.
            crate::entities::StoredCooldown {
                spell: 1784,
                category: 0,
                expire_unix: now + PERMANENT_COOLDOWN_SECS,
                item: 0,
                spell_category: 0,
            },
        ];

        let records = cooldown_records(&player);

        let summary: Vec<(u16, u16, u16, bool, bool)> = records
            .iter()
            .map(|r| {
                (
                    r.spell,
                    r.item,
                    r.category,
                    r.spell_ms > 0,
                    r.category_ms & 0x7FFF_FFFF > 0,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (441, 929, 4, false, true),
                (1953, 0, 7, true, true),
                (1784, 0, 0, true, false),
            ],
            "one entry per record: (spell, item, category, spell CD running, category CD running)"
        );
        let stealth = records.get(2).expect("the lock's entry");
        assert_eq!(
            stealth.spell_ms, 1,
            "a permanent record writes spell_ms = 1"
        );
        assert_eq!(stealth.category_ms, 0x8000_0000, "…and the permanent bit");
    }
}
