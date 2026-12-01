//! The auction house: the DB-backed listing model, its persistence, and the list wire format.
//!
//! upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.{h,cpp} and AuctionHouseHandler.cpp.
//!
//! Like [mail](crate::mail), auctions are global and the owner/bidder are usually offline, so the
//! `vanilla.auction` table is the source of truth (queried per request, no in-memory house objects).
//! The listed item lives in `item_instance` with no `character_inventory` row; when the auction
//! sells, expires, or is cancelled the item is handed to the [mail](crate::mail) system. The deposit
//! and cut percentages come from the house's `AuctionHouse.dbc` row ([`HouseRates`]).

use std::collections::HashMap;

use db::PgPool;
use shared::{HighGuid, ObjectGuid};
use wire::server::auction::AuctionRow as AuctionListItem;

use crate::entities::LoadError;
use crate::locales::{Locale, LocaleText};

/// The shortest auction (and the deposit's per-block unit): 2 hours. upstream: `MIN_AUCTION_TIME`.
pub const MIN_AUCTION_TIME_SECS: i64 = 2 * 3600;
/// An auction house's deposit and cut percentages, from its `AuctionHouse.dbc` row. The shipped
/// table gives the six faction houses 5% and 5%, and the goblin house (7) 25% and 15%.
/// upstream: `AuctionHouseEntry::depositPercent` / `cutPercent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HouseRates {
    /// The deposit, as a percent of `sell_price × count × duration-blocks`.
    pub deposit_percent: u32,
    /// The cut taken from a winning bid, as a percent of it.
    pub cut_percent: u32,
}

impl HouseRates {
    /// The `AuctionHouse.dbc` row a listing in `house` is charged by. With
    /// `AllowTwoSide.Interaction.Auction` every auctioneer answers house 1 (upstream's default
    /// `houseid`, "used for normal cut/etc percents"); otherwise the pool's own house.
    /// upstream: `AuctionHouseMgr::GetAuctionHouseEntry`.
    #[must_use]
    pub fn house_entry(house: HouseType, two_side: bool) -> u32 {
        if two_side { 1 } else { house.hello_id() }
    }

    /// The `AuctionHouse.dbc` house id `listing` answers as — the mail sender and the bidder
    /// notification's house word: the house it was created at ([`AuctionRow::house_id`]). A
    /// listing saved before that was recorded (`house_id` 0) answers its pool's house, and house 1
    /// under two-side.
    /// upstream: `AuctionEntry::GetHouseId` (`auctionHouseEntry->houseId`, fixed at creation from
    /// `GetAuctionHouseEntry` and stored as `auction.houseid`).
    #[must_use]
    pub fn listing_house_id(listing: &AuctionRow, two_side: bool) -> u32 {
        if listing.house_id != 0 {
            listing.house_id
        } else {
            Self::house_entry(HouseType::from_code(listing.house), two_side)
        }
    }

    /// The rates for a listing in `house`, or `None` when the DBC has no such row (upstream's
    /// `GetAuctionHouseEntry` returning null).
    #[must_use]
    pub fn of(dbc: &dbc::Dbc, house: HouseType, two_side: bool) -> Option<Self> {
        dbc.auction_house_rates(Self::house_entry(house, two_side))
            .map(|(deposit_percent, cut_percent)| Self {
                deposit_percent,
                cut_percent,
            })
    }

    /// The rates of all three pools, indexed by [`HouseType::code`]. A pool the DBC has no row
    /// for is `None`.
    #[must_use]
    pub fn table(dbc: &dbc::Dbc, two_side: bool) -> [Option<Self>; 3] {
        [HouseType::Alliance, HouseType::Horde, HouseType::Neutral]
            .map(|house| Self::of(dbc, house, two_side))
    }
}
/// The most auctions one list page returns. upstream: `MAX_AUCTION_ITEMS_CLIENT_UI_PAGE`.
pub const PAGE_SIZE: usize = 50;

/// Which faction's auction pool a listing belongs to. upstream: `AuctionHouseType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseType {
    /// The Alliance auction house.
    Alliance,
    /// The Horde auction house.
    Horde,
    /// The neutral (goblin) auction house: Booty Bay, Gadgetzan and Everlook, and every house
    /// under `AllowTwoSide.Interaction.Auction`.
    Neutral,
}

impl HouseType {
    /// The stored discriminant.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            HouseType::Alliance => 0,
            HouseType::Horde => 1,
            HouseType::Neutral => 2,
        }
    }

    /// The house for a stored discriminant (defaults to Alliance for an unknown value).
    #[must_use]
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => HouseType::Horde,
            2 => HouseType::Neutral,
            _ => HouseType::Alliance,
        }
    }

    /// The pool an `AuctionHouse.dbc` house id lists into: every house shares the neutral pool
    /// under `AllowTwoSide.Interaction.Auction`; otherwise ids 1-3 are the Alliance pool, 4-6 the
    /// Horde pool and anything else the goblin pool.
    /// upstream: `AuctionHouseMgr::GetAuctionsMap` → `AuctionHouseMgr::GetAuctionHouseTeam`.
    #[must_use]
    pub fn for_house_id(house_id: u32, two_side: bool) -> Self {
        if two_side {
            return HouseType::Neutral;
        }
        match house_id {
            1..=3 => HouseType::Alliance,
            4..=6 => HouseType::Horde,
            _ => HouseType::Neutral,
        }
    }

    /// The `AuctionHouse.dbc` house a GM's `.auction item` or the AuctionHouseBot lists into this
    /// pool under: 1 (Stormwind) for the Alliance pool, 6 (Orgrimmar) for the Horde and 7 (Booty
    /// Bay) for the goblin one — not the hello's 2/6/7.
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleAuctionItemCommand` (`houseid = 1/6/7`)
    /// and `AhBot::auctionIds` (`{1, 6, 7}`).
    #[must_use]
    pub fn listing_house(self) -> u32 {
        match self {
            HouseType::Alliance => 1,
            HouseType::Horde => 6,
            HouseType::Neutral => 7,
        }
    }

    /// The house a player of the given team uses (Alliance races → Alliance house).
    #[must_use]
    pub fn for_alliance(alliance: bool) -> Self {
        if alliance {
            HouseType::Alliance
        } else {
            HouseType::Horde
        }
    }

    /// The `AuctionHouse.dbc` house id sent in `MSG_AUCTION_HELLO` for this pool.
    /// upstream: `AuctionHouseEntry::houseId` (Alliance 2, Horde 6, Goblin 7).
    #[must_use]
    pub fn hello_id(self) -> u32 {
        match self {
            HouseType::Alliance => 2,
            HouseType::Horde => 6,
            HouseType::Neutral => 7,
        }
    }
}

/// The auction-house deposit for listing `item` (`sell_price` each, `count` units) for `duration`
/// seconds at a house charging `rates`: the house's percent of the sell value per two-hour block,
/// kept fractional, floored at `min_deposit` (`Auction.Deposit.Min`), scaled by `rate`
/// (`Rate.Auction.Deposit`) and only then truncated to copper. The sell value is taken in 64
/// bits: upstream's `uint32` product wraps for a stack worth over ~4.29 million gold-blocks, a
/// defect not reproduced.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
/// `AuctionHouseMgr::GetAuctionDeposit` (:65-77)
#[must_use]
pub fn deposit(
    rates: HouseRates,
    sell_price: u32,
    count: u32,
    duration_secs: i64,
    min_deposit: u32,
    rate: f32,
) -> u32 {
    let blocks = (duration_secs / MIN_AUCTION_TIME_SECS).max(0);
    let base = u64::from(sell_price) * u64::from(count) * blocks.unsigned_abs();
    #[expect(
        clippy::cast_precision_loss,
        reason = "upstream computes the deposit in float: `float(SellPrice * GetCount() * blocks)`"
    )]
    let raw = base as f32 * rates.deposit_percent as f32 / 100.0;
    #[expect(
        clippy::cast_precision_loss,
        reason = "upstream: `float(sWorld.getConfig(CONFIG_UINT32_AUCTION_DEPOSIT_MIN))`"
    )]
    let floored = raw.max(min_deposit as f32);
    let scaled = floored * rate;
    if scaled <= 0.0 {
        0
    } else if f64::from(scaled) >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "bounded to 0..u32::MAX above; truncation is upstream's uint32() conversion"
        )]
        let copper = scaled as u32;
        copper
    }
}

/// The cut a house charging `rates` takes from a winning `bid`, scaled by `Rate.Auction.Cut`
/// (`rate`) inside the one expression upstream evaluates — `cutPercent × bid × rate / 100`,
/// truncated once at the end, so a fractional rate is not applied to an already-floored cut.
/// The product is taken in 64 bits: upstream's `uint32 × uint32` wraps for a bid above
/// ~286k gold at the goblin house, a defect not reproduced.
/// upstream: `AuctionEntry::GetAuctionCut` (`uint32(auctionHouseEntry->cutPercent * bid *
/// sWorld.getConfig(CONFIG_FLOAT_RATE_AUCTION_CUT) / 100.0f)`).
#[must_use]
pub fn cut(rates: HouseRates, bid: u32, rate: f32) -> u32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a copper amount: the product of a percent and a u32 bid is far below 2^53"
    )]
    let cut = (u64::from(rates.cut_percent) * u64::from(bid)) as f64 * f64::from(rate) / 100.0;
    if cut <= 0.0 {
        0
    } else if cut >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "bounded to 0..u32::MAX above; truncation is upstream's uint32() conversion"
        )]
        let copper = cut as u32;
        copper
    }
}

/// `FACTION_GROUP_MASK_ALLIANCE` / `FACTION_GROUP_MASK_HORDE`. upstream: `DBCEnums.h`.
const FACTION_GROUP_MASK_ALLIANCE: u32 = 2;
const FACTION_GROUP_MASK_HORDE: u32 = 4;

/// The `AuctionHouse.dbc` house id an auctioneer of faction template `faction_template` answers,
/// `group_mask` being that template's `FactionTemplate.dbc` faction-group mask (`None` for a
/// template the DBC lacks). Under `AllowTwoSide.Interaction.Auction` every auctioneer answers
/// house 1. The city cases are upstream's literal table; anything else falls to the template's
/// side (1 Alliance, 6 Horde) or the goblin house 7.
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
/// `AuctionHouseMgr::GetAuctionHouseEntry` (its `TYPEID_UNIT` branch).
#[must_use]
pub fn auctioneer_house_id(faction_template: u32, group_mask: Option<u32>, two_side: bool) -> u32 {
    if two_side {
        return 1;
    }
    match faction_template {
        12 => 1,              // human
        29 => 6,              // orc, and generic for horde
        55 | 534 => 2,        // dwarf/gnome, and generic for alliance
        68 => 4,              // undead
        80 => 3,              // night elf
        104 => 5,             // trolls
        120 | 474 | 855 => 7, // Booty Bay, Gadgetzan, Everlook — neutral
        _ => match group_mask {
            Some(mask) if mask & FACTION_GROUP_MASK_ALLIANCE != 0 => 1,
            Some(mask) if mask & FACTION_GROUP_MASK_HORDE != 0 => 6,
            _ => 7,
        },
    }
}

