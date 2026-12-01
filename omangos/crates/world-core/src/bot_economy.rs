//! Town-economy item policy shared across the bot auction and vendor paths.
//!
//! When a bot walks into a city on a town run it has to decide, for every stack in its bags, whether
//! to **list it on the auction house**, **vendor it for copper**, or **keep it**. That decision is
//! made once, here, so the auctioneer chore and the vendor pass can never disagree (the vendor pass
//! must not sell an item the auction pass wants to list, and vice versa).
//!
//! The policy is deliberately item-template driven — quality, class, and bonding plus a configurable
//! id whitelist — so it lives in `world-core` (which owns those columns) rather than in the bot brains
//! (which own pricing but cannot see the item template without a query). The server classifies and
//! returns the AH-worthy stacks with the metadata the bot side needs to price them; the bot side does
//! the actual pricing and posting.
//!
//! upstream: the VENDOR/AH split of `playerbots` `ItemUsageValue::Calculate` (which routes trade
//! goods and worthwhile rare gear to the AH and the rest to a vendor). The blue-BoE/trade-goods
//! selection here is the classic-appropriate subset of that valuation.

/// `ITEM_CLASS_WEAPON`.
const ITEM_CLASS_WEAPON: u8 = 2;
/// `ITEM_CLASS_ARMOR`.
const ITEM_CLASS_ARMOR: u8 = 4;
/// `ITEM_CLASS_TRADE_GOODS` — mats/reagents that feed other professions' recipes.
const ITEM_CLASS_TRADE_GOODS: u8 = 7;

/// `ITEM_QUALITY_POOR` (grey).
const QUALITY_POOR: u8 = 0;
/// `ITEM_QUALITY_UNCOMMON` (green).
const QUALITY_UNCOMMON: u8 = 2;
/// `ITEM_QUALITY_RARE` (blue) — the floor for auctioning gear.
const QUALITY_RARE: u8 = 3;

/// `bonding` value for bind-on-pickup.
const BIND_ON_PICKUP: u8 = 1;
/// `bonding` value for bind-on-equip.
const BIND_ON_EQUIP: u8 = 2;
/// `bonding` value for quest items.
const BIND_QUEST: u8 = 4;

/// What a bot should do with one bag stack when it is doing town business.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Disposition {
    /// List it on the auction house (mats/reagents, blue-or-better bind-on-equip gear, or a
    /// whitelisted id).
    AhPost,
    /// Sell it to a vendor for copper (grey junk and unwanted low green gear).
    Vendor,
    /// Leave it in the bags (usable gear, consumables, bags, recipes, quest/soulbound items).
    Keep,
}

/// The template facts the policy reads for one stack. Assembled by the caller from the owned item
/// (`item_class`, runtime soulbound flag) and its `ItemInfo` (`quality`, `bonding`, `sell_price`).
#[derive(Clone, Copy, Debug)]
pub struct ItemFacts {
    /// The template entry — the whitelist key.
    pub item_id: u32,
    /// `item_template.class`.
    pub item_class: u8,
    /// `item_template.quality` on the 0..6 scale.
    pub quality: u8,
    /// `item_template.bonding` (1 bind-on-pickup, 2 bind-on-equip, 4 quest, 0/other = free).
    pub bonding: u8,
    /// `item_template.sellprice`; `0` = a vendor will not buy it.
    pub sell_price: u32,
    /// `true` when the instance is already soulbound at runtime (dynamic flag), so it can neither be
    /// auctioned nor is it worth vendoring for a pittance.
    pub soulbound: bool,
}

impl ItemFacts {
    /// Whether the stack can legally be posted to the auction house at all: an item the auction
    /// deposit path would accept (never soulbound, bind-on-pickup, or a quest item). Mirrors the gate
    /// `auction_sell` enforces so the policy never nominates a stack the post would reject.
    fn is_postable(&self) -> bool {
        !self.soulbound && self.bonding != BIND_ON_PICKUP && self.bonding != BIND_QUEST
    }
}

