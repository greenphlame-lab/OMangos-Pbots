//! Moving, using, splitting and destroying inventory items, plus the two opcodes that carry a
//! [`SpellCastTargets`](super::spell_targets::SpellCastTargets) block.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_USE_ITEM` `0x0AB` | in | `u8` bag + `u8` slot + `u8` spell index + a targets block |
//! | `CMSG_OPEN_ITEM` `0x0AC` | in | `u8` bag + `u8` slot |
//! | `CMSG_AUTOEQUIP_ITEM` `0x10A` | in | `u8` source bag + `u8` source slot |
//! | `CMSG_AUTOSTORE_BAG_ITEM` `0x10B` | in | `u8` source bag + `u8` source slot + `u8` dest bag |
//! | `CMSG_SWAP_ITEM` `0x10C` | in | `u8` DEST bag + `u8` DEST slot + `u8` src bag + `u8` src slot |
//! | `CMSG_SWAP_INV_ITEM` `0x10D` | in | `u8` source slot + `u8` destination slot |
//! | `CMSG_SPLIT_ITEM` `0x10E` | in | src bag/slot + dest bag/slot + `u8` count |
//! | `CMSG_DESTROYITEM` `0x111` | in | `u8` bag + `u8` slot + `u8` count + **three ignored bytes** |
//! | `CMSG_CAST_SPELL` `0x12E` | in | `u32` spell id + a targets block |
//! | `CMSG_SET_AMMO` `0x268` | in | `u32` ammo item entry |
//! | `SMSG_INVENTORY_CHANGE_FAILURE` `0x112` | out | `u8` result (+ `u32` level, two guids, `u8` slot) |
//!
//! ## The refusal has THREE body shapes, chosen by its own result byte
//!
//! `Player::SendEquipError`'s reserve says so out loud — the one place in this migration where a
//! `WorldPacket` size argument is a documented case analysis rather than a guess:
//!
//! ```text
//! WorldPacket data(SMSG_INVENTORY_CHANGE_FAILURE,
//!     (msg == EQUIP_ERR_CANT_EQUIP_LEVEL_I ? 22 : (msg == EQUIP_ERR_OK ? 1 : 18)));
//! ```
//!
//! `EQUIP_ERR_OK` (`0`) is the result byte and NOTHING else — the whole tail sits inside
//! `if (msg != EQUIP_ERR_OK)`. `EQUIP_ERR_CANT_EQUIP_LEVEL_I` (`1`) prepends the item's
//! `RequiredLevel` before the two guids. Every other result is the plain 18-byte form.
//!
//! Both guids are FULL and both are written even when absent — `pItem ? pItem->GetObjectGuid() :
//! ObjectGuid()` produces eight zero bytes, not an omitted field. The swap paths are the only
//! callers that fill the second, and the ORDER carries meaning there: the src→dst refusal sends
//! `(pSrcItem, pDstItem)` and the dst→src refusal sends `(pDstItem, pSrcItem)`.
//!
//! ## Every slot is a bare `u8`, and none of them is range-checked here
//!
//! A bag index is `255` for "the player array itself" and `19..=22` for an equipped bag; a slot is
//! whatever the client's drag-and-drop produced. The reference reads all of them as plain `uint8`s
//! and lets `Player::GetItemByPos` / `IsValidPos` refuse an impossible pair one field deep, which
//! costs the click rather than the connection.
//!
//! ## Two families of trap in one file
//!
//! - **`CMSG_SWAP_ITEM` reads the DESTINATION first**: `dstbag`, `dstslot`, `srcbag`, `srcslot` —
//!   the reverse of `CMSG_SPLIT_ITEM`, which is source-first, and of every other opcode here.
//!   Four identical `u8`s means a transposition is invisible on length.
//! - **`CMSG_DESTROYITEM` is six bytes, not three.** The reference reads `bag, slot, count, data1,
//!   data2, data3` and never looks at the last three. They are still consumed — a reader that
//!   stops at three bytes leaves them in the buffer.