/// The house id a GM's own `.auction` window answers: house 1 under two-side; else access mode
/// `> 0` is the goblin house, and the team picks between its own house and the enemy's (Alliance
/// `mode == 0 ? 1 : 6`, Horde `mode == 0 ? 6 : 1`).
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
/// `AuctionHouseMgr::GetAuctionHouseEntry` (its player branch).
#[must_use]
pub fn player_house_id(alliance: bool, access_mode: i8, two_side: bool) -> u32 {
    if two_side {
        1
    } else if access_mode > 0 {
        7
    } else if alliance == (access_mode == 0) {
        1
    } else {
        6
    }
}

/// The minimum increment over the current bid (5%, at least 1c). upstream:
/// `AuctionEntry::GetAuctionOutBid`.
#[must_use]
pub fn out_bid(bid: u32) -> u32 {
    (bid / 100 * 5).max(1)
}

/// A new listing to insert. upstream: the row `AuctionHouseObject::AddAuction` writes.
#[derive(Debug, Clone)]
pub struct NewAuction {
    /// The auction pool.
    pub house: HouseType,
    /// The `AuctionHouse.dbc` house it was created at. upstream: `auction.houseid`.
    pub house_id: u32,
    /// The listed item's `item_instance` guid.
    pub item_guid: u32,
    /// The item template entry.
    pub item_entry: u32,
    /// Stack size.
    pub item_count: u32,
    /// The seller's player low guid.
    pub owner: u32,
    /// The starting (minimum) bid.
    pub start_bid: u32,
    /// The buyout price (0 = none).
    pub buyout: u32,
    /// The deposit the seller paid (refunded on a successful sale).
    pub deposit: u32,
    /// Unix-second expiry time.
    pub expire_time: i64,
}

/// One listing as the queries return it (the attached item's display fields are joined in).
#[derive(Debug, Clone)]
pub struct AuctionRow {
    /// The auction id.
    pub id: u32,
    /// The pool discriminant.
    pub house: u8,
    /// The `AuctionHouse.dbc` house the listing was created at (the auctioneer's, or 1/6/7 for a
    /// GM or AuctionHouseBot listing); `0` for a listing saved before this was recorded.
    /// upstream: `AuctionEntry::auctionHouseEntry` / `auction.houseid`.
    pub house_id: u32,
    /// The listed item's guid.
    pub item_guid: u32,
    /// The item template entry.
    pub item_entry: u32,
    /// Stack size.
    pub item_count: u32,
    /// Seller low guid.
    pub owner: u32,
    /// Starting bid.
    pub start_bid: u32,
    /// Current high bid (0 = no bids).
    pub current_bid: u32,
    /// Buyout price (0 = none).
    pub buyout: u32,
    /// Current high bidder low guid (0 = none).
    pub bidder: u32,
    /// The deposit the seller paid.
    pub deposit: u32,
    /// Unix-second expiry time.
    pub expire_time: i64,
    /// The item's permanent enchant id (for the list icon).
    pub item_perm_enchant: u32,
    /// The item's random-property id.
    pub item_random_prop: u32,
    /// The listed instance's persisted remaining charges (`item_instance.spell_charges`); `None`
    /// when the instance has never spent one, in which case the template's base is what the
    /// listing carries. upstream: `Item::LoadFromDB` falls back to `proto->Spells[i].SpellCharges`
    /// when the stored `charges` string does not parse — and `BuildAuctionInfo` reads
    /// `GetSpellCharges()` off exactly that loaded item.
    pub item_spell_charges: Option<i32>,
}

impl AuctionRow {
    /// Builds the `AuctionListItem` for this listing as of `now` (unix seconds).
    ///
    /// `template_spell_charges` is `item_template.spellcharges_1` for the listed entry — the base an
    /// untouched instance carries, and the fallback when nothing is persisted for this guid. It is a
    /// bare `i32` rather than a template struct (the shape [mail](crate::mail::AttachmentTemplate)
    /// needs) because the 1.12 auction packet carries no durability: charges are the *only*
    /// template-level fact `BuildAuctionInfo` reads.
    ///
    /// upstream: `AuctionEntry::BuildAuctionInfo`.
    #[must_use]
    pub fn to_list_item(&self, now: i64, template_spell_charges: i32) -> AuctionListItem {
        let secs_left = u64::try_from((self.expire_time - now).max(0)).unwrap_or(0);
        AuctionListItem {
            id: self.id,
            item: self.item_entry,
            enchantment: self.item_perm_enchant,
            random_property_id: self.item_random_prop,
            suffix_factor: 0,
            count: self.item_count,
            // The listed item's REMAINING charges — the persisted per-instance count when it has
            // spent one, the template's base otherwise — reinterpreted, never clamped: an
            // expendable consumable holds a NEGATIVE count and the client reads `0xFFFFFFFF` for
            // `-1`, which is upstream's own `// item->charge FFFFFFF` note. Writing a flat `0`
            // showed every charged listing in the auction browser as spent.
            // upstream: `data << uint32(pItem->GetSpellCharges());`
            charges: self
                .item_spell_charges
                .unwrap_or(template_spell_charges)
                .cast_unsigned(),
            owner: ObjectGuid::from_high_counter(HighGuid::Player, self.owner).raw(),
            start_bid: self.start_bid,
            // The minimum next bid: the outbid increment once bidding has started, else 0.
            minimum_bid: if self.current_bid > 0 {
                out_bid(self.current_bid)
            } else {
                0
            },
            buyout: self.buyout,
            // The reference sends MILLISECONDS: `(expireTime - time(nullptr)) * IN_MILLISECONDS`.
            time_left_ms: u32::try_from(secs_left.saturating_mul(1000)).unwrap_or(u32::MAX),
            bidder: ObjectGuid::from_high_counter(HighGuid::Player, self.bidder).raw(),
            bid: self.current_bid,
        }
    }
}

/// Maps a query row's columns onto an [`AuctionRow`]. `$charges` is the persisted per-instance
/// charge count for the row's item guid (`None` when nothing is persisted), which the caller batch
/// loads separately — see [`search`].
macro_rules! auction_row {
    ($row:expr, $charges:expr) => {
        AuctionRow {
            id: u32::try_from($row.id).unwrap_or(0),
            house: u8::try_from($row.house).unwrap_or(0),
            // Patched from `house_ids_of` by the caller: the checked query predates the column.
            house_id: 0,
            item_guid: u32::try_from($row.item_guid).unwrap_or(0),
            item_entry: u32::try_from($row.item_entry).unwrap_or(0),
            item_count: u32::try_from($row.item_count).unwrap_or(1),
            owner: u32::try_from($row.owner_guid).unwrap_or(0),
            start_bid: u32::try_from($row.start_bid).unwrap_or(0),
            current_bid: u32::try_from($row.current_bid).unwrap_or(0),
            buyout: u32::try_from($row.buyout).unwrap_or(0),
            bidder: u32::try_from($row.bidder_guid).unwrap_or(0),
            deposit: u32::try_from($row.deposit).unwrap_or(0),
            expire_time: $row.expire_time,
            item_perm_enchant: u32::try_from($row.perm_enchant).unwrap_or(0),
            item_random_prop: u32::try_from($row.random_prop).unwrap_or(0),
            item_spell_charges: $charges,
        }
    };
}

/// Inserts a listing under the server-allocated `id` (from [`db::auction_ids`]).
///
/// The id is minted in memory before the call, so this no longer needs `RETURNING`; the caller
/// already knows the id it passed in.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert(pool: &PgPool, id: u32, auction: &NewAuction) -> Result<(), LoadError> {
    // A runtime query (the `.sqlx` cache predates `house_id`); `just check-db` covers it.
    sqlx::query(
        "INSERT INTO vanilla.auction \
             (id, house, house_id, item_guid, item_entry, item_count, owner_guid, start_bid, \
              buyout, deposit, expire_time) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(i32::try_from(id).unwrap_or(0))
    .bind(i16::from(auction.house.code()))
    .bind(i16::try_from(auction.house_id).unwrap_or(0))
    .bind(i64::from(auction.item_guid))
    .bind(i32::try_from(auction.item_entry).unwrap_or(0))
    .bind(i32::try_from(auction.item_count).unwrap_or(1))
    .bind(i64::from(auction.owner))
    .bind(i32::try_from(auction.start_bid).unwrap_or(0))
    .bind(i32::try_from(auction.buyout).unwrap_or(0))
    .bind(i32::try_from(auction.deposit).unwrap_or(0))
    .bind(auction.expire_time)
    .execute(pool)
    .await?;
    Ok(())
}

/// Each listing's recorded `AuctionHouse.dbc` house in pool `house`, by auction id (a NULL — a
/// listing saved before the column — reads as `0`). A runtime query; `just check-db` covers it.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn house_ids_of(pool: &PgPool, house: HouseType) -> Result<HashMap<u32, u32>, LoadError> {
    let rows: Vec<(i32, Option<i16>)> =
        sqlx::query_as("SELECT id, house_id FROM vanilla.auction WHERE house = $1")
            .bind(i16::from(house.code()))
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, house_id)| {
            (
                id.unsigned_abs(),
                house_id.map_or(0, |house_id| u32::from(house_id.unsigned_abs())),
            )
        })
        .collect())
}

/// A server-side AuctionHouseBot listing: the parameters of an auction the bot conjures from nothing.
/// Unlike [`NewAuction`], the item and auction guids are minted inside [`insert_system_post`] and the
/// deposit is always 0. upstream: the fields `AhBot::AddAuction` fills on a fresh `AuctionEntry`.
#[derive(Debug, Clone)]
pub struct SystemPost {
    /// The target auction pool.
    pub house: HouseType,
    /// The item template to conjure and list.
    pub item_entry: u32,
    /// Stack size.
    pub item_count: u32,
    /// The AHbot system character that owns the listing.
    pub owner: u32,
    /// The starting (minimum) bid for the whole stack.
    pub start_bid: u32,
    /// The buyout price for the whole stack.
    pub buyout: u32,
    /// Unix-second expiry time.
    pub expire_time: i64,
}

