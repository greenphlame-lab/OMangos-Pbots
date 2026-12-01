//! The three chat-side refusals and notices, plus three logs that share their "no family of their
//! own" shape.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_ITEM_TIME_UPDATE` `0x1EA` | `u64` item + `u32` seconds left |
//! | `SMSG_ITEM_ENCHANT_TIME_UPDATE` `0x1EB` | `u64` item + `u32` slot + `u32` seconds + `u64` player |
//! | `SMSG_NOTIFICATION` `0x1CB` | C-string |
//! | `SMSG_ENVIRONMENTALDAMAGELOG` `0x1FC` | `u64` victim + `u8` type + `u32` damage + `u32` absorb + `i32` resist |
//! | `SMSG_CHAT_WRONG_FACTION` `0x219` | empty |
//! | `SMSG_SPELLDAMAGESHIELD` `0x24F` | `u64` victim + `u64` attacker + `u32` damage + `u32` school |
//! | `SMSG_CHAT_PLAYER_NOT_FOUND` `0x2A9` | C-string |
//!
//! ## The enchant update carries SECONDS; the item field carries milliseconds
//!
//! `Player::UpdateItemDuration` writes the remaining time into
//! `ITEM_FIELD_ENCHANTMENT_1_DURATION` in milliseconds and then calls
//! `SendItemEnchantTimeUpdate(..., uint32(duration / 1000))`. The same number reaches the client
//! twice in two units, four minutes apart in magnitude — so a builder that took "the duration"
//! without saying which is a live hazard. This one names the unit.
//!
//! Note also the guid order: the ITEM first, the player LAST, with the slot and duration between
//! them. Both are full eight-byte guids of the same width, so a transposition is invisible except
//! to the client.
//!
//! ## The damage shield names the victim first
//!
//! `data << victim->GetObjectGuid(); data << GetObjectGuid();` — the unit that took the reflected
//! damage leads, and the shield's wearer (the `this` of `Unit::DealMeleeDamage`) follows. Both
//! full guids, so as with the enchant update the order is the whole risk.
//!
//! ## The environmental log's resist is SIGNED and its type is remapped
//!
//! `data << int32(resist)` — the only signed field in this module. And the type byte is written
//! `uint8(type != DAMAGE_FALL_TO_VOID ? type : DAMAGE_FALL)`: a void fall is reported to the
//! client as an ordinary fall, because the client has no artwork for the void. That remap is the
//! caller's — this builder takes the byte it is given, since the reference validates nothing else
//! about it.
//!
//! upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::SendItemEnchantTimeUpdate`
//! (:1026-1035); classic/src/game/Entities/Unit.cpp (:2294-2299),
//! `Unit::SendEnvironmentalDamageLog` (:6958-6967); classic/src/game/Chat/ChatHandler.cpp
//! `WorldSession::SendPlayerNotFound` (:817-822), `SendWrongFactionNotice` (:824-829);
//! classic/src/game/Chat/Level1.cpp (:149), classic/src/game/Server/WorldSession.cpp (:935, :953).

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_CHAT_PLAYER_NOT_FOUND, SMSG_CHAT_WRONG_FACTION, SMSG_ENVIRONMENTALDAMAGELOG,
    SMSG_ITEM_ENCHANT_TIME_UPDATE, SMSG_ITEM_TIME_UPDATE, SMSG_NOTIFICATION,
    SMSG_SPELLDAMAGESHIELD,
};

/// A lone NUL-terminated string — the whole body of `SMSG_NOTIFICATION` and
/// `SMSG_CHAT_PLAYER_NOT_FOUND`, whose reserves are `str.size() + 1` and `name.size() + 1`.
fn cstring(text: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(text.len() + 1);
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    body
}

/// `SMSG_NOTIFICATION` — the red center-screen line (a GM announce, a battleground event, a
/// session warning).
///
/// upstream: classic/src/game/Chat/Level1.cpp (:149-151),
/// classic/src/game/Server/WorldSession.cpp (:935-937, :953-955).
#[must_use]
pub fn notification(text: &str) -> (ServerOpcode, Vec<u8>) {
    (SMSG_NOTIFICATION, cstring(text))
}

