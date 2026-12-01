//! Small server-to-client notices with no family of their own: world announcements, the
//! reputation pane's three updates, and a handful of one-field acknowledgements.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_LOGOUT_CANCEL_ACK` `0x4F` | empty |
//! | `SMSG_READ_ITEM_OK` `0xAE` | `u64` item guid |
//! | `SMSG_READ_ITEM_FAILED` `0xAF` | `u64` item guid |
//! | `SMSG_OPEN_CONTAINER` `0x113` | `u64` bag guid |
//! | `SMSG_SET_FACTION_VISIBLE` `0x123` | `u32` reputation-list index |
//! | `SMSG_SET_FACTION_STANDING` `0x124` | `u32` count + count × (`u32` list index + `i32` standing) |
//! | `SMSG_CLIENT_CONTROL_UPDATE` `0x159` | packed unit guid + `u8` enabled |
//! | `SMSG_REMOVED_SPELL` `0x203` | `u16` spell id |
//! | `SMSG_ZONE_UNDER_ATTACK` `0x254` | `u32` zone id |
//! | `SMSG_SET_FORCED_REACTIONS` `0x2A5` | `u32` count + count × (`u32` faction + `u32` rank) |
//! | `SMSG_PET_BROKEN` `0x2AF` | empty |
//! | `SMSG_UPDATE_LAST_INSTANCE` `0x320` | `u32` map id |
//! | `SMSG_UPDATE_INSTANCE_OWNERSHIP` `0x32B` | `u32` bool |
//! | `SMSG_INVALIDATE_PLAYER` `0x31C` | `u64` guid |
//! | `SMSG_DEFENSE_MESSAGE` `0x33B` | `u32` zone id + `u32` length + C-string |
//! | `SMSG_DESTROY_OBJECT` `0xAA` | `u64` guid |
//! | `SMSG_PLAYED_TIME` `0x1CD` | `u32` total seconds + `u32` seconds at this level |
//! | `SMSG_LEVELUP_INFO` `0x1D4` | `u32` level + `u32` health + 5 × `u32` power + 5 × `u32` stat |
//! | `SMSG_EXPLORATION_EXPERIENCE` `0x1F8` | `u32` area + `u32` experience |
//! | `SMSG_SERVER_MESSAGE` `0x291` | `u32` type + C-string |
//! | `SMSG_AREA_TRIGGER_MESSAGE` `0x2B8` | `u32` length + C-string |
//! | `SMSG_INSTANCE_SAVE_CREATED` `0x2CB` | `u32`, always zero |
//!
//! ## The two length-prefixed strings do NOT agree with the one that has no prefix
//!
//! `SMSG_AREA_TRIGGER_MESSAGE` and `SMSG_DEFENSE_MESSAGE` both write `strlen(text) + 1` and then
//! the text as a C-string, so the count INCLUDES the terminator the string writes for itself.
//! `SMSG_SERVER_MESSAGE` writes no length at all — `data << uint32(type); data << text;` and
//! stop. Giving it a length would push the whole string four bytes late.
//!
//! ## `SMSG_LEVELUP_INFO`'s power and stat runs are FIXED, and mostly zero
//!
//! The reference writes the mana delta and then four literal `uint32(0)`s under a commented-out
//! `for` loop, then five stat deltas. Twelve words, always; the loop that would have made the
//! power count vary is commented out in the source and writing fewer would desync every stat.
//!
//! ## `SMSG_INSTANCE_SAVE_CREATED` carries a word that is always zero
//!
//! Both senders are `data << uint32(0)`. The field is not "unused padding" that could be dropped:
//! the client reads four bytes.
//!
//! ## `SMSG_REMOVED_SPELL` reserves four bytes and writes two
//!
//! `WorldPacket data(SMSG_REMOVED_SPELL, 4); data << uint16(spellId);` — the reserve is a hint and
//! the body is a `u16`. Writing the spell as a `u32` here would leave the client reading two bytes
//! of nothing, and would also silently truncate: every 1.12 spell id fits a `u16`, but the cast is
//! the reference's, not an assumption.
//!
//! ## `SMSG_CLIENT_CONTROL_UPDATE` packs its guid; its neighbours do not
//!
//! `Player::UpdateClientControl` writes `const PackedGuid& packedGuid = target->GetPackGUID()` and
//! sizes the packet `packedGuid.size() + 1`. `SMSG_INVALIDATE_PLAYER`, `SMSG_READ_ITEM_OK` and
//! `SMSG_OPEN_CONTAINER` all write full eight-byte guids from the same kind of call site.
//!
//! ## The standing update is a batch, and this port sends batches of one
//!
//! `ReputationMgr::SendState` writes a placeholder count, the faction that changed, and then every
//! *other* faction whose `needSend` flag is set, patching the count afterwards. This port has no
//! `needSend` flag and always sends a single row. That is a caller-side divergence — the layout is
//! the same either way — so this builder takes a slice and the batching can arrive without
//! touching the wire.
//!
//! upstream: classic/src/game/World/World.cpp `World::SendZoneUnderAttackMessage` (:1859-1875),
//! `World::SendDefenseMessage` (:1876-1897), `World::InvalidatePlayerDataToAllClient` (:2553-2558);
//! classic/src/game/Entities/Player.cpp `Player::UpdateClientControl` (:18945-18959),
//! `Player::SendRemovedSpell` (:3035-3040), `Player::SendOpenContainer` (:11146-11151),
//! `Player::SendSavedInstances` (:15477-15490); classic/src/game/Reputation/ReputationMgr.cpp
//! `ReputationMgr::SendForceReactions` (:154-164), `SendState` (:166-196), `SendVisible`
//! (:236-241); classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleItemTextQuery`'s
//! read-item arms (:432-452); classic/src/game/Entities/MiscHandler.cpp
//! `WorldSession::HandleLogoutCancelOpcode` (:314-320); classic/src/game/Entities/Pet.cpp (:800).

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_AREA_TRIGGER_MESSAGE, SMSG_DESTROY_OBJECT, SMSG_EXPLORATION_EXPERIENCE,
    SMSG_INSTANCE_SAVE_CREATED, SMSG_LEVELUP_INFO, SMSG_PLAYED_TIME, SMSG_SERVER_MESSAGE,
};
use crate::opcodes::{
    SMSG_CLIENT_CONTROL_UPDATE, SMSG_DEFENSE_MESSAGE, SMSG_INVALIDATE_PLAYER,
    SMSG_LOGOUT_CANCEL_ACK, SMSG_OPEN_CONTAINER, SMSG_PET_BROKEN, SMSG_READ_ITEM_FAILED,
    SMSG_READ_ITEM_OK, SMSG_REMOVED_SPELL, SMSG_SET_FACTION_STANDING, SMSG_SET_FACTION_VISIBLE,
    SMSG_SET_FORCED_REACTIONS, SMSG_UPDATE_INSTANCE_OWNERSHIP, SMSG_UPDATE_LAST_INSTANCE,
    SMSG_ZONE_UNDER_ATTACK,
};
use crate::write_packed_guid;

