//! Per-map vendor-buyback state, extracted from [`MapState`](super::MapState).
//!
//! Each player's 12-slot vendor buyback ring, its rotating write cursor, and the monotonic overwrite
//! age — grouped into one owned sub-struct. Pure data grouping; the buyback/vendor handlers stay on
//! `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use shared::ObjectGuid;

use super::BuybackEntry;

/// A map's vendor-buyback state.
///
/// The ring is per-map here because every other piece of live player state is, but upstream keeps it
/// on the `Player` object (`m_items[BUYBACK_SLOT_START..BUYBACK_SLOT_END]` + the
/// `PLAYER_FIELD_VENDORBUYBACK` field triples). That difference is invisible only because a far
/// teleport hands the ring over: `MapState::leave` lifts it onto the departing player as an
/// [`entities::CarriedBuyback`](crate::entities::CarriedBuyback) and `MapState::enter` reinstalls it
/// on the far side. A logout, which really does end the session, still destroys it.
#[derive(Default)]
pub(crate) struct BuybackState {
    /// Each player's 12-slot buyback ring (in-memory; cleared at logout like the reference).
    pub(crate) rings: HashMap<ObjectGuid, [Option<BuybackEntry>; 12]>,
    /// Per-player rotating write cursor into the buyback ring (`m_currentBuybackSlot`, 0-based):
    /// a fresh sale lands here, advancing to slot 11 then sticking. upstream:
    /// `Player::AddItemToBuyBackSlot`.
    pub(crate) cursor: HashMap<ObjectGuid, usize>,
    /// Monotonic age for buyback overwrites.
    pub(crate) seq: u64,
}

#[cfg(test)]
mod tests {
    use shared::ObjectGuid;

    use crate::entities::{Entity, OwnedItem, Player};
    use crate::world::harness::TestMap;

    /// `BUYBACK_SLOT_START` — the wire slot the client names for ring index 0.
    const BUYBACK_SLOT_START: u32 = 69;

    /// A friendly vendor standing on `who` to name in `CMSG_BUYBACK_ITEM`:
    /// `WorldSession::HandleBuybackItem` runs `GetNPCIfCanInteractWith(vendorGuid,
    /// UNIT_NPC_FLAG_VENDOR)` before it looks at the ring, so the guid must be a real vendor in reach.
    fn vendor(map: &mut TestMap, who: ObjectGuid) -> ObjectGuid {
        let at = map
            .map()
            .sim
            .map
            .get(who)
            .map(Entity::position)
            .expect("the buyer is on the map");
        map.spawn_creature(move |creature| {
            creature.position = at;
            creature.faction = 1;
            creature.npc_flags = crate::world::npcflag::VENDOR;
        })
    }

    /// A map that can build a self create-object (`enter` refuses a race the dbc does not know),
    /// with the player's faction template friendly to itself so a vendor of it can be addressed.
    fn arrival_map(map_id: u32) -> TestMap {
        TestMap::new().with_map_id(map_id, 0).with_dbc(|dbc| {
            dbc.push_race(1, 49, 50, 1);
            dbc.push_faction_template(1, 10, 0b01, 0b01, 0);
        })
    }

    /// Sells `item` into `who`'s ring on `map` through the real parking path.
    fn park(map: &mut TestMap, who: ObjectGuid, item: OwnedItem, price: u32) {
        map.map().add_to_buyback(who, item, price);
    }

    /// The first `count` ring slots of `who` on `map`, each as the item guid counter parked there.
    fn occupants(map: &mut TestMap, who: ObjectGuid, count: usize) -> Vec<Option<u32>> {
        map.map()
            .sim
            .buyback
            .rings
            .get(&who)
            .expect("the player must own a buyback ring")
            .iter()
            .take(count)
            .map(|slot| slot.as_ref().map(|entry| entry.item.guid.counter()))
            .collect()
    }

    /// The item guid counter parked in ring slot `index` of `who` on `map`.
    fn occupant(map: &mut TestMap, who: ObjectGuid, index: usize) -> Option<u32> {
        occupants(map, who, index + 1)
            .into_iter()
            .nth(index)
            .flatten()
    }