/// `SMSG_CHAT_PLAYER_NOT_FOUND` — the whispered name matched nobody. The body is the NAME the
/// sender typed, not a message.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::SendPlayerNotFound`
/// (:817-822) — `WorldPacket data(SMSG_CHAT_PLAYER_NOT_FOUND, name.size() + 1); data << name;`
#[must_use]
pub fn chat_player_not_found(name: &str) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHAT_PLAYER_NOT_FOUND, cstring(name))
}

/// `SMSG_CHAT_WRONG_FACTION` — the whisper crossed the faction line. The opcode is the message.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `SendWrongFactionNotice` (:824-829) —
/// `WorldPacket data(SMSG_CHAT_WRONG_FACTION, 0);`
#[must_use]
pub fn chat_wrong_faction() -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHAT_WRONG_FACTION, Vec::new())
}

/// `SMSG_ITEM_TIME_UPDATE` — a time-limited item's remaining lifetime, in SECONDS. The client draws
/// the item's countdown from this, not from the `ITEM_FIELD_DURATION` its create block carries.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::SendTimeUpdate` (:944-955) —
/// `data << ObjectGuid(GetObjectGuid()); data << uint32(duration);`, skipped for a zero duration.
#[must_use]
pub fn item_time_update(item: u64, remaining_seconds: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 4);
    body.extend_from_slice(&item.to_le_bytes());
    body.extend_from_slice(&remaining_seconds.to_le_bytes());
    (SMSG_ITEM_TIME_UPDATE, body)
}

/// `SMSG_ITEM_ENCHANT_TIME_UPDATE` — the temporary enchant's remaining time, in SECONDS.
///
/// Field order is item, slot, seconds, player — the two guids bracket the two words, and the
/// PLAYER comes last.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::SendItemEnchantTimeUpdate`
/// (:1029-1033); the seconds come from `Player::UpdateItemDuration`'s `uint32(duration / 1000)`.
#[must_use]
pub fn item_enchant_time_update(
    item: u64,
    slot: u32,
    remaining_seconds: u32,
    player: u64,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 4 + 4 + 8);
    body.extend_from_slice(&item.to_le_bytes());
    body.extend_from_slice(&slot.to_le_bytes());
    body.extend_from_slice(&remaining_seconds.to_le_bytes());
    body.extend_from_slice(&player.to_le_bytes());
    (SMSG_ITEM_ENCHANT_TIME_UPDATE, body)
}

/// `SMSG_SPELLDAMAGESHIELD` — a damage shield (Thorns, Fire Shield) hit back.
///
/// VICTIM first — the unit that took the reflected damage — then the shield's wearer.
///
/// upstream: classic/src/game/Entities/Unit.cpp (:2294-2299).
#[must_use]
pub fn spell_damage_shield(
    victim: u64,
    attacker: u64,
    damage: u32,
    school: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 8 + 4 + 4);
    body.extend_from_slice(&victim.to_le_bytes());
    body.extend_from_slice(&attacker.to_le_bytes());
    body.extend_from_slice(&damage.to_le_bytes());
    body.extend_from_slice(&school.to_le_bytes());
    (SMSG_SPELLDAMAGESHIELD, body)
}