use std::io;

use super::spell_targets::{SpellCastTargets, read_spell_cast_targets};
use crate::opcodes::{SMSG_INVENTORY_CHANGE_FAILURE, ServerOpcode};
use crate::primitives::{read_u8, read_u32_le};

/// A parsed `CMSG_USE_ITEM`.
#[derive(Debug, Clone, PartialEq)]
pub struct UseItem {
    /// The bag the item is in (`255` = the player array itself).
    pub bag: u8,
    /// The slot within that bag.
    pub slot: u8,
    /// Which of the template's five spell slots to fire (`0` for a plain "use").
    pub spell_index: u8,
    /// The target block. A plain consumable sends an all-zero mask.
    pub targets: SpellCastTargets,
}

/// A parsed `CMSG_SWAP_ITEM`. Field names follow the reference's locals, **not** the wire order —
/// see [`read_swap_item`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapItem {
    /// The bag being moved out of.
    pub source_bag: u8,
    /// The slot being moved out of.
    pub source_slot: u8,
    /// The bag being moved into.
    pub dest_bag: u8,
    /// The slot being moved into.
    pub dest_slot: u8,
}

/// A parsed `CMSG_SPLIT_ITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitItem {
    /// The bag being split from.
    pub source_bag: u8,
    /// The slot being split from.
    pub source_slot: u8,
    /// The bag the new stack lands in.
    pub dest_bag: u8,
    /// The slot the new stack lands in.
    pub dest_slot: u8,
    /// How many units to move. A plain `u8`; the reference's `count == 0` refusal is the
    /// handler's.
    pub count: u8,
}

/// A parsed `CMSG_DESTROYITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DestroyItem {
    /// The bag the item is in.
    pub bag: u8,
    /// The slot within that bag.
    pub slot: u8,
    /// How many to destroy. `0` means the whole stack — the reference's own branch, not a
    /// rejection.
    pub count: u8,
}

/// `EQUIP_ERR_OK` — the result that sends a ONE-BYTE body.
/// upstream: classic/src/game/Entities/Item.h:43.
pub const EQUIP_ERR_OK: u8 = 0;
/// `EQUIP_ERR_CANT_EQUIP_LEVEL_I` — the result that prepends a required-level word.
/// upstream: classic/src/game/Entities/Item.h:44.
pub const EQUIP_ERR_CANT_EQUIP_LEVEL_I: u8 = 1;

/// `SMSG_INVENTORY_CHANGE_FAILURE` — the refusal behind every blocked equip, store, split or swap.
///
/// Three body shapes, chosen by `result`; see the module doc. `item` and `item2` are FULL guids
/// and are written even when zero — the reference's `pItem ? … : ObjectGuid()` produces eight zero
/// bytes rather than omitting the field. `required_level` is read only for
/// [`EQUIP_ERR_CANT_EQUIP_LEVEL_I`] and ignored otherwise, matching the reference's `if`.
///
/// `slot` is the target bag's slot, which the reference writes for every non-OK result and reads
/// meaningfully only for `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendEquipError` (:11094-11119).
#[must_use]
pub fn inventory_change_failure(
    result: u8,
    required_level: u32,
    item: u64,
    item2: u64,
    slot: u8,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(22);
    body.push(result);
    if result != EQUIP_ERR_OK {
        if result == EQUIP_ERR_CANT_EQUIP_LEVEL_I {
            body.extend_from_slice(&required_level.to_le_bytes());
        }
        body.extend_from_slice(&item.to_le_bytes());
        body.extend_from_slice(&item2.to_le_bytes());
        body.push(slot);
    }
    (SMSG_INVENTORY_CHANGE_FAILURE, body)
}

