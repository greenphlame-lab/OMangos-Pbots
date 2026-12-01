//! NPC services: the banker's bag-slot purchase, the innkeeper's bind, the battlemaster's hello and
//! the petitioner's charter sale.

use shared::ObjectGuid;

use super::harness::TestMap;
use crate::entities::Entity;

/// Every packet opcode `who` was sent since the last drain.
fn opcodes(fixture: &mut TestMap, who: ObjectGuid) -> Vec<wire::ServerOpcode> {
    fixture.sent_opcodes(who)
}

/// A seventh bank bag slot is refused before the price lookup — silently, money kept — although the
/// shipped `BankBagSlotPrices.dbc` prices slots 7-12 (at 999,999,999 copper). Slot 6 still sells.
///
/// upstream: classic/src/game/Handlers/ItemHandler.cpp `WorldSession::HandleBuyBankSlotOpcode`
/// (:897-904, `if (slot > (BANK_SLOT_BAG_END - BANK_SLOT_BAG_START)) return;`)
#[tokio::test]
async fn a_seventh_bank_bag_slot_is_not_for_sale() {
    const RICH: u32 = 2_000_000_000;
    let mut fixture = TestMap::new().with_dbc(|dbc| {
        dbc.push_bank_bag_slot_price(6, 250_000);
        dbc.push_bank_bag_slot_price(7, 999_999_999);
    });
    let gm_level = crate::commands::GmCommand::Bank.required_level();
    let banked = |slots: u8| {
        move |p: &mut crate::entities::Player| {
            p.gm_level = gm_level;
            p.money = RICH;
            p.bank_bag_slots = slots;
        }
    };
    let six = fixture.spawn_player(banked(6));
    let five = fixture.spawn_player(banked(5));
    let state = |fixture: &mut TestMap, who| match fixture.map().sim.map.get(who) {
        Some(Entity::Player(p)) => (p.bank_bag_slots, p.money),
        _ => (u8::MAX, 0),
    };

    // A GM's self-guid `.bank` stands in for the banker (the same gate).
    fixture.map().buy_bank_slot(six, six);
    fixture.map().buy_bank_slot(five, five);

    assert_eq!(
        state(&mut fixture, six),
        (6, RICH),
        "no seventh slot, no charge"
    );
    assert!(
        !opcodes(&mut fixture, six).contains(&wire::opcodes::SMSG_BUY_BANK_SLOT_RESULT),
        "refused silently"
    );
    assert_eq!(
        state(&mut fixture, five),
        (6, RICH - 250_000),
        "the sixth still sells"
    );
}