/// `SMSG_LOGOUT_CANCEL_ACK` — the logout countdown was cancelled. Empty body.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutCancelOpcode`
/// (:314-320) — `WorldPacket data(SMSG_LOGOUT_CANCEL_ACK, 0);`
#[must_use]
pub fn logout_cancel_ack() -> (ServerOpcode, Vec<u8>) {
    (SMSG_LOGOUT_CANCEL_ACK, Vec::new())
}

/// `SMSG_PET_BROKEN` — the pet's loyalty ran out and it is leaving. Empty body.
///
/// upstream: classic/src/game/Entities/Pet.cpp (:800) — `WorldPacket data(SMSG_PET_BROKEN, 0);`
#[must_use]
pub fn pet_broken() -> (ServerOpcode, Vec<u8>) {
    (SMSG_PET_BROKEN, Vec::new())
}

/// `SMSG_READ_ITEM_OK` — the item is readable; the client will now ask for its pages.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp (:440, :450) —
/// `data.Initialize(SMSG_READ_ITEM_OK, 8); … data << ObjectGuid(pItem->GetObjectGuid());`
#[must_use]
pub fn read_item_ok(item: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_READ_ITEM_OK, item.to_le_bytes().to_vec())
}

/// `SMSG_READ_ITEM_FAILED` — the player cannot use the item, so cannot read it. Same body as
/// [`read_item_ok`]; the reference builds both from one `WorldPacket` and writes the guid once
/// after the branch.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp (:445, :450).
#[must_use]
pub fn read_item_failed(item: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_READ_ITEM_FAILED, item.to_le_bytes().to_vec())
}