/// Mints a fresh system-owned `item_instance` for an AHbot post and returns the [`AuctionRow`] to hand
/// to the auction-house actor (which owns the auction-row insert). upstream: the item half of
/// `AhBot::AddAuction`.
///
/// Unlike the player sell path ([`crate::world`]'s `auction_sell`), the listed item is created from
/// nothing rather than detached from a seller's bags: the server-side AuctionHouseBot conjures the
/// stock it floods the market with. The item gets no `character_inventory` row (an auctioned item
/// never sits in a bag) and is owned by `post.owner` — the dedicated AHbot system character — so the
/// `item_instance.owner_guid` foreign key resolves. Both guids are minted here ([`db::item_ids`] /
/// [`db::auction_ids`]). The random "of the …" property is rolled from the item's random-property
/// group ([`roll_system_random_property`]), matching what `AddAuction` writes.
///
/// # Errors
/// Returns [`LoadError`] if the item insert fails.
pub async fn mint_system_item(pool: &PgPool, post: &SystemPost) -> Result<AuctionRow, LoadError> {
    let auction_id = db::auction_ids::allocate();
    let (item_guid, random_prop) =
        mint_listing_item(pool, post.item_entry, post.item_count, post.owner).await?;
    Ok(AuctionRow {
        id: auction_id,
        house: post.house.code(),
        // upstream: `AhBot::auctionIds` — houses 1, 6 and 7.
        house_id: post.house.listing_house(),
        item_guid,
        item_entry: post.item_entry,
        item_count: post.item_count,
        owner: post.owner,
        start_bid: post.start_bid,
        current_bid: 0,
        buyout: post.buyout,
        bidder: 0,
        deposit: 0,
        expire_time: post.expire_time,
        item_perm_enchant: 0,
        item_random_prop: random_prop,
        // Freshly conjured stock: nothing is persisted for the new guid, so the listing shows the
        // template's base charge count — upstream's `Item::CreateItem` seeds
        // `ITEM_FIELD_SPELL_CHARGES` from `proto->Spells[i].SpellCharges` and never writes it back.
        item_spell_charges: None,
    })
}

/// A GM-posted listing: what `.auction item` conjures for ONE lot. Unlike [`SystemPost`] the
/// resulting [`AuctionRow`] has **no owner** — upstream's `AddAuction` is called with `pl == nullptr`
/// so `AuctionEntry::owner` is left at `0` — and, like it, the deposit is 0.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleAuctionItemCommand` (:4076-4088)
#[derive(Debug, Clone, Copy)]
pub struct GmPost {
    /// The target auction pool.
    pub house: HouseType,
    /// The item template to conjure and list.
    pub item_entry: u32,
    /// This lot's stack size (never more than the template's max stack).
    pub item_count: u32,
    /// Whose `item_instance.owner_guid` the conjured item is filed under — see
    /// [`mint_gm_item`]; NOT the auction's owner, which is `0`.
    pub custodian: u32,
    /// The starting (minimum) bid.
    pub start_bid: u32,
    /// The buyout price (`0` = none).
    pub buyout: u32,
    /// Unix-second expiry time.
    pub expire_time: i64,
}

/// Mints one GM-conjured `item_instance` and returns the sellerless [`AuctionRow`] to hand to the
/// auction-house actor. upstream: the `Item::CreateItem` + `AddAuction` body of
/// `HandleAuctionItemCommand`'s do/while.
///
/// **Divergence, forced by the schema, and the only one in this path.** Upstream's GM auction is
/// sellerless all the way down: `Item::CreateItem(item_id, item_stack)` is called with no player, so
/// `Item::SaveToDB` writes `item_instance.owner_guid = 0`. Here `vanilla.item_instance.owner_guid` is
/// `NOT NULL REFERENCES vanilla.character(guid) ON DELETE CASCADE` and no character has guid 0
/// (measured: `SELECT count(*) FROM vanilla.character WHERE guid = 0` is 0), so a row with owner 0
/// cannot be written. `post.custodian` — the GM who typed the command — holds the row instead. That
/// is invisible in game: the item gets no `character_inventory` row, so it is in nobody's bags, and
/// the AUCTION's `owner_guid` is still `0`, which is what every observable path reads (the listing
/// has no seller, nobody can cancel it, and it never appears under "My Auctions"). Two consequences
/// are recorded rather than hidden: a no-bid expiry leaves the row behind where upstream deletes it
/// (`SendAuctionExpiredMail`'s "owner not found" branch), and deleting the custodian's character
/// cascades the conjured item away while the listing survives.
///
/// # Errors
/// Returns [`LoadError`] if the item insert fails.
pub async fn mint_gm_item(pool: &PgPool, post: &GmPost) -> Result<AuctionRow, LoadError> {
    let auction_id = db::auction_ids::allocate();
    let (item_guid, random_prop) =
        mint_listing_item(pool, post.item_entry, post.item_count, post.custodian).await?;
    Ok(AuctionRow {
        id: auction_id,
        house: post.house.code(),
        // upstream: `HandleAuctionItemCommand`'s `houseid` 1, 6 or 7.
        house_id: post.house.listing_house(),
        item_guid,
        item_entry: post.item_entry,
        item_count: post.item_count,
        // upstream: `AH->owner = pl ? pl->GetGUIDLow() : 0;` — the command passes no player.
        owner: 0,
        start_bid: post.start_bid,
        current_bid: 0,
        buyout: post.buyout,
        bidder: 0,
        // upstream: `AddAuction`'s `deposit` parameter defaults to 0 and the command omits it.
        deposit: 0,
        expire_time: post.expire_time,
        item_perm_enchant: 0,
        item_random_prop: random_prop,
        // Conjured for this command; nothing is persisted, so the template's base is what shows.
        item_spell_charges: None,
    })
}

/// The `MaxCount` / `Stackable` pair `.auction item` gates on, for one item template.
///
/// upstream: the `ItemPrototype` fields `HandleAuctionItemCommand` reads (`MaxCount`,
/// `GetMaxStackSize()`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemStackLimits {
    /// `item_template.maxcount` — the unique cap; `0` means unlimited.
    pub max_count: u32,
    /// `item_template.stackable`, floored at 1. upstream floors it at load
    /// (`ObjectMgr::LoadItemPrototypes` replaces `Stackable == 0` with 1 and clamps above 255), so
    /// `GetMaxStackSize()` can never be 0 — which matters, because a 0 there makes the command's
    /// do/while subtract nothing and trip `MANGOS_ASSERT(newItem)` on a zero-count item.
    pub max_stack: u32,
}

/// The stack limits for one item template, or `None` when there is no such template.
///
/// A runtime query (not the cached `query!` set) so the crate builds with no live DB and needs no
/// new offline entry. upstream: `ObjectMgr::GetItemPrototype(item_id)`.
///
/// # Errors
/// Returns [`LoadError`] if the lookup fails.
pub async fn item_stack_limits(
    pool: &PgPool,
    entry: u32,
) -> Result<Option<ItemStackLimits>, LoadError> {
    let row = sqlx::query_as::<_, (i32, i32)>(
        "SELECT maxcount, stackable FROM vanilla.item_template WHERE entry = $1",
    )
    .bind(i32::try_from(entry).unwrap_or(0))
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(max_count, stackable)| ItemStackLimits {
        max_count: max_count.max(0).unsigned_abs(),
        max_stack: stackable.max(1).unsigned_abs(),
    }))
}

/// Writes the `item_instance` row for a conjured auction listing and returns its guid and rolled
/// random-property id. Shared by the AHbot ([`mint_system_item`]) and GM ([`mint_gm_item`]) posts,
/// which differ only in who holds the row and who owns the auction.
///
/// The item gets no `character_inventory` row — an auctioned item never sits in a bag. upstream:
/// `Item::CreateItem` + `Item::SaveToDB` on an item with no bag slot.
async fn mint_listing_item(
    pool: &PgPool,
    entry: u32,
    count: u32,
    item_owner: u32,
) -> Result<(u32, u32), LoadError> {
    let item_guid = db::item_ids::allocate();
    let owner = i32::try_from(item_owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(item_owner),
        source,
    })?;
    let random_prop = roll_system_random_property(pool, entry).await?;
    sqlx::query!(
        "INSERT INTO vanilla.item_instance \
             (item_guid, owner_guid, entry, stack_count, randomprop_id, creator_guid, item_text_id) \
         VALUES ($1, $2, $3, $4, $5, NULL, 0)",
        i32::try_from(item_guid).unwrap_or(0),
        owner,
        i32::try_from(entry).unwrap_or(0),
        i32::try_from(count).unwrap_or(1),
        i32::try_from(random_prop).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok((item_guid, random_prop))
}

/// Rolls the random "of the …" property id for an AHbot-conjured item.
///
/// Reads the item's random-property *group* from `item_template.randomproperty`, then the candidate
/// `(ench, chance)` rolls for that group from `item_enchantment_template`, and picks one weighted by
/// `chance` ([`crate::loot::pick_random_property`]). Group `0` (or an item with no candidate rows)
/// yields `0`.
///
/// This is the off-map equivalent of [`crate::loot::LootStore::roll_random_property`]: the AHbot has
/// no per-`MapState` `LootStore`, so the same `item_enchantment_template` data is read directly from
/// the pool. upstream: `Item::GenerateItemRandomPropertyId`, as `AhBot::AddAuction` calls it.
///
/// # Errors
/// Returns [`LoadError`] if either lookup fails.
async fn roll_system_random_property(pool: &PgPool, entry: u32) -> Result<u32, LoadError> {
    let Some(group) = sqlx::query_scalar!(
        "SELECT randomproperty FROM vanilla.item_template WHERE entry = $1",
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(0);
    };
    if group == 0 {
        return Ok(0);
    }
    let rows = sqlx::query!(
        "SELECT ench, chance FROM vanilla.item_enchantment_template WHERE entry = $1",
        group,
    )
    .fetch_all(pool)
    .await?;
    // Out-of-range chances are dropped exactly as `LoadRandomEnchantmentsTable` drops them, so the
    // AHbot walks the same cumulative sum the map-side store does.
    let candidates: Vec<(u32, f32)> = rows
        .into_iter()
        .filter(|row| row.chance > 0.000_001 && row.chance <= 100.0)
        .map(|row| (u32::try_from(row.ench).unwrap_or(0), row.chance))
        .collect();
    Ok(crate::loot::pick_random_property(
        &candidates,
        &mut rand::rng(),
    ))
}

/// A listing plus the item-template fields the auction search filters on.
#[derive(Debug, Clone)]
pub struct SearchRow {
    /// The listing.
    pub row: AuctionRow,
    /// The item's name in every locale (the substring filter runs against the *searcher's*).
    /// upstream: the `GetItemLocaleStrings(proto->ItemId, loc_idx, &name)` in
    /// `BuildListAuctionItems`.
    pub name: LocaleText,
    /// The item's quality (0 grey … 5 legendary).
    pub quality: u8,
    /// The item's required level (the search's level-range filter).
    pub required_level: u8,
    /// `item_template.class` (the search's category filter).
    pub item_class: u32,
    /// `item_template.subclass` (the search's sub-category filter).
    pub item_subclass: u32,
    /// `item_template.inventorytype` (the search's slot filter, with chest⇄robe equivalence).
    pub inventory_type: u32,
    /// The template fields the "usable" filter needs (`Player::CanUseItem` + recipe-known).
    pub usable: ItemUsability,
}

/// The item-template projection the auction search filter needs (everything in a [`SearchRow`] except
/// the listing itself). The auction-house actor caches one per item entry so a new post need not
/// re-read the template. upstream: the item fields `BuildListAuctionItems` reads.
#[derive(Debug, Clone, Default)]
pub struct ItemSearchMeta {
    /// The item's name in every locale (the substring filter runs against the *searcher's*).
    pub name: LocaleText,
    /// The item's quality (0 grey … 5 legendary).
    pub quality: u8,
    /// The item's required level.
    pub required_level: u8,
    /// `item_template.class`.
    pub item_class: u32,
    /// `item_template.subclass`.
    pub item_subclass: u32,
    /// `item_template.inventorytype`.
    pub inventory_type: u32,
    /// The "usable" filter fields.
    pub usable: ItemUsability,
}