    /// The client-facing expiry stamp on ring slot 0 of `who` on `map`.
    fn slot_stamp(map: &mut TestMap, who: ObjectGuid) -> Option<u32> {
        map.map()
            .sim
            .buyback
            .rings
            .get(&who)
            .and_then(|ring| ring.first())
            .and_then(Option::as_ref)
            .map(|entry| entry.stamp)
    }

    /// The entries `who` currently owns on `map`, by item guid counter.
    fn carried_items(map: &mut TestMap, who: ObjectGuid) -> Vec<u32> {
        match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .map(|item| item.guid.counter())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A player who sold something and then took a portal must still find it in the buyback tab —
    /// the reference keeps the ring on the `Player` object that `Player::TeleportTo` moves, so a map
    /// change is not a session end. Driven through the real departure/arrival pair (`leave` with
    /// `logging_out = false`, then `enter` on a *different* map), and proved by actually buying the
    /// item back on the far side.
    #[tokio::test]
    async fn a_sold_item_can_still_be_bought_back_after_a_far_teleport() {
        // Arrange: a player on map 0 with one item parked in the buyback tab.
        let mut source = arrival_map(0);
        let who = source.spawn_player(|player| player.money = 10_000);
        park(&mut source, who, OwnedItem::test_dummy(4242), 25);

        // Act: the far-teleport pair — leave map 0 as a transfer, arrive on map 1.
        let player = source
            .map()
            .leave(who, false)
            .await
            .expect("the teleporting player must be handed back");
        let mut destination = arrival_map(1);
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        destination
            .map()
            .enter(player, session, crate::world::EnterState::default());
        let vendor_guid = vendor(&mut destination, who);
        destination
            .map()
            .buyback_item(who, vendor_guid, BUYBACK_SLOT_START);

        // Assert: the sold item is back in the player's bags, bought on the map they teleported to.
        assert_eq!(
            carried_items(&mut destination, who),
            vec![4242],
            "a far teleport must not empty the buyback tab"
        );
    }

    /// The ring's write cursor rides along too: `m_currentBuybackSlot` is a `Player` member like the
    /// slots themselves, and it decides where the next sale lands. The arrangement leaves slot 0
    /// free with the cursor parked at slot 2, so a cursor that reset to 0 would be visible — the
    /// post-hop sale would land in slot 0 instead of slot 2.
    #[tokio::test]
    async fn the_buyback_write_cursor_survives_a_far_teleport() {
        // Arrange: two sales advance the cursor to slot 2; buying the first back frees slot 0
        // without moving the cursor (it already points at an empty slot).
        let mut source = arrival_map(0);
        let who = source.spawn_player(|player| player.money = 10_000);
        park(&mut source, who, OwnedItem::test_dummy(1), 5);
        park(&mut source, who, OwnedItem::test_dummy(2), 5);
        let vendor_guid = vendor(&mut source, who);
        source
            .map()
            .buyback_item(who, vendor_guid, BUYBACK_SLOT_START);

        // Act.
        let player = source
            .map()
            .leave(who, false)
            .await
            .expect("the teleporting player must be handed back");
        let mut destination = arrival_map(1);
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        destination
            .map()
            .enter(player, session, crate::world::EnterState::default());
        park(&mut destination, who, OwnedItem::test_dummy(3), 5);

        // Assert: the sale after the hop resumed at the carried cursor (slot 2), leaving the freed
        // slot 0 untouched.
        assert_eq!(
            occupants(&mut destination, who, 3),
            vec![None, Some(2), Some(3)],
            "a sale after the hop must resume at the carried cursor, not restart at slot 0"
        );
    }

    /// Buying an item back while the write cursor sits on a still-occupied slot pulls the cursor
    /// onto the freed one, so the next sale reuses it. Two slots are freed in an order that leaves
    /// the cursor on the LATER one, which is what separates the pull-back from the full-ring
    /// fallback (that scan would pick the earlier free slot).
    #[tokio::test]
    async fn buying_an_item_back_pulls_the_write_cursor_onto_the_freed_slot() {
        // Arrange: a full 12-slot ring, so the cursor has stuck at slot 11.
        let mut source = arrival_map(0);
        let who = source.spawn_player(|player| player.money = 100_000);
        for counter in 1..=12 {
            park(&mut source, who, OwnedItem::test_dummy(counter), 5);
        }

        // Act: free slot 8 (cursor 11 is occupied, so the cursor follows to 8), then free slot 4
        // (the cursor now points at the empty slot 8 and must stay there), then sell again.
        let vendor_guid = vendor(&mut source, who);
        source
            .map()
            .buyback_item(who, vendor_guid, BUYBACK_SLOT_START + 8);
        let vendor_guid = vendor(&mut source, who);
        source
            .map()
            .buyback_item(who, vendor_guid, BUYBACK_SLOT_START + 4);
        park(&mut source, who, OwnedItem::test_dummy(99), 5);

        // Assert: the sale landed on the cursor's slot 8, not the earlier free slot 4.
        assert_eq!(
            occupant(&mut source, who, 8),
            Some(99),
            "the sale must land on the freed cursor slot"
        );
        assert_eq!(
            occupant(&mut source, who, 4),
            None,
            "the earlier free slot stays free"
        );
    }

    /// The client's 30-hour countdown continues across the hop instead of restarting: the reference
    /// writes `PLAYER_FIELD_BUYBACK_TIMESTAMP` once, at the sale, relative to a `m_logintime` that
    /// the `Player` constructor sets per LOGIN — a teleport re-runs neither.
    #[tokio::test]
    async fn the_buyback_expiry_stamp_and_its_login_origin_both_survive_a_far_teleport() {
        // Arrange.
        let mut source = arrival_map(0);
        let who = source.spawn_player(|player| player.money = 10_000);
        // The origin `enter` would stamp on a fresh login; a carried player already has one.
        let login_unix = jiff::Timestamp::now().as_second() - 7_200;
        if let Some(Entity::Player(player)) = source.map().sim.map.get_mut(who) {
            player.login_unix = login_unix;
        }
        park(&mut source, who, OwnedItem::test_dummy(9), 5);
        let stamp = slot_stamp(&mut source, who).expect("the sale parked an entry");

        // Act.
        let player = source
            .map()
            .leave(who, false)
            .await
            .expect("the teleporting player must be handed back");
        let mut destination = arrival_map(1);
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        destination
            .map()
            .enter(player, session, crate::world::EnterState::default());

        // Assert: same stamp, same login origin — the tab's countdown does not reset.
        assert_eq!(
            slot_stamp(&mut destination, who),
            Some(stamp),
            "the expiry written at the sale must be replayed, not recomputed"
        );
        assert_eq!(
            match destination.map().sim.map.get(who) {
                Some(Entity::Player(player)) => player.login_unix,
                _ => 0,
            },
            login_unix,
            "arriving on a map is not a new login"
        );
    }

    /// A logout really does end the session, so the ring dies with it — `Player::_SaveInventory`
    /// deletes the parked instances on the way out and nothing reloads them.
    #[tokio::test]
    async fn logging_out_still_empties_the_buyback_tab() {
        // Arrange.
        let mut source = arrival_map(0);
        let who = source.spawn_player(|player| player.money = 10_000);
        park(&mut source, who, OwnedItem::test_dummy(4242), 25);

        // Act: the logout arm.
        let player = source
            .map()
            .leave(who, true)
            .await
            .expect("the logging-out player must be handed back");

        // Assert: the departing player carries nothing — the ring was destroyed, not handed on...
        assert!(
            player.carried_buyback.is_empty(),
            "a logout must destroy the buyback ring, not carry it"
        );
        // ...and the relog that follows (a fresh character load; only the guid carries over) finds
        // an empty tab wherever it lands.
        let mut reloaded = Player::test_dummy();
        reloaded.guid = player.guid;
        reloaded.money = player.money;
        let mut destination = arrival_map(1);
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        destination
            .map()
            .enter(reloaded, session, crate::world::EnterState::default());
        let vendor_guid = vendor(&mut destination, who);
        destination
            .map()
            .buyback_item(who, vendor_guid, BUYBACK_SLOT_START);
        assert!(
            carried_items(&mut destination, who).is_empty(),
            "the buyback tab must not survive a logout"
        );
    }

    /// The buyback tab holds its item OUTSIDE `player.items`, so nothing else counts it toward the
    /// item's `MaxCount`: sell a unique item, acquire another copy, buy the first one back, and the
    /// player holds two of a `MaxCount` 1 item. Upstream cannot reach that state — its buyback arm
    /// runs `CanStoreItem`, which opens with `_CanTakeMoreSimilarItems` — and the refusal must also
    /// leave the gold and the ring slot alone, since it happens before either is touched.
    ///
    /// Mutation-checked: removing the `carry_limits` gate from `buyback_item` fails this test alone.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuybackItem`
    /// (:628) — `msg = _player->CanStoreItem(NULL_BAG, NULL_SLOT, dest, pItem, bagSlot, false);
    /// if (msg == EQUIP_ERR_OK) { ModifyMoney(...); ... }`
    #[tokio::test]
    async fn buying_back_a_unique_item_is_refused_while_another_copy_is_held() {
        /// Aqual Quintessence — `item_template.maxcount` 1 (in-game report 89).
        const UNIQUE_ENTRY: u32 = 17333;
        /// What the sale parked the item at, and so what buying it back would cost.
        const PRICE: u32 = 25;

        // Arrange: the player already holds one copy, and a second sits in the buyback tab.
        let mut map = arrival_map(0);
        let mut held = OwnedItem::test_dummy(1);
        held.entry = UNIQUE_ENTRY;
        held.max_count = 1;
        let who = map.spawn_player(|player| {
            player.money = 10_000;
            player.items.push(held);
        });
        let mut sold = OwnedItem::test_dummy(4242);
        sold.entry = UNIQUE_ENTRY;
        sold.max_count = 1;
        park(&mut map, who, sold, PRICE);

        // Act
        let vendor_guid = vendor(&mut map, who);
        map.map().buyback_item(who, vendor_guid, BUYBACK_SLOT_START);

        // Assert
        assert_eq!(
            carried_items(&mut map, who),
            vec![1],
            "the second copy must not reach the bags"
        );
        assert_eq!(
            occupant(&mut map, who, 0),
            Some(4242),
            "and it stays in the buyback tab, unsold"
        );
        let money = match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player.money,
            _ => 0,
        };
        assert_eq!(money, 10_000, "a refused buyback charges nothing");
    }