/// `SMSG_OPEN_CONTAINER` — pops a bag's window open. The bag's FULL guid.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendOpenContainer` (:11146-11151).
#[must_use]
pub fn open_container(item: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_OPEN_CONTAINER, item.to_le_bytes().to_vec())
}

/// `SMSG_INVALIDATE_PLAYER` — every client drops its cached name/class row for this guid.
///
/// upstream: classic/src/game/World/World.cpp `World::InvalidatePlayerDataToAllClient`
/// (:2553-2558) — `WorldPacket data(SMSG_INVALIDATE_PLAYER, 8); data << guid;`
#[must_use]
pub fn invalidate_player(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_INVALIDATE_PLAYER, guid.to_le_bytes().to_vec())
}

/// `SMSG_ZONE_UNDER_ATTACK` — the world announcement to the defending team.
///
/// upstream: classic/src/game/World/World.cpp `World::SendZoneUnderAttackMessage` (:1861-1862).
#[must_use]
pub fn zone_under_attack(zone: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_ZONE_UNDER_ATTACK, zone.to_le_bytes().to_vec())
}

/// `SMSG_DESTROY_OBJECT` — one object left this observer's view.
///
/// The guid is FULL, not packed, despite every neighbouring update packet packing theirs.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::DestroyForPlayer` (:272-274).
#[must_use]
pub fn destroy_object(object: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_DESTROY_OBJECT, object.to_le_bytes().to_vec())
}

/// `SMSG_PLAYED_TIME` — the `/played` totals. Whole account time first, this level second.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandlePlayedTime`
/// (:914-917).
#[must_use]
pub fn played_time(total_seconds: u32, level_seconds: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&total_seconds.to_le_bytes());
    body.extend_from_slice(&level_seconds.to_le_bytes());
    (SMSG_PLAYED_TIME, body)
}

/// `SMSG_LEVELUP_INFO` — the "+N health, +N strength" pop-up.
///
/// `powers` and `stats` are fixed-length runs; see the module doc for why four of the five power
/// words are always zero.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GiveLevel` (:2721-2732).
#[must_use]
pub fn levelup_info(
    level: u32,
    health: u32,
    powers: [u32; 5],
    stats: [u32; 5],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 5 * 4 + 5 * 4);
    body.extend_from_slice(&level.to_le_bytes());
    body.extend_from_slice(&health.to_le_bytes());
    for word in powers.into_iter().chain(stats) {
        body.extend_from_slice(&word.to_le_bytes());
    }
    (SMSG_LEVELUP_INFO, body)
}

/// `SMSG_EXPLORATION_EXPERIENCE` — the "Discovered <area>: N experience gained" line.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendExplorationExperience`
/// (:16455-16458).
#[must_use]
pub fn exploration_experience(area: u32, experience: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&area.to_le_bytes());
    body.extend_from_slice(&experience.to_le_bytes());
    (SMSG_EXPLORATION_EXPERIENCE, body)
}

/// `SMSG_SERVER_MESSAGE` — the shutdown/restart/custom broadcast. NO length prefix; see the
/// module doc.
///
/// upstream: classic/src/game/World/World.cpp `World::SendServerMessage` (:1849-1856).
#[must_use]
pub fn server_message(message_type: u32, text: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + text.len() + 1);
    body.extend_from_slice(&message_type.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    (SMSG_SERVER_MESSAGE, body)
}