impl SearchRow {
    /// This listing's cached item meta (used to warm the actor's per-entry cache from a startup load).
    #[must_use]
    pub fn meta(&self) -> ItemSearchMeta {
        ItemSearchMeta {
            name: self.name.clone(),
            quality: self.quality,
            required_level: self.required_level,
            item_class: self.item_class,
            item_subclass: self.item_subclass,
            inventory_type: self.inventory_type,
            usable: self.usable,
        }
    }

    /// Build a search row from a listing and the cached item meta for its entry.
    #[must_use]
    pub fn from_meta(row: AuctionRow, meta: &ItemSearchMeta) -> Self {
        Self {
            row,
            name: meta.name.clone(),
            quality: meta.quality,
            required_level: meta.required_level,
            item_class: meta.item_class,
            item_subclass: meta.item_subclass,
            inventory_type: meta.inventory_type,
            usable: meta.usable,
        }
    }
}

/// The item-template fields `Player::CanUseItem` and the recipe-known check read, loaded alongside a
/// [`SearchRow`] so the "usable" auction filter can run without an `OwnedItem`. upstream:
/// `Player::CanUseItem` / `BuildListAuctionItems` (the `ITEM_CLASS_RECIPE` branch).
#[derive(Debug, Clone, Copy, Default)]
pub struct ItemUsability {
    /// `item_template.allowableclass` race-mask gate (`AllowableClass`).
    pub allowable_class: i32,
    /// `item_template.allowablerace` race-mask gate (`AllowableRace`).
    pub allowable_race: i32,
    /// `item_template.requiredskill` line that must be known.
    pub req_skill: u16,
    /// `item_template.requiredskillrank` minimum value on that line.
    pub req_skill_rank: u16,
    /// `item_template.requiredspell` that must be in the spellbook.
    pub req_spell: u32,
    /// `item_template.spellid_1` — for a recipe, the *cast* spell whose taught spell decides
    /// "already known" (`0` for non-recipes).
    pub recipe_spell: u32,
}

/// `INVTYPE_CHEST`. upstream: ItemPrototype.h.
const INVTYPE_CHEST: u32 = 5;
/// `INVTYPE_ROBE`. upstream: ItemPrototype.h. A cloth chest is in most cases a robe by definition, so
/// a chest-slot search also returns robes. upstream: `BuildListAuctionItems`.
const INVTYPE_ROBE: u32 = 20;
/// `ITEM_CLASS_RECIPE`. upstream: ItemPrototype.h.
const ITEM_CLASS_RECIPE: u32 = 9;

/// The searcher's character fields the "usable" filter reads. upstream: the `Player` getters
/// `CanUseItem` consults (`getClassMask`/`getRaceMask`, `GetSkillValue`, `HasSpell`).
#[derive(Debug, Clone)]
pub struct Searcher<'a> {
    /// `Player::getClass()` (1-based, used to build the class mask).
    pub class: u8,
    /// `Player::getRace()` (1-based, used to build the race mask).
    pub race: u8,
    /// The known skills as `(line, value)` pairs.
    pub skills: &'a [(u16, u16)],
    /// The known spell ids (`HasSpell`).
    pub spells: &'a [u32],
}

/// The category / quality / usable predicates of a `CMSG_AUCTION_LIST_ITEMS` search (the name and
/// level filters are applied separately). Each `Option` is the client's `0xFFFFFFFF` "any" sentinel
/// surfaced as `None`. upstream: `AuctionHouseObject::BuildListAuctionItems`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SearchFilters {
    /// `proto->Class` must equal this (`auctionMainCategory`).
    pub item_class: Option<u32>,
    /// `proto->SubClass` must equal this (`auctionSubCategory`).
    pub item_subclass: Option<u32>,
    /// `proto->InventoryType` must equal this (`auctionSlotID`), with the chest⇄robe equivalence.
    pub inventory_type: Option<u32>,
    /// `proto->Quality` must be ≥ this.
    pub quality: Option<u32>,
    /// Only items the searcher `CanUseItem` (and recipes they don't already know).
    pub usable: bool,
}

/// Whether a search's inventory-type filter accepts `item_inventory_type`. A chest-slot filter also
/// matches robes (`INVTYPE_ROBE`), per the reference's cloth-chest equivalence. upstream:
/// `BuildListAuctionItems` (the `inventoryType != INVTYPE_CHEST || ... != INVTYPE_ROBE` branch).
#[must_use]
pub fn inventory_type_matches(filter: u32, item_inventory_type: u32) -> bool {
    item_inventory_type == filter
        || (filter == INVTYPE_CHEST && item_inventory_type == INVTYPE_ROBE)
}

/// Whether the searcher can use `usable` (class/race/level-free skill/spell gates), mirroring the
/// subset of `Player::CanUseItem` the auction "usable" checkbox applies, plus the recipe-already-known
/// exclusion. The item's required *level* is intentionally not re-checked here — the search's own
/// level-range filter already covers it. upstream: `BuildListAuctionItems` (the `usable` branch:
/// `CanUseItem` + the `ITEM_CLASS_RECIPE` / `HasSpell` test).
#[must_use]
pub fn usable_by_searcher(
    searcher: &Searcher<'_>,
    row: &SearchRow,
    recipe_teaches: impl Fn(u32) -> u32,
) -> bool {
    let u = &row.usable;
    let class_bit = 1_i32 << (i32::from(searcher.class).saturating_sub(1));
    let race_bit = 1_i32 << (i32::from(searcher.race).saturating_sub(1));
    if u.allowable_class & class_bit == 0 || u.allowable_race & race_bit == 0 {
        return false;
    }
    if u.req_skill != 0 {
        match searcher
            .skills
            .iter()
            .find(|(line, _)| *line == u.req_skill)
        {
            None => return false,
            Some((_, value)) if *value < u.req_skill_rank => return false,
            Some(_) => {}
        }
    }
    if u.req_spell != 0 && !searcher.spells.contains(&u.req_spell) {
        return false;
    }
    // The implicit weapon/armor proficiency line must be trained at all. upstream: CanUseItem(Item*)
    // `GetSkill()` branch.
    if let Some(skill) = crate::inventory::required_skill(
        u8::try_from(row.item_class).unwrap_or(0),
        u8::try_from(row.item_subclass).unwrap_or(0),
    ) && !searcher.skills.iter().any(|(line, _)| *line == skill)
    {
        return false;
    }
    // Recipes the searcher already knows are excluded: the cast spell teaches the recipe spell.
    if row.item_class == ITEM_CLASS_RECIPE && u.recipe_spell != 0 {
        let taught = recipe_teaches(u.recipe_spell);
        if taught != 0 && searcher.spells.contains(&taught) {
            return false;
        }
    }
    true
}

/// Whether `row` passes the category and quality filters (the name/level/usable filters are applied
/// by the caller). upstream: `BuildListAuctionItems` (the class/subclass/inventoryType/quality gates).
#[must_use]
pub fn passes_category_filters(row: &SearchRow, filters: &SearchFilters) -> bool {
    if filters
        .item_class
        .is_some_and(|want| row.item_class != want)
    {
        return false;
    }
    if filters
        .item_subclass
        .is_some_and(|want| row.item_subclass != want)
    {
        return false;
    }
    if filters
        .inventory_type
        .is_some_and(|want| !inventory_type_matches(want, row.inventory_type))
    {
        return false;
    }
    if filters
        .quality
        .is_some_and(|want| u32::from(row.quality) < want)
    {
        return false;
    }
    true
}

/// Whether `row`'s name matches the search box, **in the searcher's language**.
///
/// `needle` is already lowercased by the caller (it comes off the wire once, and this runs once per
/// listing). An empty needle matches everything, which is upstream's `wsearchedname.empty()` arm.
///
/// The locale is the deciding argument and the whole reason this is not a one-liner at the call
/// site: a German session's client showed them "Schwert", so "Schwert" is what they type, and
/// matching it against `item_template.name` ("Sword") would return nothing. Upstream reads
/// `player->GetSession()->GetSessionDbLocaleIndex()` at the head of `BuildListAuctionItems` for
/// exactly this test.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `AuctionHouseObject::
/// BuildListAuctionItems` (:590 the locale, :640-643 the `GetItemLocaleStrings` + `Utf8FitTo`)
#[must_use]
pub fn matches_searched_name(row: &SearchRow, lowercased_needle: &str, locale: Locale) -> bool {
    lowercased_needle.is_empty()
        || row
            .name
            .get(locale)
            .to_lowercase()
            .contains(lowercased_needle)
}

/// The `locales_item.name` translations for `entries`, keyed by item entry.
///
/// The returned rows carry **only** the overrides — their default is empty, because the base name
/// lives in `item_template` and is read by whichever query needed it. `LocaleText::with_default`
/// puts the two halves together, which is the same split upstream makes between
/// `ItemPrototype::Name1` and `ItemLocale::Name[idx]`.
///
/// A runtime query, columns read **by name**: `cargo sqlx prepare` is banned for this campaign, and
/// six same-typed `name_locN` neighbours are exactly the shape where a positional bind swaps two
/// locales with neither a compile error nor a DB error. Column types verified against
/// `information_schema`: `entry integer NOT NULL`, `name_loc1..8 character varying NOT NULL`.
///
/// The shipped `locales_item` holds **zero** rows, so today this returns an empty map and every
/// caller falls back to the base name — the layer is correct and inert, not absent.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadItemLocales` (:5091) /
/// `ObjectMgr::GetItemLocaleStrings` (:9646)
pub async fn item_name_locales(
    pool: &PgPool,
    entries: &[i32],
) -> Result<HashMap<u32, LocaleText>, LoadError> {
    if entries.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT entry, name_loc1, name_loc2, name_loc3, name_loc4, name_loc5, name_loc6 \
         FROM vanilla.locales_item WHERE entry = ANY($1)",
    )
    .bind(entries)
    .fetch_all(pool)
    .await?;
    let mut translations = HashMap::with_capacity(rows.len());
    for row in &rows {
        // `entry` is `integer`; pinning the type here rather than inferring it is what stops the
        // silent-empty-result class of bug a runtime query invites.
        let entry: i32 = sqlx::Row::try_get(row, "entry")?;
        let text = LocaleText::from_locale_columns(row, "name", String::new())?;
        translations.insert(u32::try_from(entry).unwrap_or(0), text);
    }
    Ok(translations)
}

/// The persisted charge count for one listing row, out of the batch map [`search`] loads.
///
/// The two tables disagree about the guid's width: `vanilla.auction.item_guid` is `bigint` while
/// `vanilla.item_instance.item_guid` is `integer`, and the map is keyed by the narrow one. A guid
/// that does not fit is not a guid `item_instance` can hold, so it has nothing persisted — folding
/// it onto `0` the way the display fields do would make it collide with a real listing.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` — the `charges` column for this
/// item guid, or nothing.
fn persisted_charges(charges: &HashMap<u32, i32>, item_guid: i64) -> Option<i32> {
    charges.get(&u32::try_from(item_guid).ok()?).copied()
}