/// Parses `CMSG_USE_ITEM`: three slot bytes, then the shared target block.
///
/// The caster is the session's player, so the target block's item arm is live (see
/// [`read_spell_cast_targets`]).
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleUseItemOpcode`
/// (:35-38, :117) — `uint8 bagIndex, slot; uint8 spell_index; recvPacket >> bagIndex >> slot >>
/// spell_index;` … `recvPacket >> targets.ReadForCaster(pUser);`
///
/// # Errors
/// Returns the underlying I/O error if the body ends before a field the header or the mask
/// promised.
pub fn read_use_item(body: &[u8]) -> io::Result<UseItem> {
    let mut r = body;
    let bag = read_u8(&mut r)?;
    let slot = read_u8(&mut r)?;
    let spell_index = read_u8(&mut r)?;
    let targets = read_spell_cast_targets(&mut r, true)?;
    Ok(UseItem {
        bag,
        slot,
        spell_index,
        targets,
    })
}

/// Parses `CMSG_CAST_SPELL`: the spell id, then the shared target block.
///
/// The spell id is a plain `uint32`. The reference looks it up afterwards and drops the request
/// on a miss; an id this server has never heard of is a handler decision.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCastSpellOpcode` —
/// `uint32 spellId; recvPacket >> spellId;` … `recvPacket >> targets.ReadForCaster(_player);`
///
/// # Errors
/// Returns the underlying I/O error if the body ends before a field the id or the mask promised.
pub fn read_cast_spell(body: &[u8]) -> io::Result<(u32, SpellCastTargets)> {
    let mut r = body;
    let spell_id = read_u32_le(&mut r)?;
    let targets = read_spell_cast_targets(&mut r, true)?;
    Ok((spell_id, targets))
}

/// Parses the `{bag, slot}` bodies of `CMSG_OPEN_ITEM` and `CMSG_AUTOEQUIP_ITEM`.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleOpenItemOpcode`
/// (:164-166) and classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleAutoEquipItemOpcode` (:144-146) — `uint8 srcbag, srcslot; recv_data >>
/// srcbag >> srcslot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than two bytes.
pub fn read_bag_and_slot(body: &[u8]) -> io::Result<(u8, u8)> {
    let mut r = body;
    let bag = read_u8(&mut r)?;
    let slot = read_u8(&mut r)?;
    Ok((bag, slot))
}

/// Parses `CMSG_SWAP_INV_ITEM`: two player-array slots, **source first**. No bag index — this is
/// the paper-doll / backpack move, where both ends live in the player's own slot array.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleSwapInvItemOpcode`
/// (:65-67) — `uint8 srcslot, dstslot; recv_data >> srcslot >> dstslot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than two bytes.
pub fn read_swap_inv_item(body: &[u8]) -> io::Result<(u8, u8)> {
    read_bag_and_slot(body)
}

/// Parses `CMSG_AUTOSTORE_BAG_ITEM`: where the item is, then which bag to stuff it into.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleAutoStoreBagItemOpcode` (:812-814) — `uint8 srcbag, srcslot, dstbag;
/// recv_data >> srcbag >> srcslot >> dstbag;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than three bytes.
pub fn read_autostore_bag_item(body: &[u8]) -> io::Result<(u8, u8, u8)> {
    let mut r = body;
    let source_bag = read_u8(&mut r)?;
    let source_slot = read_u8(&mut r)?;
    let dest_bag = read_u8(&mut r)?;
    Ok((source_bag, source_slot, dest_bag))
}

/// Parses `CMSG_SWAP_ITEM`.
///
/// **The destination is on the wire FIRST.** `recv_data >> dstbag >> dstslot >> srcbag >> srcslot;`
/// — the opposite of [`read_split_item`] two opcodes away, and all four fields are `u8`s, so a
/// transposition costs nothing in length and swaps the two ends of every drag.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleSwapItem` (:114-116).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than four bytes.
pub fn read_swap_item(body: &[u8]) -> io::Result<SwapItem> {
    let mut r = body;
    let dest_bag = read_u8(&mut r)?;
    let dest_slot = read_u8(&mut r)?;
    let source_bag = read_u8(&mut r)?;
    let source_slot = read_u8(&mut r)?;
    Ok(SwapItem {
        source_bag,
        source_slot,
        dest_bag,
        dest_slot,
    })
}

