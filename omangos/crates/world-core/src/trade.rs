//! Player-to-player trading: the per-side offer and the trade-window serialization.
//!
//! Trading is map-local — both players stand within [`TRADE_DISTANCE`] on the same map, so the
//! state lives on the owning map task as a pair of [`TradeData`] (one per player, mirroring
//! `Player::m_trade`). This module is the pure model: the offer a player has placed and the
//! `SMSG_TRADE_STATUS_EXTENDED` frame ([`wire::server::trade::trade_status_extended`]) that shows
//! it to the partner. The map task drives the handshake and performs the atomic item/gold swap.
//! upstream: `game/Trade/TradeHandler.cpp` + `TradeData` in `Entities/Player.h`.

use shared::ObjectGuid;

/// Trade slots in the window (`TradeSlots`): 0–5 change hands, 6 is the non-traded slot the client
/// uses as the target of an applied enchant. upstream: `TRADE_SLOT_COUNT`.
pub const TRADE_SLOT_COUNT: usize = 7;
/// The first slots that actually move to the partner. upstream: `TRADE_SLOT_TRADED_COUNT`.
pub const TRADE_SLOT_TRADED_COUNT: usize = 6;
/// The non-traded ("enchant target") slot. upstream: `TRADE_SLOT_NONTRADED`.
pub const TRADE_SLOT_NONTRADED: u8 = 6;
/// How close the two players must stay for the trade to proceed. upstream: `TRADE_DISTANCE`.
pub const TRADE_DISTANCE: f32 = 11.11;

/// `TradeStatus` value the `CMSG_IGNORE_TRADE` rejection reports. upstream: `TRADE_STATUS_IGNORE_YOU`.
pub const REJECT_IGNORE: u8 = 14;
/// `TradeStatus` value the `CMSG_BUSY_TRADE` rejection reports. upstream: `TRADE_STATUS_BUSY`.
pub const REJECT_BUSY: u8 = 0;

/// One side's pending offer. Both players in a trade hold one; `trader` points at the other party.
/// upstream: the `TradeData` a player carries while `m_trade` is set.
#[derive(Debug, Clone)]
pub struct TradeData {
    /// The other party to this trade.
    pub trader: ObjectGuid,
    /// The item placed in each trade slot (by item guid), or `None` for an empty slot.
    pub items: [Option<ObjectGuid>; TRADE_SLOT_COUNT],
    /// Copper this side has placed in the gold field.
    pub money: u32,
    /// Whether this side has pressed Accept (cleared whenever either side changes their offer).
    pub accepted: bool,
    /// A spell (an enchant) this side has cast onto the *partner's* non-traded slot item, applied
    /// when the trade completes; `0` when none. upstream: `TradeData::m_spell`.
    pub spell: u32,
    /// The item whose on-use spell [`spell`](Self::spell) is — a sharpening stone or poison used
    /// on the partner's will-not-be-traded item — consumed when the spell runs at completion;
    /// `None` for a plain spell. upstream: `TradeData::m_spellCastItem`.
    pub spell_cast_item: Option<ObjectGuid>,
}

impl TradeData {
    /// A fresh, empty offer against `trader`.
    #[must_use]
    pub fn new(trader: ObjectGuid) -> Self {
        Self {
            trader,
            items: [None; TRADE_SLOT_COUNT],
            money: 0,
            accepted: false,
            spell: 0,
            spell_cast_item: None,
        }
    }

    /// Whether `item` is already placed in any of this side's slots (the anti-double-place check).
    /// upstream: `TradeData::HasItem`.
    #[must_use]
    pub fn has_item(&self, item: ObjectGuid) -> bool {
        self.items.contains(&Some(item))
    }

    /// The item guids this side actually trades away (the first [`TRADE_SLOT_TRADED_COUNT`] slots).
    pub fn traded_items(&self) -> impl Iterator<Item = ObjectGuid> + '_ {
        self.items[..TRADE_SLOT_TRADED_COUNT]
            .iter()
            .filter_map(|slot| *slot)
    }
}

/// The display data the window needs for one placed item, gathered from the live item plus its
/// template. upstream: the per-item fields `SendUpdateTrade` reads off `Item`/`ItemPrototype`.
#[derive(Debug, Clone, Copy)]
pub struct TradeSlotInfo {
    /// `item_template.entry`.
    pub entry: u32,
    /// `item_template.displayid` (the window icon).
    pub display_id: u32,
    /// Stack size.
    pub count: u32,
    /// Remaining spell charges.
    pub spell_charges: u32,
    /// Maximum durability (`0` for indestructible items).
    pub max_durability: u32,
    /// Current durability.
    pub durability: u32,
    /// Permanent enchant id in the item's perm slot (`0` when none). upstream:
    /// `item->GetEnchantmentId(PERM_ENCHANTMENT_SLOT)`.
    pub enchantment: u32,
    /// Rolled random-property id — the "of the …" suffix (`0` for a plain item). upstream:
    /// `item->GetItemRandomPropertyId()`.
    pub random_properties_id: u32,
}