/// `SMSG_AREA_TRIGGER_MESSAGE` — the yellow banner across the middle of the screen.
///
/// The length counts the NUL, exactly as [`defense_message`]'s does.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendAreaTriggerMessage`
/// (:917-921).
#[must_use]
pub fn area_trigger_message(text: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + text.len() + 1);
    let length = u32::try_from(text.len() + 1).unwrap_or(u32::MAX);
    body.extend_from_slice(&length.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    (SMSG_AREA_TRIGGER_MESSAGE, body)
}

/// `SMSG_INSTANCE_SAVE_CREATED` — "you are now saved to this instance".
///
/// The word is always zero at both of the reference's senders; see the module doc.
///
/// upstream: classic/src/game/Maps/Map.cpp (:1871-1873, :1996-1998).
#[must_use]
pub fn instance_save_created() -> (ServerOpcode, Vec<u8>) {
    (SMSG_INSTANCE_SAVE_CREATED, 0_u32.to_le_bytes().to_vec())
}

/// `SMSG_DEFENSE_MESSAGE` — the zone-wide red announcement, rendered in one session's language.
///
/// The length field counts the NUL: `uint32 messageLength = strlen(message) + 1`, and the text is
/// then written with `data << message` for a `char const*`, which appends its own terminator. So
/// the byte after the length is the first character and the last byte of the body is `0`.
///
/// upstream: classic/src/game/World/World.cpp `World::SendDefenseMessage` (:1886-1893).
#[must_use]
pub fn defense_message(zone: u32, text: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + text.len() + 1);
    body.extend_from_slice(&zone.to_le_bytes());
    let length = u32::try_from(text.len() + 1).unwrap_or(u32::MAX);
    body.extend_from_slice(&length.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    (SMSG_DEFENSE_MESSAGE, body)
}

/// `SMSG_CLIENT_CONTROL_UPDATE` — hands the client direct control of a unit, or takes it back.
///
/// The guid is PACKED here, unlike every other guid in this module.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateClientControl` (:18952-18956) —
/// `const PackedGuid& packedGuid = target->GetPackGUID();
/// WorldPacket data(SMSG_CLIENT_CONTROL_UPDATE, packedGuid.size() + 1);
/// data << packedGuid; data << uint8(enabled);`
#[must_use]
pub fn client_control_update(unit: u64, enabled: bool) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(10);
    write_packed_guid(unit, &mut body);
    body.push(u8::from(enabled));
    (SMSG_CLIENT_CONTROL_UPDATE, body)
}

/// `SMSG_REMOVED_SPELL` — the spell left the book. The id is a `u16`, not a `u32`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendRemovedSpell` (:3035-3040) —
/// `WorldPacket data(SMSG_REMOVED_SPELL, 4); data << uint16(spellId);`
#[must_use]
pub fn removed_spell(spell: u32) -> (ServerOpcode, Vec<u8>) {
    let truncated = u16::try_from(spell).unwrap_or(0);
    (SMSG_REMOVED_SPELL, truncated.to_le_bytes().to_vec())
}

/// `SMSG_SET_FACTION_VISIBLE` — reveals one faction in the reputation pane.
///
/// The field is the faction's **reputation-list index**, not its `Faction.dbc` id.
///
/// upstream: classic/src/game/Reputation/ReputationMgr.cpp `ReputationMgr::SendVisible`
/// (:236-241) — `data << faction->ReputationListID;`
#[must_use]
pub fn set_faction_visible(list_index: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SET_FACTION_VISIBLE, list_index.to_le_bytes().to_vec())
}