/// Decide what a bot should do with one bag stack on a town run. The `whitelist` is the configurable
/// list of item ids that should always be auctioned regardless of quality/class (the catch-all for
/// specific looted items worth listing that the quality/class rules would otherwise miss).
#[must_use]
pub fn classify(facts: &ItemFacts, whitelist: &[u32]) -> Disposition {
    // ── AH: only ever list a stack a vendor would actually accept for pickup/deposit. ───────────
    if facts.is_postable() {
        // Whitelisted ids win outright — any quality/type the operator explicitly wants listed.
        if whitelist.contains(&facts.item_id) {
            return Disposition::AhPost;
        }
        // Trade goods (mats/reagents) — the crafting inputs other professions need.
        if facts.item_class == ITEM_CLASS_TRADE_GOODS {
            return Disposition::AhPost;
        }
        // Blue-or-better BoE gear (weapons/armor) — worth a real player's listing.
        let is_gear = matches!(facts.item_class, ITEM_CLASS_WEAPON | ITEM_CLASS_ARMOR);
        if is_gear && facts.quality >= QUALITY_RARE && facts.bonding == BIND_ON_EQUIP {
            return Disposition::AhPost;
        }
    }

    // ── Vendor: grey junk and unwanted low green gear a vendor will pay for. ─────────────────────
    if facts.sell_price > 0 {
        if facts.quality == QUALITY_POOR {
            return Disposition::Vendor;
        }
        // Green weapons/armor that were not AH-worthy: loot the bot did not equip and will not list.
        let is_gear = matches!(facts.item_class, ITEM_CLASS_WEAPON | ITEM_CLASS_ARMOR);
        if is_gear && facts.quality == QUALITY_UNCOMMON {
            return Disposition::Vendor;
        }
    }

    // Everything else stays in the bags: usable gear, consumables, containers, recipes, and any
    // bound/quest item the bot should hang on to.
    Disposition::Keep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(
        item_id: u32,
        class: u8,
        quality: u8,
        bonding: u8,
        sell: u32,
        soulbound: bool,
    ) -> ItemFacts {
        ItemFacts {
            item_id,
            item_class: class,
            quality,
            bonding,
            sell_price: sell,
            soulbound,
        }
    }

    #[test]
    fn trade_goods_go_to_the_auction_house() {
        // A stack of ore (trade goods, white, free) is a crafting input → AH.
        let ore = facts(2770, ITEM_CLASS_TRADE_GOODS, 1, 0, 5, false);
        assert_eq!(classify(&ore, &[]), Disposition::AhPost);
    }

    #[test]
    fn blue_boe_gear_goes_to_the_auction_house() {
        let blue_boe = facts(
            9999,
            ITEM_CLASS_ARMOR,
            QUALITY_RARE,
            BIND_ON_EQUIP,
            1000,
            false,
        );
        assert_eq!(classify(&blue_boe, &[]), Disposition::AhPost);
    }

    #[test]
    fn blue_bop_gear_is_kept_not_listed() {
        // Bind-on-pickup blue gear cannot be auctioned — it stays in the bags.
        let blue_bop = facts(
            9998,
            ITEM_CLASS_WEAPON,
            QUALITY_RARE,
            BIND_ON_PICKUP,
            1000,
            false,
        );
        assert_eq!(classify(&blue_bop, &[]), Disposition::Keep);
    }

    #[test]
    fn green_boe_gear_is_vendored_not_listed() {
        // Uncommon (green) BoE gear is below the blue AH floor → vendor for copper.
        let green = facts(
            9997,
            ITEM_CLASS_ARMOR,
            QUALITY_UNCOMMON,
            BIND_ON_EQUIP,
            200,
            false,
        );
        assert_eq!(classify(&green, &[]), Disposition::Vendor);
    }

    #[test]
    fn grey_junk_is_vendored() {
        let grey = facts(1, ITEM_CLASS_ARMOR, QUALITY_POOR, 0, 15, false);
        assert_eq!(classify(&grey, &[]), Disposition::Vendor);
    }

    #[test]
    fn grey_with_no_sell_price_is_kept() {
        // Nothing to gain vendoring an unsellable grey.
        let grey = facts(1, ITEM_CLASS_ARMOR, QUALITY_POOR, 0, 0, false);
        assert_eq!(classify(&grey, &[]), Disposition::Keep);
    }

    #[test]
    fn whitelist_lists_any_quality_and_type() {
        // A plain white non-trade item the operator wants listed anyway.
        let item = facts(4242, 0, 1, 0, 50, false);
        assert_eq!(classify(&item, &[]), Disposition::Keep);
        assert_eq!(classify(&item, &[4242]), Disposition::AhPost);
    }

    #[test]
    fn whitelist_never_overrides_soulbound() {
        // A soulbound item cannot be posted even if whitelisted — the post would be refused.
        let bound = facts(4242, ITEM_CLASS_TRADE_GOODS, 1, 0, 50, true);
        assert_eq!(classify(&bound, &[4242]), Disposition::Keep);
    }

    #[test]
    fn usable_green_consumable_is_kept() {
        // A green consumable (class 0, not weapon/armor) is not junk — keep it.
        let potion = facts(929, 0, QUALITY_UNCOMMON, 0, 25, false);
        assert_eq!(classify(&potion, &[]), Disposition::Keep);
    }
}