/// Parses `CMSG_SPLIT_ITEM`: **source first**, then the destination, then the count.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleSplitItemOpcode`
/// (:33-35) — `uint8 srcbag, srcslot, dstbag, dstslot, count; recv_data >> srcbag >> srcslot >>
/// dstbag >> dstslot >> count;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than five bytes.
pub fn read_split_item(body: &[u8]) -> io::Result<SplitItem> {
    let mut r = body;
    let source_bag = read_u8(&mut r)?;
    let source_slot = read_u8(&mut r)?;
    let dest_bag = read_u8(&mut r)?;
    let dest_slot = read_u8(&mut r)?;
    let count = read_u8(&mut r)?;
    Ok(SplitItem {
        source_bag,
        source_slot,
        dest_bag,
        dest_slot,
        count,
    })
}

/// Parses `CMSG_DESTROYITEM`.
///
/// **Six bytes, not three.** The reference reads `bag, slot, count, data1, data2, data3` and never
/// uses the last three; they are consumed here for the same reason — leaving them in the buffer is
/// how a reader that "only needs three fields" silently disagrees with the frame it was given.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleDestroyItemOpcode`
/// (:242-244) — `uint8 bag, slot, count, data1, data2, data3; recv_data >> bag >> slot >> count >>
/// data1 >> data2 >> data3;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than six bytes.
pub fn read_destroy_item(body: &[u8]) -> io::Result<DestroyItem> {
    let mut r = body;
    let bag = read_u8(&mut r)?;
    let slot = read_u8(&mut r)?;
    let count = read_u8(&mut r)?;
    // Read and dropped, exactly as the reference does — but READ.
    let _data1 = read_u8(&mut r)?;
    let _data2 = read_u8(&mut r)?;
    let _data3 = read_u8(&mut r)?;
    Ok(DestroyItem { bag, slot, count })
}