/// `SMSG_SET_FACTION_STANDING` — a batch of `(reputation-list index, standing)` rows.
///
/// The count is written first and patched afterwards upstream; here it is simply the slice length.
/// Standing is signed — Hated is `-42000` — and must not be widened through a `u32`.
///
/// upstream: classic/src/game/Reputation/ReputationMgr.cpp `ReputationMgr::SendState` (:166-196).
#[must_use]
pub fn set_faction_standing(rows: &[(u32, i32)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + rows.len() * 8);
    body.extend_from_slice(&u32::try_from(rows.len()).unwrap_or(0).to_le_bytes());
    for &(list_index, standing) in rows {
        body.extend_from_slice(&list_index.to_le_bytes());
        body.extend_from_slice(&standing.to_le_bytes());
    }
    (SMSG_SET_FACTION_STANDING, body)
}

/// `SMSG_SET_FORCED_REACTIONS` — the player's full set of aura-forced faction reactions.
///
/// These rows are keyed by `Faction.dbc` id, NOT by reputation-list index — the opposite of
/// [`set_faction_standing`] two opcodes away.
///
/// upstream: classic/src/game/Reputation/ReputationMgr.cpp `ReputationMgr::SendForceReactions`
/// (:154-164) — `data << uint32(itr->first); // faction_id (Faction.dbc)`
#[must_use]
pub fn set_forced_reactions(rows: &[(u32, u32)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + rows.len() * 8);
    body.extend_from_slice(&u32::try_from(rows.len()).unwrap_or(0).to_le_bytes());
    for &(faction, rank) in rows {
        body.extend_from_slice(&faction.to_le_bytes());
        body.extend_from_slice(&rank.to_le_bytes());
    }
    (SMSG_SET_FORCED_REACTIONS, body)
}

/// `SMSG_UPDATE_INSTANCE_OWNERSHIP` — does this player hold any permanent instance bind at all?
/// Sent unconditionally on every far teleport, ahead of the per-bind run.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendSavedInstances` (:15477-15479).
#[must_use]
pub fn update_instance_ownership(has_any_permanent_bind: bool) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_UPDATE_INSTANCE_OWNERSHIP,
        u32::from(has_any_permanent_bind).to_le_bytes().to_vec(),
    )
}