/// Loads a house's listings joined with the item-template fields the search filters on. The handler
/// applies the name/level/quality predicates in Rust. upstream: `BuildListAuctionItems`.
///
/// The listed items' persisted charge counts are read in a second batch query rather than joined
/// here: `item_instance.spell_charges` is a column the committed `.sqlx` cache does not know, and
/// widening the checked query below would mean regenerating that cache (forbidden here — see the
/// `sqlx-prepare` Justfile recipe). The same split is made on the login path
/// (`entities::player::items`). A guid absent from the map keeps the template's base, which is
/// upstream's own fallback.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn search(pool: &PgPool, house: HouseType) -> Result<Vec<SearchRow>, LoadError> {
    let rows = sqlx::query!(
        r#"SELECT a.id AS "id!", a.house AS "house!", a.item_guid AS "item_guid!",
                  a.item_entry AS "item_entry!", a.item_count AS "item_count!",
                  a.owner_guid AS "owner_guid!", a.start_bid AS "start_bid!",
                  a.current_bid AS "current_bid!", a.buyout AS "buyout!",
                  a.bidder_guid AS "bidder_guid!", a.deposit AS "deposit!",
                  a.expire_time AS "expire_time!",
                  COALESCE(ii.perm_enchant_id, 0) AS "perm_enchant!",
                  COALESCE(ii.randomprop_id, 0) AS "random_prop!",
                  COALESCE(it.name, '') AS "name!",
                  COALESCE(it.quality, 0) AS "quality!",
                  COALESCE(it.requiredlevel, 0) AS "required_level!",
                  COALESCE(it.class, 0) AS "item_class!",
                  COALESCE(it.subclass, 0) AS "item_subclass!",
                  COALESCE(it.inventorytype, 0) AS "inventory_type!",
                  COALESCE(it.allowableclass, -1) AS "allowable_class!",
                  COALESCE(it.allowablerace, -1) AS "allowable_race!",
                  COALESCE(it.requiredskill, 0) AS "req_skill!",
                  COALESCE(it.requiredskillrank, 0) AS "req_skill_rank!",
                  COALESCE(it.requiredspell, 0) AS "req_spell!",
                  COALESCE(it.spellid_1, 0) AS "recipe_spell!"
           FROM vanilla.auction a
           LEFT JOIN vanilla.item_instance ii ON ii.item_guid = a.item_guid
           LEFT JOIN vanilla.item_template it ON it.entry = a.item_entry
           WHERE a.house = $1 ORDER BY a.id"#,
        i16::from(house.code()),
    )
    .fetch_all(pool)
    .await?;
    let entries: Vec<i32> = rows.iter().map(|row| row.item_entry).collect();
    let translations = item_name_locales(pool, &entries).await?;
    // upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (`ITEM_FIELD_SPELL_CHARGES`)
    let item_guids: Vec<u32> = rows
        .iter()
        .map(|row| u32::try_from(row.item_guid).unwrap_or(0))
        .collect();
    let charges = crate::entities::load_spell_charges(pool, &item_guids).await?;
    let house_ids = house_ids_of(pool, house).await?;
    Ok(rows
        .into_iter()
        .map(|row| SearchRow {
            name: translations
                .get(&u32::try_from(row.item_entry).unwrap_or(0))
                .cloned()
                .unwrap_or_default()
                .with_default(row.name.clone()),
            quality: u8::try_from(row.quality).unwrap_or(0),
            required_level: u8::try_from(row.required_level).unwrap_or(0),
            item_class: u32::try_from(row.item_class).unwrap_or(0),
            item_subclass: u32::try_from(row.item_subclass).unwrap_or(0),
            inventory_type: u32::try_from(row.inventory_type).unwrap_or(0),
            usable: ItemUsability {
                allowable_class: row.allowable_class,
                allowable_race: row.allowable_race,
                req_skill: u16::try_from(row.req_skill).unwrap_or(0),
                req_skill_rank: u16::try_from(row.req_skill_rank).unwrap_or(0),
                req_spell: u32::try_from(row.req_spell).unwrap_or(0),
                recipe_spell: u32::try_from(row.recipe_spell).unwrap_or(0),
            },
            row: {
                let persisted = persisted_charges(&charges, row.item_guid);
                let mut listing = auction_row!(row, persisted);
                listing.house_id = house_ids.get(&listing.id).copied().unwrap_or(0);
                listing
            },
        })
        .collect())
}

/// The cached item-template projection for one entry (the auction-house actor's per-entry search
/// meta). `None` when the entry is absent. upstream: the item fields `BuildListAuctionItems` reads.
///
/// # Errors
/// Returns [`LoadError`] if the lookup fails.
pub async fn item_search_meta(
    pool: &PgPool,
    entry: u32,
) -> Result<Option<ItemSearchMeta>, LoadError> {
    let row = sqlx::query!(
        r#"SELECT COALESCE(name, '') AS "name!", COALESCE(quality, 0) AS "quality!",
                  COALESCE(requiredlevel, 0) AS "required_level!", COALESCE(class, 0) AS "item_class!",
                  COALESCE(subclass, 0) AS "item_subclass!",
                  COALESCE(inventorytype, 0) AS "inventory_type!",
                  COALESCE(allowableclass, -1) AS "allowable_class!",
                  COALESCE(allowablerace, -1) AS "allowable_race!",
                  COALESCE(requiredskill, 0) AS "req_skill!",
                  COALESCE(requiredskillrank, 0) AS "req_skill_rank!",
                  COALESCE(requiredspell, 0) AS "req_spell!",
                  COALESCE(spellid_1, 0) AS "recipe_spell!"
           FROM vanilla.item_template WHERE entry = $1"#,
        i32::try_from(entry).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    let translations = item_name_locales(pool, &[i32::try_from(entry).unwrap_or(0)]).await?;
    Ok(row.map(|r| ItemSearchMeta {
        name: translations
            .get(&entry)
            .cloned()
            .unwrap_or_default()
            .with_default(r.name),
        quality: u8::try_from(r.quality).unwrap_or(0),
        required_level: u8::try_from(r.required_level).unwrap_or(0),
        item_class: u32::try_from(r.item_class).unwrap_or(0),
        item_subclass: u32::try_from(r.item_subclass).unwrap_or(0),
        inventory_type: u32::try_from(r.inventory_type).unwrap_or(0),
        usable: ItemUsability {
            allowable_class: r.allowable_class,
            allowable_race: r.allowable_race,
            req_skill: u16::try_from(r.req_skill).unwrap_or(0),
            req_skill_rank: u16::try_from(r.req_skill_rank).unwrap_or(0),
            req_spell: u32::try_from(r.req_spell).unwrap_or(0),
            recipe_spell: u32::try_from(r.recipe_spell).unwrap_or(0),
        },
    }))
}

/// Records a new high bid (and bidder) on a listing. upstream: `AuctionEntry::UpdateBid`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn update_bid(pool: &PgPool, id: u32, bid: u32, bidder: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.auction SET current_bid = $2, bidder_guid = $3 WHERE id = $1",
        i32::try_from(id).unwrap_or(0),
        i32::try_from(bid).unwrap_or(0),
        i64::from(bidder),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The `SMSG_AUCTION_BIDDER_NOTIFICATION` a bidder on `listing` is sent: "you won" when `won`,
/// otherwise "you were outbid" carrying `bid`. upstream: `WorldSession::SendAuctionBidderNotification`.
#[must_use]
pub fn bidder_notification(
    listing: &AuctionRow,
    bidder: u32,
    bid: u32,
    won: bool,
    two_side: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::auction::bidder_notification(
        HouseRates::listing_house_id(listing, two_side),
        listing.id,
        ObjectGuid::from_high_counter(HighGuid::Player, bidder).raw(),
        // 0 makes the client show ERR_AUCTION_WON_S; a non-zero bid shows ERR_AUCTION_OUTBID_S.
        if won { 0 } else { bid },
        out_bid(bid),
        listing.item_entry,
        listing.item_random_prop.cast_signed(),
    )
}

/// The body of the `AUCTION_WON` letter: the seller's low guid in hex, right-aligned in 16
/// columns, then the winning bid and the buyout. The client reads it for the letter's text.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `AuctionHouseMgr::SendAuctionWonMail`
/// (:136-139 — `width(16) << std::right << std::hex << owner << std::dec << ":" << bid << ":" <<
/// buyout`)
#[must_use]
pub fn won_mail_body(owner: u32, bid: u32, buyout: u32) -> String {
    format!("{owner:>16x}:{bid}:{buyout}")
}

/// The body of the `AUCTION_SUCCESSFUL` letter: the buyer's low guid in hex, right-aligned in 16
/// columns, then the winning bid, the buyout, the deposit and the house cut.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
/// `AuctionHouseMgr::SendAuctionSuccessfulMail` (:183-189)
#[must_use]
pub fn successful_mail_body(bidder: u32, bid: u32, buyout: u32, deposit: u32, cut: u32) -> String {
    format!("{bidder:>16x}:{bid}:{buyout}:{deposit}:{cut}")
}

/// Mails `prev_bidder` their escrowed `prev_bid` back after they were outbid on `listing` (the
/// `AUCTION_OUTBIDDED` letter). upstream: `WorldSession::SendAuctionOutbiddedMail`.
///
/// # Errors
/// Returns [`LoadError`] if the mail insert fails.
pub async fn refund_outbid_mail(
    pool: &PgPool,
    listing: &AuctionRow,
    prev_bidder: u32,
    prev_bid: u32,
    now: i64,
    two_side: bool,
) -> Result<(), LoadError> {
    /// `AUCTION_OUTBIDDED` — the subject's answer word. upstream: `AuctionHouseMgr.h`.
    const AUCTION_OUTBIDDED: u32 = 0;
    crate::mail::insert(
        pool,
        db::mail_ids::allocate(),
        &crate::mail::OutgoingMail {
            message_type: crate::mail::message_type::AUCTION,
            stationery: crate::mail::STATIONERY_AUCTION,
            sender: HouseRates::listing_house_id(listing, two_side),
            receiver: prev_bidder,
            subject: format!(
                "{}:{}:{AUCTION_OUTBIDDED}",
                listing.item_entry, listing.item_random_prop
            ),
            body: String::new(),
            money: prev_bid,
            cod: 0,
            item_guid: None,
            item_entry: None,
            has_items: false,
            checked: crate::mail::check_mask::COPIED,
            deliver_time: now,
            expire_time: now + crate::mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        },
    )
    .await
}

/// Settles a sold auction by mail: the seller is mailed the proceeds (`winning_bid + deposit − the
/// house cut`) in the `AUCTION_SUCCESSFUL` letter and `buyer` is mailed the item in the
/// `AUCTION_WON` letter, each with upstream's subject and body. The server-side AuctionHouseBot
/// calls this when it buys out a player `listing`; the listing itself is removed (in memory and DB)
/// by the auction-house actor, so this does *not* delete the row. No live "you've got mail" ping is
/// sent (the AHbot has no online map); the mail still arrives. `cut` is the house's cut on
/// `winning_bid` with `Rate.Auction.Cut` applied ([`crate::auction_house::AuctionHandle::cut`]);
/// `two_side` picks the sender house id.
/// upstream: `AuctionEntry::AuctionBidWinning` → `AuctionHouseMgr::SendAuctionSuccessfulMail` /
/// `SendAuctionWonMail`.
///
/// # Errors
/// Returns [`LoadError`] if any mail step fails.
pub async fn settle_sale_mail(
    pool: &PgPool,
    listing: &AuctionRow,
    winning_bid: u32,
    cut: u32,
    buyer: u32,
    now: i64,
    two_side: bool,
) -> Result<(), LoadError> {
    /// `AUCTION_WON` / `AUCTION_SUCCESSFUL` — the subjects' answer words.
    /// upstream: `AuctionHouseMgr.h` `MailAuctionAnswers`.
    const AUCTION_WON: u32 = 1;
    const AUCTION_SUCCESSFUL: u32 = 2;
    let (seller, item_guid, item_entry, deposit) = (
        listing.owner,
        listing.item_guid,
        listing.item_entry,
        listing.deposit,
    );
    let proceeds = winning_bid.saturating_add(deposit).saturating_sub(cut);
    let house = HouseRates::listing_house_id(listing, two_side);

    // Proceeds to the seller.
    crate::mail::insert(
        pool,
        db::mail_ids::allocate(),
        &crate::mail::OutgoingMail {
            message_type: crate::mail::message_type::AUCTION,
            stationery: crate::mail::STATIONERY_AUCTION,
            sender: house,
            receiver: seller,
            subject: format!(
                "{item_entry}:{}:{AUCTION_SUCCESSFUL}",
                listing.item_random_prop
            ),
            body: successful_mail_body(buyer, winning_bid, listing.buyout, deposit, cut),
            money: proceeds,
            cod: 0,
            item_guid: None,
            item_entry: None,
            has_items: false,
            checked: crate::mail::check_mask::COPIED,
            deliver_time: now,
            expire_time: now + crate::mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        },
    )
    .await?;

    // Item to the buyer (reparent the item_instance, then mail it).
    crate::entities::detach_item_to_mail(pool, item_guid, buyer).await?;
    crate::mail::insert(
        pool,
        db::mail_ids::allocate(),
        &crate::mail::OutgoingMail {
            message_type: crate::mail::message_type::AUCTION,
            stationery: crate::mail::STATIONERY_AUCTION,
            sender: house,
            receiver: buyer,
            subject: format!("{item_entry}:{}:{AUCTION_WON}", listing.item_random_prop),
            body: won_mail_body(seller, winning_bid, listing.buyout),
            money: 0,
            cod: 0,
            item_guid: Some(item_guid),
            item_entry: Some(item_entry),
            has_items: true,
            checked: crate::mail::check_mask::COPIED,
            deliver_time: now,
            expire_time: now + crate::mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        },
    )
    .await
}

/// Sends a server-side AuctionHouseBot price-negotiation mail (no money, no item) from `sender` to a
/// seller, proposing a lower price. Allocates the mail id internally. upstream: `AhBot::CheckSendMail`.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn send_negotiation_mail(
    pool: &PgPool,
    sender: u32,
    receiver: u32,
    item_entry: u32,
    item_count: u32,
    proposed_price: u32,
    now: i64,
) -> Result<(), LoadError> {
    let body = format!(
        "Hello,\n\nI see you posted item {item_entry} (x{item_count}) to the auction house and I \
         would love to buy it. Could you lower the price to around {proposed_price} copper? I'll \
         take it then.\n\nRegards,\nAHBot",
    );
    crate::mail::insert(
        pool,
        db::mail_ids::allocate(),
        &crate::mail::OutgoingMail {
            message_type: crate::mail::message_type::NORMAL,
            stationery: crate::mail::STATIONERY_DEFAULT,
            sender,
            receiver,
            subject: format!("AH Proposition: item {item_entry}"),
            body,
            money: 0,
            cod: 0,
            item_guid: None,
            item_entry: None,
            has_items: false,
            checked: 0,
            deliver_time: now,
            expire_time: now + crate::mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        },
    )
    .await
}