    /// Buying a partial stack back tops up a same-item stack in the bags first, exactly as any
    /// store does: five Runecloth bought back onto a 15/20 stack with every other slot full
    /// succeeds and leaves one stack of 20 — the bought-back object itself is merged away.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuybackItem`
    /// (:626-637, `CanStoreItem(NULL_BAG, NULL_SLOT, dest, pItem, …)` → `StoreItem(dest, pItem)`)
    /// → Player.cpp `Player::_StoreItem`'s stack arm (`pItem2->SetCount(… + count)`, the merged
    /// `pItem` destroyed)
    #[tokio::test]
    async fn a_bought_back_stack_merges_into_a_partial_stack_in_full_bags() {
        const RUNECLOTH: u32 = 14_047;
        const FILLER: u32 = 2_589;
        let mut map = arrival_map(0).with_stackable_items([(RUNECLOTH, 20), (FILLER, 20)]);
        let who = map.spawn_player(|player: &mut Player| {
            player.money = 10_000;
            let mut stack = OwnedItem::test_dummy(500);
            stack.entry = RUNECLOTH;
            stack.count = 15;
            stack.slot = 23;
            player.items.push(stack);
            for slot in 24..39_u8 {
                let mut filler = OwnedItem::test_dummy(600 + u32::from(slot));
                filler.entry = FILLER;
                filler.slot = slot;
                player.items.push(filler);
            }
        });
        let mut sold = OwnedItem::test_dummy(777);
        sold.entry = RUNECLOTH;
        sold.count = 5;
        park(&mut map, who, sold, 25);
        let vendor_guid = vendor(&mut map, who);

        // Act
        map.map().buyback_item(who, vendor_guid, BUYBACK_SLOT_START);

        // Assert
        let (runecloth, holds_the_object, money) = match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => (
                player
                    .items
                    .iter()
                    .filter(|item| item.entry == RUNECLOTH)
                    .map(|item| (item.guid.counter(), item.count))
                    .collect::<Vec<_>>(),
                player.items.iter().any(|item| item.guid.counter() == 777),
                player.money,
            ),
            _ => (Vec::new(), true, 0),
        };
        assert_eq!(runecloth, vec![(500, 20)], "one stack of twenty");
        assert!(!holds_the_object, "the bought-back object merged away");
        assert_eq!(money, 10_000 - 25, "and it was paid for");
        assert_eq!(
            occupant(&mut map, who, 0),
            None,
            "the buyback slot is empty"
        );
    }
}