/// `SMSG_UPDATE_LAST_INSTANCE` — one bound instance's map id. Upstream emits one packet per
/// permanent bind, re-initialising the same buffer each time.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendSavedInstances` (:15488-15490).
#[must_use]
pub fn update_last_instance(map: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_UPDATE_LAST_INSTANCE, map.to_le_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guid with high octets set, so a packed write visibly shortens it.
    const GUID: u64 = 0xF130_0004_5C00_1A2B;

    /// The seven notices added with the small-outbound batch, each against a hand-written body.
    ///
    /// Numbers transcribed from `Opcodes.h` (:208, :499, :506, :542, :695, :734, :753). The two
    /// things that can go wrong are field ORDER (`played_time`'s two words are not
    /// interchangeable — one is a career total and the other resets at every level) and the
    /// length prefix that `SMSG_SERVER_MESSAGE` alone does NOT carry.
    #[test]
    fn the_small_outbound_notices_carry_their_own_shapes() {
        // A destroyed object is the full guid and nothing else.
        let (opcode, body) = destroy_object(GUID);
        assert_eq!(u16::from(opcode), 0x00AA);
        assert_eq!(body, vec![0x2B, 0x1A, 0x00, 0x5C, 0x04, 0x00, 0x30, 0xF1]);

        // Career total first, this level second. Distinct values so a swap fails.
        let (opcode, body) = played_time(864_000, 3_600);
        assert_eq!(u16::from(opcode), 0x01CD);
        assert_eq!(
            body.get(..4),
            Some(&864_000_u32.to_le_bytes()[..]),
            "total first"
        );
        assert_eq!(
            body.get(4..),
            Some(&3_600_u32.to_le_bytes()[..]),
            "level second"
        );

        // Twelve words, always: level, health, five powers, five stats.
        let (opcode, body) = levelup_info(2, 19, [7, 0, 0, 0, 0], [1, 2, 3, 4, 5]);
        assert_eq!(u16::from(opcode), 0x01D4);
        assert_eq!(body.len(), 48, "4 + 4 + MAX_POWERS * 4 + MAX_STATS * 4");
        assert_eq!(body.get(..4), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(8..12),
            Some(&7_u32.to_le_bytes()[..]),
            "mana is the FIRST power"
        );
        assert_eq!(
            body.get(28..32),
            Some(&1_u32.to_le_bytes()[..]),
            "strength opens the stats"
        );
        assert_eq!(body.get(44..), Some(&5_u32.to_le_bytes()[..]));

        let (opcode, body) = exploration_experience(1_519, 235);
        assert_eq!(u16::from(opcode), 0x01F8);
        assert_eq!(body, vec![0xEF, 0x05, 0x00, 0x00, 0xEB, 0x00, 0x00, 0x00]);

        // NO length prefix: type, then the string, then its terminator.
        let (opcode, body) = server_message(1, "hi");
        assert_eq!(u16::from(opcode), 0x0291);
        assert_eq!(body, vec![1, 0, 0, 0, b'h', b'i', 0]);

        // …and this one DOES carry a length, counting the terminator.
        let (opcode, body) = area_trigger_message("hi");
        assert_eq!(u16::from(opcode), 0x02B8);
        assert_eq!(body, vec![3, 0, 0, 0, b'h', b'i', 0]);

        let (opcode, body) = instance_save_created();
        assert_eq!(u16::from(opcode), 0x02CB);
        assert_eq!(body, vec![0, 0, 0, 0], "always zero, and always four bytes");
    }

    /// An empty message is still a terminator and, where there is one, a length of 1.
    ///
    /// `strlen("") + 1` is 1, not 0 — a length of 0 would tell the client to read no bytes at all
    /// and leave the terminator in the stream.
    #[test]
    fn an_empty_banner_is_one_byte_of_string() {
        assert_eq!(area_trigger_message("").1, vec![1, 0, 0, 0, 0]);
        assert_eq!(server_message(0, "").1, vec![0, 0, 0, 0, 0]);
    }

    /// The one-field notices: each carries exactly its field and keeps its own number.
    ///
    /// Numbers transcribed from `Opcodes.h`, not from this crate's table. They are scattered
    /// across the whole opcode space — `0x4F` to `0x33B` — so a mis-paired builder is the risk
    /// here, not a mis-sized field.
    #[test]
    fn each_one_field_notice_carries_its_field_and_its_own_number() {
        for (built, want_opcode, want_body) in [
            (read_item_ok(GUID), 0x00AE_u16, GUID.to_le_bytes().to_vec()),
            (read_item_failed(GUID), 0x00AF, GUID.to_le_bytes().to_vec()),
            (open_container(GUID), 0x0113, GUID.to_le_bytes().to_vec()),
            (invalidate_player(GUID), 0x031C, GUID.to_le_bytes().to_vec()),
            (
                set_faction_visible(72),
                0x0123,
                72_u32.to_le_bytes().to_vec(),
            ),
            (
                zone_under_attack(3358),
                0x0254,
                3358_u32.to_le_bytes().to_vec(),
            ),
            (
                update_last_instance(409),
                0x0320,
                409_u32.to_le_bytes().to_vec(),
            ),
            (
                update_instance_ownership(true),
                0x032B,
                1_u32.to_le_bytes().to_vec(),
            ),
        ] {
            let (opcode, body) = built;
            assert_eq!(u16::from(opcode), want_opcode);
            assert_eq!(body, want_body, "{opcode:?} body");
        }
    }

    /// The two bodiless acknowledgements.
    #[test]
    fn the_bodiless_notices_carry_nothing() {
        let (cancel, cancel_body) = logout_cancel_ack();
        let (broken, broken_body) = pet_broken();
        assert_eq!(u16::from(cancel), 0x004F);
        assert_eq!(u16::from(broken), 0x02AF);
        assert!(cancel_body.is_empty());
        assert!(broken_body.is_empty());
    }

    /// `SMSG_REMOVED_SPELL` is TWO bytes, not four, despite reserving four.
    ///
    /// The reserve is `WorldPacket data(SMSG_REMOVED_SPELL, 4)` and the write is
    /// `data << uint16(spellId)`. A `u32` body would leave the client reading two bytes past the
    /// spell — and the length is the only thing that catches it, because the first two bytes are
    /// identical either way.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendRemovedSpell` (:3035-3040).
    #[test]
    fn the_removed_spell_id_is_two_bytes_not_four() {
        let (opcode, body) = removed_spell(2050); // Lesser Heal
        assert_eq!(u16::from(opcode), 0x0203);
        assert_eq!(body.len(), 2, "the reserve says 4; the write says uint16");
        assert_eq!(body, 2050_u16.to_le_bytes().to_vec());
    }

    /// The control update packs its guid — the only packed guid in this module.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateClientControl` (:18952-18956).
    #[test]
    fn the_control_update_packs_its_guid_and_ends_in_the_flag() {
        let (opcode, body) = client_control_update(0x42, true);
        assert_eq!(u16::from(opcode), 0x0159);
        assert_eq!(
            body,
            vec![0b0000_0001, 0x42, 1],
            "packed guid then the enabled byte"
        );
        // The full-guid neighbours are eight bytes for the same input; a copy-paste between them
        // would be four times the size here.
        let (_, full) = invalidate_player(0x42);
        assert_eq!(full.len(), 8);
        assert!(body.len() < full.len());
    }

    /// `SMSG_DEFENSE_MESSAGE`'s length field counts the terminator the text writer appends.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::SendDefenseMessage` (:1886-1893) —
    /// `uint32 messageLength = strlen(message) + 1; … data << uint32(messageLength);
    /// data << message;`
    #[test]
    fn the_defense_message_length_counts_the_terminator() {
        let (opcode, body) = defense_message(3358, "Arathi Basin");

        assert_eq!(u16::from(opcode), 0x033B);
        assert_eq!(body.get(..4), Some(&3358_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(4..8),
            Some(&13_u32.to_le_bytes()[..]),
            "12 characters plus the NUL"
        );
        assert_eq!(body.get(8..20), Some(b"Arathi Basin".as_slice()));
        assert_eq!(body.last(), Some(&0), "the text is NUL-terminated");
        assert_eq!(body.len(), 4 + 4 + 13);
    }

    /// The two count-prefixed pairs differ in what their first column MEANS: standing rows are
    /// keyed by reputation-list index, forced reactions by `Faction.dbc` id. Same shape, two
    /// opcodes apart in one direction and hundreds in the other — and a standing is SIGNED.
    ///
    /// upstream: classic/src/game/Reputation/ReputationMgr.cpp `SendState` (:170-186),
    /// `SendForceReactions` (:156-162).
    #[test]
    fn the_count_prefixed_pairs_keep_their_counts_and_their_signs() {
        // Hated: the floor, and negative — a u32 here would come out as 4_294_925_296.
        let (standing_opcode, standing) = set_faction_standing(&[(72, -42_000), (76, 3000)]);
        assert_eq!(u16::from(standing_opcode), 0x0124);
        let mut want = 2_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&72_u32.to_le_bytes());
        want.extend_from_slice(&(-42_000_i32).to_le_bytes());
        want.extend_from_slice(&76_u32.to_le_bytes());
        want.extend_from_slice(&3000_i32.to_le_bytes());
        assert_eq!(standing, want);

        let (reaction_opcode, reactions) = set_forced_reactions(&[(1104, 7)]);
        assert_eq!(u16::from(reaction_opcode), 0x02A5);
        let mut want = 1_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&1104_u32.to_le_bytes());
        want.extend_from_slice(&7_u32.to_le_bytes());
        assert_eq!(reactions, want);

        // An empty set is a real send: `SendForceReactions` writes a zero count and nothing else.
        let (_, none) = set_forced_reactions(&[]);
        assert_eq!(none, 0_u32.to_le_bytes().to_vec());
    }
}