/// `SMSG_ENVIRONMENTALDAMAGELOG` — fall, drowning, fatigue, lava or slime damage.
///
/// `resist` is signed; the caller owns the `DAMAGE_FALL_TO_VOID` → `DAMAGE_FALL` remap, since
/// nothing else about the byte is validated.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnvironmentalDamageLog` (:6960-6966).
#[must_use]
pub fn environmental_damage_log(
    victim: u64,
    damage_type: u8,
    damage: u32,
    absorb: u32,
    resist: i32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 1 + 4 + 4 + 4);
    body.extend_from_slice(&victim.to_le_bytes());
    body.push(damage_type);
    body.extend_from_slice(&damage.to_le_bytes());
    body.extend_from_slice(&absorb.to_le_bytes());
    body.extend_from_slice(&resist.to_le_bytes());
    (SMSG_ENVIRONMENTALDAMAGELOG, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VICTIM: u64 = 0xF130_0004_5C00_1A2B;
    const ATTACKER: u64 = 0x0000_0000_0032_5F71;

    /// The two C-string notices carry the text and its terminator, and nothing in front.
    ///
    /// There is no length prefix: the reserves are `str.size() + 1` and `name.size() + 1`, and the
    /// frame length is what bounds the string.
    #[test]
    fn the_cstring_notices_are_the_text_and_a_terminator() {
        let (notify_opcode, notify) = notification("The Horde has taken the Blacksmith!");
        assert_eq!(u16::from(notify_opcode), 0x01CB);
        assert_eq!(notify.len(), 35 + 1, "no length prefix");
        assert_eq!(notify.first(), Some(&b'T'));
        assert_eq!(notify.last(), Some(&0));

        let (missing_opcode, missing) = chat_player_not_found("Thrall");
        assert_eq!(u16::from(missing_opcode), 0x02A9);
        assert_eq!(missing, b"Thrall\0".to_vec(), "the NAME, not a message");

        // An empty string is still a body: one terminator.
        assert_eq!(notification("").1, vec![0]);
    }

    /// The wrong-faction refusal is the opcode alone.
    #[test]
    fn the_wrong_faction_refusal_has_no_body() {
        let (opcode, body) = chat_wrong_faction();
        assert_eq!(u16::from(opcode), 0x0219);
        assert!(body.is_empty());
    }

    /// The enchant update brackets its two words with the ITEM guid and the PLAYER guid, in that
    /// order, and the duration is in SECONDS.
    ///
    /// Both guids are eight bytes, so swapping them yields a well-formed 24-byte packet that
    /// updates the wrong object's tooltip. Expected bytes from `SendItemEnchantTimeUpdate`
    /// (:1029-1033).
    #[test]
    fn the_enchant_update_puts_the_item_first_and_the_player_last() {
        let (opcode, body) = item_enchant_time_update(VICTIM, 1, 3600, ATTACKER);

        assert_eq!(u16::from(opcode), 0x01EB);
        let mut want = VICTIM.to_le_bytes().to_vec();
        want.extend_from_slice(&1_u32.to_le_bytes()); // TEMP_ENCHANTMENT_SLOT
        want.extend_from_slice(&3600_u32.to_le_bytes()); // one hour, in SECONDS
        want.extend_from_slice(&ATTACKER.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 8 + 4 + 4 + 8);
    }

    /// The damage shield names the VICTIM of the reflected damage first, then the wearer.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp (:2295-2298).
    #[test]
    fn the_damage_shield_names_the_victim_before_the_wearer() {
        let (opcode, body) = spell_damage_shield(VICTIM, ATTACKER, 12, 4);

        assert_eq!(u16::from(opcode), 0x024F);
        let mut want = VICTIM.to_le_bytes().to_vec();
        want.extend_from_slice(&ATTACKER.to_le_bytes());
        want.extend_from_slice(&12_u32.to_le_bytes());
        want.extend_from_slice(&4_u32.to_le_bytes()); // SPELL_SCHOOL_FROST
        assert_eq!(body, want);
    }

    /// The environmental log's resist is the one signed field in this module.
    ///
    /// A negative resist through a `u32` becomes a value near 4.3 billion, which the client shows
    /// as an absurd resisted amount. The type byte sits between the guid and the words, so a
    /// widened type would shift all three.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnvironmentalDamageLog` (:6960-6966).
    #[test]
    fn the_environmental_log_writes_a_signed_resist_after_a_one_byte_type() {
        let (opcode, body) = environmental_damage_log(VICTIM, 2, 480, 0, -35);

        assert_eq!(u16::from(opcode), 0x01FC);
        assert_eq!(body.len(), 8 + 1 + 4 + 4 + 4);
        assert_eq!(body.get(8), Some(&2), "DAMAGE_FALL, one byte");
        assert_eq!(body.get(9..13), Some(&480_u32.to_le_bytes()[..]), "damage");
        assert_eq!(body.get(13..17), Some(&0_u32.to_le_bytes()[..]), "absorb");
        assert_eq!(
            body.get(17..21),
            Some(&(-35_i32).to_le_bytes()[..]),
            "resist is signed",
        );
    }
}
