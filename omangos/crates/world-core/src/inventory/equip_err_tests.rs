//! The hand-written goldens for [`super::equip_err`]'s generated table.
//!
//! The three codes this port sends today, plus the success arm and both ends of the table, read
//! off `Item.h` a second time. A wrong number shows the player a different refusal sentence and
//! nothing else changes.
//!
//! upstream: classic/src/game/Entities/Item.h `enum InventoryResult`

use super::InventoryResult;

/// The values in use, and the table's boundaries.
#[test]
fn the_reference_values() {
    for (name, result, want) in [
        ("EQUIP_ERR_OK", InventoryResult::OK, 0),
        (
            "EQUIP_ERR_CANT_EQUIP_LEVEL_I",
            InventoryResult::CANT_EQUIP_LEVEL_I,
            1,
        ),
        (
            "EQUIP_ERR_CANT_CARRY_MORE_OF_THIS",
            InventoryResult::CANT_CARRY_MORE_OF_THIS,
            17,
        ),
        (
            "EQUIP_ERR_NOT_ENOUGH_MONEY",
            InventoryResult::NOT_ENOUGH_MONEY,
            29,
        ),
        (
            "EQUIP_ERR_INVENTORY_FULL",
            InventoryResult::INVENTORY_FULL,
            50,
        ),
    ] {
        assert_eq!(result.get(), want, "{name} is {want}");
    }
}

/// A code the reference's table does not name still travels: the field is a byte.
#[test]
fn an_unnamed_code_survives() {
    assert_eq!(InventoryResult::from_raw(0xFE).get(), 0xFE);
}