/// Removes a listing (cancel, sale, or expiry).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete(pool: &PgPool, id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.auction WHERE id = $1",
        i32::try_from(id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shipped `AuctionHouse.dbc` rows (id, faction, deposit %, cut %).
    fn shipped_houses() -> dbc::Dbc {
        let mut dbc = dbc::Dbc::empty();
        for (id, faction, deposit, cut) in [
            (1, 1, 5, 5),
            (2, 3, 5, 5),
            (3, 4, 5, 5),
            (4, 5, 5, 5),
            (5, 6, 5, 5),
            (6, 2, 5, 5),
            (7, 369, 25, 15),
        ] {
            dbc.push_auction_house(id, faction, deposit, cut);
        }
        dbc
    }

    /// The won and successful letters carry upstream's bodies: the other party's low guid in
    /// lower-case hex, right-aligned in 16 columns, then the figures in decimal.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `SendAuctionWonMail`
    /// (:136-139) and `SendAuctionSuccessfulMail` (:183-189)
    #[test]
    fn the_won_and_successful_letters_carry_upstreams_bodies() {
        assert_eq!(
            won_mail_body(0x2A, 1_500, 2_000),
            "              2a:1500:2000"
        );
        assert_eq!(
            successful_mail_body(0xBEEF, 2_000, 2_000, 60, 100),
            "            beef:2000:2000:60:100"
        );
    }

    #[test]
    fn deposit_scales_with_price_count_and_duration() {
        let rates = HouseRates {
            deposit_percent: 15,
            cut_percent: 5,
        };
        // 2h listing (1 block): 100c sell × 4 × 1 × 15% = 60.
        assert_eq!(deposit(rates, 100, 4, MIN_AUCTION_TIME_SECS, 0, 1.0), 60);
        // 24h listing (12 blocks): ×12 the 2h figure.
        assert_eq!(
            deposit(rates, 100, 4, 12 * MIN_AUCTION_TIME_SECS, 0, 1.0),
            60 * 12
        );
        // A free (sell_price 0) item costs nothing to list.
        assert_eq!(deposit(rates, 0, 1, MIN_AUCTION_TIME_SECS, 0, 1.0), 0);
    }

    /// The deposit stays fractional until the very end: the house percent, the minimum and
    /// `Rate.Auction.Deposit` are all applied in float and the result truncated once, so a 3c item
    /// at 15% (0.45c) under a ×3 rate costs 1c (`uint32(1.35)`), not 0, and a ×1.5 rate on 1.5c
    /// costs 2c (`uint32(2.25)`) — no rounding to nearest anywhere.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseMgr::GetAuctionDeposit` (:65-77)
    #[test]
    fn the_deposit_is_floored_scaled_and_truncated_in_float() {
        let rates = HouseRates {
            deposit_percent: 15,
            cut_percent: 5,
        };
        assert_eq!(deposit(rates, 3, 1, MIN_AUCTION_TIME_SECS, 0, 3.0), 1);
        assert_eq!(deposit(rates, 10, 1, MIN_AUCTION_TIME_SECS, 0, 1.5), 2);
        assert_eq!(
            deposit(rates, 7, 1, MIN_AUCTION_TIME_SECS, 0, 1.0),
            1,
            "1.05c"
        );
        assert_eq!(
            deposit(rates, 7, 1, MIN_AUCTION_TIME_SECS, 0, 1.9),
            1,
            "1.995c"
        );
        assert_eq!(
            deposit(rates, 1, 1, MIN_AUCTION_TIME_SECS, 5, 0.5),
            2,
            "the minimum is applied before the rate: uint32(5 × 0.5)"
        );
    }

    /// The faction houses charge 5% deposit and 5% cut; the goblin house 25% and 15%. With
    /// two-side auctions every pool is charged by house 1.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseMgr::GetAuctionDeposit` (`entry->depositPercent`), `AuctionEntry::GetAuctionCut`
    /// (`auctionHouseEntry->cutPercent`) and `GetAuctionHouseEntry` (`houseid = 1` under two-side).
    #[test]
    fn deposit_and_cut_come_from_the_houses_dbc_row() {
        let dbc = shipped_houses();
        let faction = HouseRates::of(&dbc, HouseType::Alliance, false).expect("house 2");
        let horde = HouseRates::of(&dbc, HouseType::Horde, false).expect("house 6");
        let goblin = HouseRates::of(&dbc, HouseType::Neutral, false).expect("house 7");
        let two_side = HouseRates::of(&dbc, HouseType::Neutral, true).expect("house 1");

        // A 24h listing of a 1g item at Stormwind: 1g × 12 × 5% = 60s.
        assert_eq!(deposit(faction, 10_000, 1, 24 * 3600, 0, 1.0), 6_000);
        assert_eq!(deposit(horde, 10_000, 1, 24 * 3600, 0, 1.0), 6_000);
        assert_eq!(deposit(goblin, 10_000, 1, 24 * 3600, 0, 1.0), 30_000);
        // A 100g sale at Booty Bay pays 15g; at a faction house 5g.
        assert_eq!(cut(goblin, 1_000_000, 1.0), 150_000);
        assert_eq!(cut(faction, 1_000_000, 1.0), 50_000);
        assert_eq!(cut(two_side, 1_000_000, 1.0), 50_000);
        assert_eq!(cut(faction, 0, 1.0), 0);
        assert_eq!(
            HouseRates::of(&dbc::Dbc::empty(), HouseType::Alliance, false),
            None
        );
    }

    /// `Rate.Auction.Cut` scales the cut inside upstream's one float expression, truncated once —
    /// never a rate applied to an already-floored cut, and never rounded.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `AuctionEntry::GetAuctionCut`.
    #[test]
    fn the_cut_rate_scales_inside_one_truncation() {
        let rates = HouseRates {
            deposit_percent: 5,
            cut_percent: 5,
        };
        assert_eq!(cut(rates, 99, 1.5), 7, "7.425 → 7, not 4 × 1.5 = 6");
        assert_eq!(
            cut(rates, 100, 1.1),
            5,
            "5.5 truncates, it does not round to 6"
        );
        assert_eq!(cut(rates, 199, 1.5), 14);
        assert_eq!(cut(rates, 1_000, 0.0), 0);
    }

    /// An auctioneer's house comes from ITS faction, not the visitor's race: the three goblin
    /// towns answer house 7 (the neutral pool), the capitals their own house, and an unlisted
    /// template its faction-group side.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseMgr::GetAuctionHouseEntry` / `GetAuctionHouseTeam` / `GetAuctionsMap`.
    #[test]
    fn the_auctioneers_faction_picks_the_house() {
        for goblin in [120, 474, 855] {
            assert_eq!(auctioneer_house_id(goblin, Some(2), false), 7);
        }
        assert_eq!(auctioneer_house_id(12, None, false), 1);
        assert_eq!(auctioneer_house_id(80, None, false), 3);
        assert_eq!(auctioneer_house_id(104, None, false), 5);
        assert_eq!(auctioneer_house_id(9_999, Some(2), false), 1);
        assert_eq!(auctioneer_house_id(9_999, Some(4), false), 6);
        assert_eq!(auctioneer_house_id(9_999, Some(1), false), 7);
        assert_eq!(auctioneer_house_id(9_999, None, false), 7);
        assert_eq!(
            auctioneer_house_id(120, Some(0), true),
            1,
            "two-side is house 1"
        );

        assert_eq!(HouseType::for_house_id(3, false), HouseType::Alliance);
        assert_eq!(HouseType::for_house_id(4, false), HouseType::Horde);
        assert_eq!(HouseType::for_house_id(7, false), HouseType::Neutral);
        assert_eq!(HouseType::for_house_id(1, true), HouseType::Neutral);

        assert_eq!(player_house_id(true, 0, false), 1);
        assert_eq!(player_house_id(true, -1, false), 6);
        assert_eq!(player_house_id(false, 0, false), 6);
        assert_eq!(player_house_id(false, -1, false), 1);
        assert_eq!(player_house_id(false, 1, false), 7);
        assert_eq!(player_house_id(false, 1, true), 1);

        // A listing saved before its house was recorded answers its pool's house: house 1
        // under two-side.
        let mut legacy = charged_listing(None);
        legacy.house = HouseType::Neutral.code();
        legacy.house_id = 0;
        assert_eq!(HouseRates::listing_house_id(&legacy, false), 7);
        assert_eq!(HouseRates::listing_house_id(&legacy, true), 1);
    }

    /// A listing answers the house it was created at — a Darnassus auctioneer's listing is mailed
    /// from house 3 and reported to its bidders as house 3, not as the Alliance pool's 2 — and a GM
    /// or AuctionHouseBot listing the 1/6/7 upstream gives those paths.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.h `AuctionEntry::GetHouseId`
    /// (`auctionHouseEntry->houseId`); classic/src/game/Chat/Level3.cpp `HandleAuctionItemCommand`
    /// and `AhBot::auctionIds`
    #[test]
    fn a_listing_answers_the_house_it_was_created_at() {
        let mut darnassus = charged_listing(None);
        darnassus.house = HouseType::Alliance.code();
        darnassus.house_id = 3;
        assert_eq!(HouseRates::listing_house_id(&darnassus, false), 3);
        let (_, body) = bidder_notification(&darnassus, 7, 100, false, false);
        assert_eq!(body.get(..4), Some(&3_u32.to_le_bytes()[..]));
        assert_eq!(HouseType::Alliance.listing_house(), 1);
        assert_eq!(HouseType::Horde.listing_house(), 6);
        assert_eq!(HouseType::Neutral.listing_house(), 7);
    }

    #[test]
    fn the_outbid_increment_is_five_percent_with_a_one_copper_floor() {
        assert_eq!(out_bid(1_000), 50);
        assert_eq!(out_bid(10), 1, "a tiny bid still needs at least 1c more");
    }

    #[test]
    fn the_list_item_reports_the_outbid_only_once_bidding_starts() {
        let now = 1_000;
        let mut row = AuctionRow {
            id: 1,
            house: 0,
            house_id: 1,
            item_guid: 5,
            item_entry: 42,
            item_count: 1,
            owner: 7,
            start_bid: 500,
            current_bid: 0,
            buyout: 2_000,
            bidder: 0,
            deposit: 60,
            expire_time: now + MIN_AUCTION_TIME_SECS,
            item_perm_enchant: 0,
            item_random_prop: 0,
            item_spell_charges: None,
        };
        // No bids: minimum_bid is 0.
        assert_eq!(row.to_list_item(now, 0).minimum_bid, 0);
        // After a bid: minimum_bid is the outbid increment.
        row.current_bid = 1_000;
        assert_eq!(row.to_list_item(now, 0).minimum_bid, out_bid(1_000));
    }

    /// A listing whose item has spent charges, at a distinct guid; `charges` is what
    /// `item_instance.spell_charges` holds for it (`None` = never spent).
    fn charged_listing(charges: Option<i32>) -> AuctionRow {
        AuctionRow {
            id: 9,
            house: 0,
            house_id: 1,
            item_guid: 77,
            item_entry: 5512,
            item_count: 1,
            owner: 7,
            start_bid: 500,
            current_bid: 0,
            buyout: 2_000,
            bidder: 0,
            deposit: 60,
            expire_time: MIN_AUCTION_TIME_SECS,
            item_perm_enchant: 0,
            item_random_prop: 0,
            item_spell_charges: charges,
        }
    }

    /// A charged listing reaches the auction browser with its REMAINING charge count, as a raw
    /// reinterpret of the signed field.
    ///
    /// The browser packet hard-coded `item_charges: 0`, so every charged item on the auction house
    /// showed as spent — the third leg of the same defect already fixed in the mail inbox and the
    /// trade window. Measured on the live DB: 2932 item templates carry charges, 2909 of them
    /// NEGATIVE (the count is negative when the item is destroyed on its last use), and 2175 of the
    /// charged templates are auctionable at all (not bind-on-pickup/quest, not conjured, no
    /// duration) — 2172 of those negative. Of the 24 listings standing right now, 7 are charged
    /// templates and every one of them has base `-1`, so a clamp reads identically to the bug.
    ///
    /// Mutation: `item_charges: 0`, or `.max(0)` / `.unsigned_abs()` / `.clamp(0, i32::MAX)` around
    /// the cast, fails this test.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionEntry::BuildAuctionInfo` (:722 `data << uint32(pItem->GetSpellCharges());`, carrying
    /// the comment `// item->charge FFFFFFF`)
    #[test]
    fn a_part_spent_charged_listing_shows_its_remaining_count_unclamped() {
        // Arrange: a 20-use expendable with 3 uses left, listed. Its template base is -20.
        let spent = charged_listing(Some(-3));

        // Act
        let listed = spent.to_list_item(0, -20);

        // Assert: -3 as the client reads it — not 0, not 3, and not the template's -20.
        assert_eq!(listed.charges, 0xFFFF_FFFD);

        // A surviving (positive-charge) item reinterprets to itself.
        let trinket = charged_listing(Some(5));
        assert_eq!(trinket.to_list_item(0, 10).charges, 5);
    }

    /// A listing whose instance has never spent a charge shows the TEMPLATE's base count, which is
    /// what upstream's live `Item` carries: `Item::LoadFromDB` seeds `ITEM_FIELD_SPELL_CHARGES`
    /// from `proto->Spells[i].SpellCharges` whenever nothing usable is persisted, and
    /// `BuildAuctionInfo` reads that field back.
    ///
    /// The base is exercised negative because that is the real data: every charged listing standing
    /// on the live server has base `-1`, so a fallback that floors at zero is indistinguishable
    /// from the bug it replaces.
    ///
    /// Mutation: `.unwrap_or(0)` (dropping the template fallback) fails this test.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB`
    #[test]
    fn an_untouched_charged_listing_falls_back_to_the_template_base() {
        // Arrange: nothing persisted for this guid.
        let untouched = charged_listing(None);

        // Act + Assert: a single-use expendable's -1 reaches the client as 0xFFFFFFFF.
        assert_eq!(untouched.to_list_item(0, -1).charges, 0xFFFF_FFFF);
        // A positive base is carried verbatim, and a chargeless template still sends 0.
        assert_eq!(untouched.to_list_item(0, 5).charges, 5);
        assert_eq!(untouched.to_list_item(0, 0).charges, 0);
    }

    /// The batch charge map is keyed by the NARROW guid, and a listing whose `bigint` guid does not
    /// fit an `integer` resolves to "nothing persisted" rather than colliding with guid `0`.
    ///
    /// This is the join the compile-time-checked query cannot make, so nothing but this test and
    /// `the_auction_charge_lookup_decodes_against_the_live_schema` stands behind it — and the live
    /// one is currently vacuous in this arm, because `item_instance.spell_charges` holds zero rows
    /// on the shipped data.
    ///
    /// Mutation: returning a bare `None`, or keying on `u32::try_from(..).unwrap_or(0)`, fails this
    /// test.
    #[test]
    fn the_persisted_charge_lookup_is_keyed_by_the_narrowed_item_guid() {
        let mut charges = HashMap::new();
        charges.insert(0_u32, 99); // a listing at guid 0 would be the collision target
        charges.insert(77_u32, -3);

        assert_eq!(persisted_charges(&charges, 77), Some(-3), "the listed guid");
        assert_eq!(persisted_charges(&charges, 78), None, "nothing persisted");
        assert_eq!(
            persisted_charges(&charges, i64::from(u32::MAX) + 1),
            None,
            "a guid `item_instance` cannot hold must not fall onto guid 0"
        );
    }

    /// A bare listing row; the template fields are filled per test.
    fn search_row() -> SearchRow {
        SearchRow {
            row: AuctionRow {
                id: 1,
                house: 0,
                house_id: 0,
                item_guid: 1,
                item_entry: 1,
                item_count: 1,
                owner: 1,
                start_bid: 1,
                current_bid: 0,
                buyout: 0,
                bidder: 0,
                deposit: 0,
                expire_time: 0,
                item_perm_enchant: 0,
                item_random_prop: 0,
                item_spell_charges: None,
            },
            name: LocaleText::new("Test Item".to_owned()),
            quality: 2,
            required_level: 10,
            item_class: 4,
            item_subclass: 1,
            inventory_type: 5,
            usable: ItemUsability {
                allowable_class: -1,
                allowable_race: -1,
                req_skill: 0,
                req_skill_rank: 0,
                req_spell: 0,
                recipe_spell: 0,
            },
        }
    }

    /// The auction search box matches the item name **the searcher's client showed them**.
    ///
    /// A German player sees "Schwert" and types "Schwert"; matching that against
    /// `item_template.name` ("Sword") would return an empty auction house on a realm that has a
    /// locale pack. Upstream reads the session locale at the top of `BuildListAuctionItems` and
    /// runs its `Utf8FitTo` against the localized name for precisely that reason.
    ///
    /// The override is seeded, not loaded: `locales_item` holds zero rows, so against the live data
    /// a matcher that ignored its locale argument would pass every possible test.
    ///
    /// Mutation: `matches_searched_name` reading `row.name.default_text()` instead of
    /// `row.name.get(locale)` fails this and only this test.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseObject::BuildListAuctionItems` (:590, :640-643)
    #[test]
    fn the_search_box_matches_the_searchers_language() {
        // Arrange: one listing whose name is "Sword" at enUS and "Schwert" in German.
        let mut row = search_row();
        row.name = LocaleText::new("Sword".to_owned());
        row.name.set(Locale::DeDe, "Schwert".to_owned());

        // Assert: each session matches its own language and not the other's.
        assert!(
            matches_searched_name(&row, "sword", Locale::EnUs),
            "an enUS session searching its own name finds the listing"
        );
        assert!(
            !matches_searched_name(&row, "schwert", Locale::EnUs),
            "an enUS session must not match the German name it was never shown"
        );
        assert!(
            matches_searched_name(&row, "schwert", Locale::DeDe),
            "a deDE session searching what its client displayed finds the listing"
        );
        assert!(
            !matches_searched_name(&row, "sword", Locale::DeDe),
            "a deDE session searching the untranslated name does not"
        );

        // A locale with no override of its own falls through to `content_default`, which is
        // `LocaleText`'s rule and upstream's `if (name.empty())` guard.
        assert!(
            matches_searched_name(&row, "sword", Locale::FrFr),
            "an untranslated locale reads the base name"
        );

        // An empty search box matches every listing whatever the locale — upstream's
        // `wsearchedname.empty()` arm, which must not be locale-sensitive.
        assert!(matches_searched_name(&row, "", Locale::DeDe));
    }

    /// The `locales_item` runtime query is valid against the shipped schema.
    ///
    /// A runtime `sqlx::query` is not type-checked at build time — three outages in this project
    /// came from exactly that — so this puts the live database on the other side of it. What it
    /// does and does not prove, measured rather than assumed:
    ///
    /// - **Exercised.** The statement runs, so every column it names exists and the `= ANY($1)`
    ///   bind of `&[i32]` is accepted against `entry integer`.
    /// - **NOT exercised.** `locales_item` holds **zero** rows, so the per-row `try_get` loop never
    ///   executes. `entry` is `integer` in `information_schema` (checked by hand, and unlike
    ///   `locales_trainer_greeting.entry`, which is `bigint`) — but a wrong decode type here would
    ///   survive this test and the whole suite, and would first fail the day someone imports a
    ///   translation pack. That is not claimed closed.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_item_name_locale_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Two real item entries (Thunderfury and a vendor trinket); the query running at all is the
        // assertion, and an empty result is the correct answer on the shipped data.
        let translations = item_name_locales(&pool, &[19019, 6948]).await?;
        assert!(
            translations.len() <= 2,
            "one row per requested entry at most"
        );
        Ok(())
    }

    /// A listing's house round-trips through the runtime insert and `house_ids_of`: the
    /// `house_id` column (migration 0094) takes the `smallint` the insert binds, and a listing
    /// written without one reads back as `0`.
    ///
    /// upstream: `auction.houseid`, written by `AuctionHouseObject::AddAuction`
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_auction_house_id_column_decodes_against_the_live_schema() -> anyhow::Result<()> {
        /// An auction id no allocator reaches.
        const PROBE: u32 = 2_000_000_917;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;
        let item_guid: i32 =
            sqlx::query_scalar("SELECT item_guid FROM vanilla.item_instance LIMIT 1")
                .fetch_one(&pool)
                .await?;
        let clear = || async {
            sqlx::query("DELETE FROM vanilla.auction WHERE id = $1 OR id = $2")
                .bind(i32::try_from(PROBE)?)
                .bind(i32::try_from(PROBE + 1)?)
                .execute(&pool)
                .await?;
            anyhow::Ok(())
        };
        clear().await?;
        let listing = NewAuction {
            house: HouseType::Alliance,
            house_id: 3,
            item_guid: u32::try_from(item_guid)?,
            item_entry: 4604,
            item_count: 1,
            owner: 0,
            start_bid: 1,
            buyout: 2,
            deposit: 0,
            expire_time: 0,
        };
        let result = async {
            insert(&pool, PROBE, &listing).await?;
            insert(
                &pool,
                PROBE + 1,
                &NewAuction {
                    house_id: 0,
                    ..listing.clone()
                },
            )
            .await?;
            sqlx::query("UPDATE vanilla.auction SET house_id = NULL WHERE id = $1")
                .bind(i32::try_from(PROBE + 1)?)
                .execute(&pool)
                .await?;
            let ids = house_ids_of(&pool, HouseType::Alliance).await?;
            anyhow::ensure!(ids.get(&PROBE) == Some(&3), "the recorded house reads back");
            anyhow::ensure!(ids.get(&(PROBE + 1)) == Some(&0), "a NULL house reads as 0");
            anyhow::Ok(())
        }
        .await;
        clear().await?;
        result
    }

    /// [`search`] pairs a compile-time-checked join with a **runtime** batch charge lookup
    /// ([`crate::entities::load_spell_charges`]), and the two disagree about the guid's width:
    /// `vanilla.auction.item_guid` is `bigint` while `vanilla.item_instance.item_guid` is
    /// `integer`. A narrowing that keyed the map wrongly would return every listing with no
    /// persisted charges and look exactly like healthy data — no error, no failing offline test.
    /// This puts the live database on the other side of it.
    ///
    /// What it proves, measured rather than assumed:
    ///
    /// - **Exercised.** Both statements run for all three houses, so the `= ANY($1)` bind of
    ///   `&[i32]` is accepted against `item_instance.item_guid integer`.
    /// - **Exercised.** The `Some`/`None` split matches a direct count from SQL, so the map is
    ///   keyed by the same guid the listing carries.
    /// - **Exercised on real rows.** Every standing listing resolves to the charge count its
    ///   template says it should have, through the real listing path
    ///   ([`AuctionRow::to_list_item`]).
    /// - **Currently vacuous in one arm.** `item_instance.spell_charges` was added recently and
    ///   holds **zero** non-NULL rows, so the persisted branch compares 0 against 0 today. It
    ///   lights up the first time a charge is spent on a listed item; the guid-width claim above is
    ///   not yet proven by data, only by `information_schema`.
    ///
    /// Named to be collected by `just check-db`. Apart from bringing the character schema up to
    /// date it is read-only: it runs `SELECT`s and nothing else.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_auction_charge_lookup_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        // `search` reads `auction.house_id` (migration 0094), so the schema must be current.
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        let mut listings = Vec::new();
        for house in [HouseType::Alliance, HouseType::Horde, HouseType::Neutral] {
            listings.extend(search(&pool, house).await?);
        }

        // The `Some` arm must agree with what the table actually holds, for the listed guids only.
        let persisted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.auction a \
             JOIN vanilla.item_instance ii ON ii.item_guid = a.item_guid \
             WHERE ii.spell_charges IS NOT NULL",
        )
        .fetch_one(&pool)
        .await?;
        let resolved = listings
            .iter()
            .filter(|listing| listing.row.item_spell_charges.is_some())
            .count();
        assert_eq!(
            i64::try_from(resolved).unwrap_or(-1),
            persisted,
            "every listing with a persisted charge count must come back carrying it"
        );

        // And each standing listing must reach the browser at its template's base when nothing is
        // persisted — the arm the live data actually exercises (every charged listing on this
        // server has base -1, which must reach the client as 0xFFFFFFFF, not 0).
        for listing in &listings {
            // `search` LEFT JOINs the template, so a listing may reference an entry the world data
            // no longer has; that listing has no base and is not what this arm is about.
            let Some(base) = sqlx::query_scalar::<_, i16>(
                "SELECT spellcharges_1 FROM vanilla.item_template WHERE entry = $1",
            )
            .bind(i32::try_from(listing.row.item_entry).unwrap_or(0))
            .fetch_optional(&pool)
            .await?
            else {
                continue;
            };
            let expected = listing
                .row
                .item_spell_charges
                .unwrap_or_else(|| i32::from(base));
            assert_eq!(
                listing.row.to_list_item(0, i32::from(base)).charges,
                expected.cast_unsigned(),
                "listing {} (entry {}) must send its own charge count",
                listing.row.id,
                listing.row.item_entry
            );
        }
        Ok(())
    }

    #[test]
    fn category_filters_match_class_subclass_and_quality_floor() {
        let row = search_row(); // class 4, subclass 1, invtype 5, quality 2
        let any = SearchFilters::default();
        assert!(
            passes_category_filters(&row, &any),
            "no filters matches all"
        );

        let wrong_class = SearchFilters {
            item_class: Some(2),
            ..any
        };
        assert!(!passes_category_filters(&row, &wrong_class));

        let wrong_subclass = SearchFilters {
            item_subclass: Some(2),
            ..any
        };
        assert!(!passes_category_filters(&row, &wrong_subclass));

        // Quality is a floor: a quality-3 search excludes a quality-2 item.
        let too_fine = SearchFilters {
            quality: Some(3),
            ..any
        };
        assert!(!passes_category_filters(&row, &too_fine));
        let at_floor = SearchFilters {
            quality: Some(2),
            ..any
        };
        assert!(passes_category_filters(&row, &at_floor), "quality ≥ floor");
    }

    #[test]
    fn chest_inventory_filter_also_returns_robes() {
        // Filter INVTYPE_CHEST(5); a robe(20) item must still match.
        assert!(inventory_type_matches(INVTYPE_CHEST, INVTYPE_ROBE));
        // The reverse is not true: a robe-slot filter does not return chests.
        assert!(!inventory_type_matches(INVTYPE_ROBE, INVTYPE_CHEST));
        // Exact match for any non-chest type.
        assert!(inventory_type_matches(1, 1));
        assert!(!inventory_type_matches(1, 2));
    }

    #[test]
    fn usable_excludes_a_recipe_the_searcher_already_knows() {
        // A recipe item (class 9) whose cast spell 100 teaches spell 200.
        let mut row = search_row();
        row.item_class = ITEM_CLASS_RECIPE;
        row.item_subclass = 0;
        row.usable.recipe_spell = 100;
        let teaches = |cast: u32| if cast == 100 { 200 } else { 0 };

        // Knows the taught spell → already known → excluded.
        let known = Searcher {
            class: 1,
            race: 1,
            skills: &[],
            spells: &[200],
        };
        assert!(!usable_by_searcher(&known, &row, teaches));

        // Doesn't know it → usable.
        let unknown = Searcher {
            class: 1,
            race: 1,
            skills: &[],
            spells: &[],
        };
        assert!(usable_by_searcher(&unknown, &row, teaches));
    }

    #[test]
    fn usable_honours_class_skill_and_spell_gates() {
        let teaches = |_: u32| 0;

        // An item restricted to class bit 2 (mask 0b10) excludes a class-1 searcher.
        let mut row = search_row();
        row.item_class = 0; // misc, no implicit proficiency line
        row.item_subclass = 0;
        row.usable.allowable_class = 0b10;
        let warrior = Searcher {
            class: 1,
            race: 1,
            skills: &[],
            spells: &[],
        };
        assert!(!usable_by_searcher(&warrior, &row, teaches), "class gate");

        // A required skill the searcher lacks excludes it; meeting the rank passes.
        let mut skilled = search_row();
        skilled.item_class = 0;
        skilled.item_subclass = 0;
        skilled.usable.req_skill = 333; // Enchanting
        skilled.usable.req_skill_rank = 100;
        let no_skill = Searcher {
            class: 1,
            race: 1,
            skills: &[],
            spells: &[],
        };
        assert!(!usable_by_searcher(&no_skill, &skilled, teaches));
        let has_skill = Searcher {
            class: 1,
            race: 1,
            skills: &[(333, 150)],
            spells: &[],
        };
        assert!(usable_by_searcher(&has_skill, &skilled, teaches));

        // A required spell the searcher lacks excludes it.
        let mut spelled = search_row();
        spelled.item_class = 0;
        spelled.item_subclass = 0;
        spelled.usable.req_spell = 777;
        assert!(!usable_by_searcher(&no_skill, &spelled, teaches));
    }
}