/// Builds the `SMSG_TRADE_STATUS_EXTENDED` frame describing `offer`. `self_player` is the wire's
/// "is this your own window" flag (the partner always sees the changer's offer with it set, the way
/// `WorldSession::SendUpdateTrade(true)` does). `info` resolves the live display data for each
/// placed item; a slot whose item has vanished serializes empty. upstream: `SendUpdateTrade`.
#[must_use]
pub fn extended_update(
    self_player: bool,
    offer: &TradeData,
    info: impl Fn(ObjectGuid) -> Option<TradeSlotInfo>,
) -> (wire::ServerOpcode, Vec<u8>) {
    let mut slots: [Option<wire::server::trade::TradeSlotItem>; TRADE_SLOT_COUNT] =
        [None; TRADE_SLOT_COUNT];
    for (slot, placed) in slots.iter_mut().zip(offer.items.iter()) {
        if let Some(item) = placed.and_then(&info) {
            *slot = Some(wire::server::trade::TradeSlotItem {
                entry: item.entry,
                display_id: item.display_id,
                count: item.count,
                // `wrapped`, `gift_creator`, `creator`, `suffix_factor` and `lock_id` stay
                // zeroed: this port models neither gift-wrapping, an item's creator guid, the
                // suffix factor, nor the prototype lock id on its owned items. upstream: the
                // matching `SendUpdateTrade` fields (left for when that instance state is
                // modeled).
                wrapped: false,
                gift_creator: 0,
                perm_enchant: item.enchantment,
                creator: 0,
                charges: item.spell_charges,
                suffix_factor: 0,
                random_property_id: item.random_properties_id,
                lock_id: 0,
                max_durability: item.max_durability,
                durability: item.durability,
            });
        }
    }
    // An enchant cast onto the partner's non-traded slot rides here until completion.
    wire::server::trade::trade_status_extended(self_player, offer.money, offer.spell, &slots)
}

#[cfg(test)]
mod tests {
    // Fixed-index access into the 7-slot offer reads clearly in tests.
    #![expect(clippy::indexing_slicing)]
    use super::*;
    use shared::HighGuid;

    fn item_guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Item, counter)
    }

    fn player_guid(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    #[test]
    fn has_item_detects_a_placed_item() {
        // Arrange
        let mut offer = TradeData::new(player_guid(2));
        offer.items[0] = Some(item_guid(10));

        // Act / Assert
        assert!(offer.has_item(item_guid(10)));
        assert!(!offer.has_item(item_guid(11)));
    }

    #[test]
    fn traded_items_excludes_the_non_traded_slot() {
        // Arrange
        let mut offer = TradeData::new(player_guid(2));
        offer.items[0] = Some(item_guid(10));
        offer.items[TRADE_SLOT_NONTRADED as usize] = Some(item_guid(99));

        // Act
        let traded: Vec<ObjectGuid> = offer.traded_items().collect();

        // Assert
        assert_eq!(traded, vec![item_guid(10)], "slot 6 never changes hands");
    }

    #[test]
    fn extended_update_carries_money_and_item_display() {
        // Arrange
        let mut offer = TradeData::new(player_guid(2));
        offer.money = 1234;
        offer.items[1] = Some(item_guid(10));
        let info = |guid: ObjectGuid| {
            (guid == item_guid(10)).then_some(TradeSlotInfo {
                entry: 4242,
                display_id: 777,
                count: 3,
                spell_charges: 0,
                max_durability: 50,
                durability: 40,
                enchantment: 2564,
                random_properties_id: 711,
            })
        };

        // Act
        let (opcode, body) = extended_update(true, &offer, info);

        // Assert
        assert_eq!(opcode, wire::SMSG_TRADE_STATUS_EXTENDED);
        let parsed = wire::messages::parse_server(opcode.get(), &body)
            .expect("the extended snapshot parses");
        let wire::messages::ServerPacket::TradeStatusExtended { state } = parsed else {
            panic!("expected TradeStatusExtended");
        };
        assert!(state.their_window);
        assert_eq!(state.gold, 1234);
        let slot1 = state.slots[1].expect("slot 1 was populated");
        assert_eq!(slot1.entry, 4242);
        assert_eq!(slot1.display_id, 777);
        assert_eq!(slot1.count, 3);
        assert!(state.slots[0].is_none(), "empty slots stay empty");
    }

    #[test]
    fn extended_update_carries_enchant_and_random_property() {
        // Arrange
        let mut offer = TradeData::new(player_guid(2));
        offer.items[0] = Some(item_guid(10));
        let info = |_: ObjectGuid| {
            Some(TradeSlotInfo {
                entry: 4242,
                display_id: 777,
                count: 1,
                spell_charges: 0,
                max_durability: 0,
                durability: 0,
                enchantment: 2564,
                random_properties_id: 711,
            })
        };

        // Act
        let (opcode, body) = extended_update(true, &offer, info);

        // Assert
        let parsed = wire::messages::parse_server(opcode.get(), &body)
            .expect("the extended snapshot parses");
        let wire::messages::ServerPacket::TradeStatusExtended { state } = parsed else {
            panic!("expected TradeStatusExtended");
        };
        let slot0 = state.slots[0].expect("slot 0 was populated");
        assert_eq!(slot0.perm_enchant, 2564);
        assert_eq!(slot0.random_prop_id, 711);
    }
}
