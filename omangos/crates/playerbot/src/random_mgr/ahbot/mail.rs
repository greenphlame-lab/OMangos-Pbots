//! AHbot price-negotiation mail — a port of `AhBot::CheckSendMail`.
//!
//! upstream: `playerbots/ahbot/AhBot.cpp`.
//!
//! When the AHbot finds a player listing it wants but considers overpriced, instead of bidding it
//! mails the seller a polite proposition to lower the price. Sends are deduped per listing (and per
//! owner+item) through a `SEND_MAIL` marker so a seller is not spammed every pass.

use playerbot_world::{AhListingRow, AhbotStore, won};

use super::EnrichedListing;
use super::config::AhbotTickConfig;
use super::pricing::round_price;

/// A negotiation mail the host should deliver. upstream: the `MailDraft` built in `CheckSendMail`.
pub type Negotiation = playerbot_world::AhbotMail;

/// Queue a negotiation mail for `entry`'s seller proposing `price` (whole-stack), unless one was sent
/// recently for this listing or for another of the same owner's listings of the same item. upstream:
/// `AhBot::CheckSendMail`.
#[expect(clippy::too_many_arguments, reason = "mirrors CheckSendMail's inputs")]
pub fn check_send(
    out: &mut Vec<Negotiation>,
    store: &dyn AhbotStore,
    listings: &[EnrichedListing],
    entry: &AhListingRow,
    price: u64,
    house: u8,
    now: i64,
    cfg: &AhbotTickConfig,
) {
    if !cfg.send_mail {
        return;
    }
    if store.get_time("entry", entry.id, house, won::SEND_MAIL) > now {
        return;
    }
    for other in listings {
        let o = &other.row;
        if o.owner == entry.owner
            && o.id != entry.id
            && o.item_entry == entry.item_entry
            && store.get_time("entry", o.id, house, won::SEND_MAIL) > now
        {
            return;
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "a copper amount rounded for display"
    )]
    let proposed = round_price(price as f64);
    out.push(Negotiation {
        receiver: entry.owner,
        item_entry: entry.item_entry,
        item_count: entry.item_count,
        proposed_price: proposed,
    });
    store.set_time(
        "entry",
        entry.id,
        house,
        won::SEND_MAIL,
        now + i64::from(cfg.item_buy_max_interval),
    );
}

#[cfg(test)]
mod tests {
    // Assertions index fixtures whose length is checked first.
    #![expect(clippy::indexing_slicing)]
    use super::*;
    use crate::random_mgr::ahbot::categories::{Category, Cell};
    use playerbot_world::MockAhbotStore;

    fn listing(id: u32, owner: u32, item: u32) -> EnrichedListing {
        EnrichedListing {
            row: AhListingRow {
                id,
                house: 0,
                item_entry: item,
                item_count: 2,
                owner,
                start_bid: 100,
                current_bid: 0,
                buyout: 200,
                bidder: 0,
            },
            cells: vec![Cell {
                category: Category::Trade,
                quality: 1,
            }],
        }
    }

    #[test]
    fn queues_a_mail_and_sets_the_dedup_marker() {
        let store = MockAhbotStore::new();
        let l = listing(1, 7, 2589);
        let mut out = Vec::new();
        check_send(
            &mut out,
            &store,
            std::slice::from_ref(&l),
            &l.row,
            150,
            0,
            1000,
            &AhbotTickConfig::default(),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].receiver, 7);
        assert_eq!(out[0].item_count, 2);
        // The dedup marker is now in the future, so a second call is suppressed.
        check_send(
            &mut out,
            &store,
            std::slice::from_ref(&l),
            &l.row,
            150,
            0,
            1000,
            &AhbotTickConfig::default(),
        );
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn respects_the_send_mail_switch() {
        let store = MockAhbotStore::new();
        let l = listing(1, 7, 2589);
        let mut out = Vec::new();
        let cfg = AhbotTickConfig {
            send_mail: false,
            ..AhbotTickConfig::default()
        };
        check_send(
            &mut out,
            &store,
            std::slice::from_ref(&l),
            &l.row,
            150,
            0,
            1000,
            &cfg,
        );
        assert!(out.is_empty());
    }
}