/// Parses `CMSG_SET_AMMO`: the item ENTRY of the ammo stack, not a guid or a slot.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleSetAmmoOpcode`
/// (:1017-1019) — `uint32 item; recv_data >> item;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than four bytes.
pub fn read_set_ammo(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal's three body shapes, each against the length the reference's own reserve names.
    ///
    /// The reserve is a documented case analysis — `msg == CANT_EQUIP_LEVEL_I ? 22 : (msg == OK ?
    /// 1 : 18)` — so for once it IS the body size, three times over. Getting the level word onto
    /// the wrong result shifts both guids by four and stays well-formed.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendEquipError` (:11097-11116).
    #[test]
    fn the_refusal_has_three_shapes_chosen_by_its_result_byte() {
        // OK: the byte alone. Everything after it is inside `if (msg != EQUIP_ERR_OK)`.
        let (opcode, ok) = inventory_change_failure(EQUIP_ERR_OK, 40, 0x11, 0x22, 3);
        assert_eq!(u16::from(opcode), 0x0112);
        assert_eq!(ok, vec![0], "no guids, no slot byte");

        // CANT_EQUIP_LEVEL_I: the level word before the guids.
        let (_, level) = inventory_change_failure(EQUIP_ERR_CANT_EQUIP_LEVEL_I, 40, 0, 0, 0);
        assert_eq!(level.len(), 22);
        assert_eq!(level.get(1..5), Some(&40_u32.to_le_bytes()[..]));

        // Anything else: result, two guids, slot.
        let (_, plain) = inventory_change_failure(4, 40, 0x11, 0x22, 3);
        assert_eq!(plain.len(), 18, "the level word is NOT written");
        assert_eq!(plain.get(1..9), Some(&0x11_u64.to_le_bytes()[..]));
        assert_eq!(plain.get(9..17), Some(&0x22_u64.to_le_bytes()[..]));
        assert_eq!(plain.last(), Some(&3), "the target bag's slot");
    }

    /// An absent item is eight ZERO bytes, not an omitted field.
    ///
    /// upstream: `data << (pItem ? pItem->GetObjectGuid() : ObjectGuid());` — `ObjectGuid()` is a
    /// zero guid, and the `<<` writes it whole.
    #[test]
    fn an_absent_item_still_occupies_its_eight_bytes() {
        let (_, body) = inventory_change_failure(4, 0, 0, 0, 0);
        assert_eq!(body.len(), 18);
        assert_eq!(body.get(1..17), Some(&[0_u8; 16][..]));
    }
    use crate::server::spell_targets::{TARGET_FLAG_GAMEOBJECT, TARGET_FLAG_UNIT};

    /// The four two-byte and three-byte slot bodies, each read in the reference's order.
    #[test]
    fn the_slot_bodies_read_in_the_reference_order() {
        // Arrange / Act / Assert
        assert_eq!(read_bag_and_slot(&[255, 23]).expect("2 bytes"), (255, 23));
        assert_eq!(read_swap_inv_item(&[5, 9]).expect("2 bytes"), (5, 9));
        assert_eq!(
            read_autostore_bag_item(&[255, 23, 19]).expect("3 bytes"),
            (255, 23, 19)
        );
        assert!(read_bag_and_slot(&[1]).is_err());
        assert!(read_autostore_bag_item(&[1, 2]).is_err());
    }

    /// `CMSG_SWAP_ITEM` puts the DESTINATION first. Distinct values in all four slots, so reading
    /// them source-first fails on every field rather than on none.
    #[test]
    fn a_swap_reads_the_destination_before_the_source() {
        // Arrange: on the wire — dstbag 1, dstslot 2, srcbag 3, srcslot 4.
        let body = [1_u8, 2, 3, 4];

        // Act
        let read = read_swap_item(&body).expect("4 bytes");

        // Assert
        assert_eq!(
            read,
            SwapItem {
                dest_bag: 1,
                dest_slot: 2,
                source_bag: 3,
                source_slot: 4,
            }
        );
        assert!(read_swap_item(&[1, 2, 3]).is_err());
    }

    /// `CMSG_SPLIT_ITEM` puts the SOURCE first — the opposite of its neighbour, on the same four
    /// `u8`s. Asserted against the swap above so the two orders are pinned side by side.
    #[test]
    fn a_split_reads_the_source_before_the_destination() {
        // Arrange: the identical four bytes the swap test uses, plus a count.
        let body = [1_u8, 2, 3, 4, 7];

        // Act
        let read = read_split_item(&body).expect("5 bytes");

        // Assert
        assert_eq!(
            read,
            SplitItem {
                source_bag: 1,
                source_slot: 2,
                dest_bag: 3,
                dest_slot: 4,
                count: 7,
            }
        );
        let swap = read_swap_item(&body).expect("the first four bytes");
        assert_eq!(
            (swap.source_bag, swap.source_slot),
            (read.dest_bag, read.dest_slot),
            "the two opcodes read the same bytes into opposite ends"
        );
        assert!(read_split_item(&[1, 2, 3, 4]).is_err());
    }

    /// A count of zero parses. The reference treats it as "the whole stack" on destroy, and its
    /// `count` guards on split are handler decisions taken after the read.
    #[test]
    fn a_zero_count_parses_on_both_the_split_and_the_destroy() {
        // Arrange / Act / Assert
        assert_eq!(read_split_item(&[1, 2, 3, 4, 0]).expect("5 bytes").count, 0);
        assert_eq!(
            read_destroy_item(&[1, 2, 0, 0, 0, 0])
                .expect("6 bytes")
                .count,
            0
        );
    }

    /// The destroy body is SIX bytes: three fields plus three the reference reads and ignores. A
    /// three-byte reader would accept a three-byte frame the client never sends and leave three
    /// bytes unread on the one it does.
    #[test]
    fn a_destroy_consumes_three_trailing_bytes_it_never_uses() {
        // Arrange / Act
        let read = read_destroy_item(&[19, 3, 5, 0xAA, 0xBB, 0xCC]).expect("6 bytes");

        // Assert
        assert_eq!(
            read,
            DestroyItem {
                bag: 19,
                slot: 3,
                count: 5
            }
        );
        assert!(
            read_destroy_item(&[19, 3, 5]).is_err(),
            "three bytes is not a destroy body"
        );
    }

    /// The ammo body is one `u32` entry id, not a guid.
    #[test]
    fn the_ammo_body_is_one_item_entry() {
        // Arrange / Act / Assert: 2512 is Rough Arrow.
        assert_eq!(
            read_set_ammo(&2512_u32.to_le_bytes()).expect("4 bytes"),
            2512
        );
        assert!(read_set_ammo(&[0, 0, 0]).is_err());
    }

    /// A plain consumable: three slot bytes then a zero mask, five bytes total — and the target
    /// block is empty, not absent.
    #[test]
    fn a_plain_use_is_three_slot_bytes_and_an_empty_target_block() {
        // Arrange
        let body =
            crate::messages::use_item(255, 23, 0, crate::messages::UseItemTarget::SelfImplicit);

        // Act
        let read = read_use_item(&body).expect("5 bytes");

        // Assert
        assert_eq!(body.len(), 5);
        assert_eq!((read.bag, read.slot, read.spell_index), (255, 23, 0));
        assert_eq!(read.targets.mask, 0);
        assert_eq!(read.targets.entity(), None);
    }

    /// A key used at a locked chest: the same three slot bytes and a GAMEOBJECT target. Read back
    /// from benilla's own client-side builder, written independently from vmangos.
    #[test]
    fn a_key_in_a_lock_carries_a_gameobject_target() {
        // Arrange
        let go = 0xF110_0000_0000_00AA_u64;
        let body = crate::messages::use_item(19, 2, 0, crate::messages::UseItemTarget::Object(go));

        // Act
        let read = read_use_item(&body).expect("slot bytes + mask + packed guid");

        // Assert
        assert_eq!(read.targets.mask, TARGET_FLAG_GAMEOBJECT);
        assert_eq!(read.targets.gameobject, Some(go));
        assert_eq!(read.targets.entity(), Some(go));
    }

    /// `CMSG_CAST_SPELL` is the spell id then the same block — cross-checked against benilla's
    /// builder for a unit-targeted cast.
    #[test]
    fn a_cast_is_a_spell_id_then_the_target_block() {
        // Arrange
        let target = 0xF130_0000_0001_2345_u64;
        let body = crate::messages::cast_spell(133, Some(target));

        // Act
        let (spell_id, targets) = read_cast_spell(&body).expect("id + mask + packed guid");

        // Assert
        assert_eq!(spell_id, 133);
        assert_eq!(targets.mask, TARGET_FLAG_UNIT);
        assert_eq!(targets.unit, Some(target));
        assert!(read_cast_spell(&[0, 0, 0]).is_err());
    }

    /// A gathering cast: the spell id then a GAMEOBJECT target, which `entity()` surfaces the same
    /// way a unit target is surfaced.
    #[test]
    fn a_gathering_cast_targets_a_gameobject() {
        // Arrange
        let node = 0xF110_0000_0000_0BAD_u64;
        let body = crate::messages::cast_spell_gameobject(2575, node);

        // Act
        let (spell_id, targets) = read_cast_spell(&body).expect("id + mask + packed guid");

        // Assert
        assert_eq!(spell_id, 2575);
        assert_eq!(targets.gameobject, Some(node));
        assert_eq!(targets.unit, None);
        assert_eq!(targets.entity(), Some(node));
    }

    /// A self-cast is the id and a bare zero mask — six bytes, the shortest cast body there is.
    #[test]
    fn a_self_cast_is_six_bytes() {
        // Arrange
        let body = crate::messages::cast_spell(1459, None);

        // Act
        let (spell_id, targets) = read_cast_spell(&body).expect("id + zero mask");

        // Assert
        assert_eq!(body.len(), 6);
        assert_eq!(spell_id, 1459);
        assert_eq!(targets, SpellCastTargets::default());
    }
}
