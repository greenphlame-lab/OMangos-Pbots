//! In-memory authoritative auction house — the source of truth for auction *reads*, with the
//! `vanilla.auction` table demoted to write-behind persistence. See ADR 0012.
//!
//! upstream: `AuctionHouseObject` (the in-memory listing map CMaNGOS keeps per faction house).
//!
//! Auctions are global and house-partitioned (Alliance/Horde/Neutral), but the writers live on three
//! different threads: the per-map tasks (sell/bid/remove), the world loop (the expiry sweep), and the
//! random-bot manager thread (the AHbot). Rather than guard one structure with a lock, a single actor
//! task owns the authoritative [`AuctionHouses`] and everyone reaches it over a channel — the ADR 0001
//! actor idiom. The state transitions ([`AuctionHouses::post`]/[`bid`](AuctionHouses::bid)/
//! [`remove`](AuctionHouses::remove)/[`collect_expired`](AuctionHouses::collect_expired)) are pure and
//! unit-tested here; the actor wraps them, enqueues the matching DB row write through
//! [`crate::persist`], and replies with the outcome the caller needs to apply money/item/mail effects.
//!
//! Callers send only an [`AuctionRow`]; the actor owns the item-template projection
//! ([`auction::ItemSearchMeta`]) the search filter needs, fetching it once per entry. Bid/remove/get
//! key on the globally-unique auction id, so callers never thread the house through.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::PgPool;
use tokio::sync::{mpsc, oneshot};

use crate::auction::{self, AuctionRow, HouseType, ItemSearchMeta, NewAuction, SearchRow};
use crate::entities::LoadError;

/// How often the actor sweeps for expired listings. upstream: the auction-house update cadence.
const SWEEP_INTERVAL: Duration = Duration::from_mins(1);

/// The authoritative in-memory listing set, keyed by the globally-unique auction id. Each listing is a
/// [`SearchRow`] (the [`AuctionRow`] plus the cached item-template fields the search filter reads), so
/// every read path is served from memory without touching the item template again.
#[derive(Default)]
pub struct AuctionHouses {
    listings: HashMap<u32, SearchRow>,
}

/// The result of applying a bid, for the caller to settle money/mail against. upstream: the branches
/// of `HandleAuctionPlaceBid` / `AuctionEntry::UpdateBid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BidOutcome {
    /// A new high bid was recorded. The previous high bidder (if any) must be refunded `prev_bid`.
    Accepted {
        /// The outbid player's low guid (`0` = there was no prior bidder).
        prev_bidder: u32,
        /// The outbid player's bid, to mail back to them.
        prev_bid: u32,
    },
    /// The buyout was met: the listing is gone. The caller mails the item to the buyer and the
    /// proceeds (`paid + deposit − cut`) to the seller.
    Bought {
        /// The pool the listing was in (for the settlement mail's sender).
        house: u8,
        /// The seller's low guid (mail proceeds here).
        seller: u32,
        /// The won item's `item_instance` guid.
        item_guid: u32,
        /// The won item's template entry.
        item_entry: u32,
        /// The won item's stack size.
        item_count: u32,
        /// The deposit the seller paid (folded into the proceeds).
        deposit: u32,
        /// What the buyer paid (the buyout).
        paid: u32,
        /// The high bidder the buyout displaced (`0` = none) — refunded `prev_bid` unless it is
        /// the buyer, who then pays only the difference. upstream: the buyout runs through
        /// `AuctionEntry::UpdateBid` like any bid.
        prev_bidder: u32,
        /// The displaced high bid.
        prev_bid: u32,
    },
    /// The bid did not apply (too low, listing gone, or the bidder owns the listing).
    Rejected,
    /// The listing's bid state is no longer the one the caller validated against (see
    /// [`ListingBid`]): another bid, buyout or cancel reached the actor first. Nothing changed; the
    /// caller re-reads the listing and validates again.
    Stale,
}

impl BidOutcome {
    /// The high bidder this bid displaced and the bid to refund them, when there was one and it
    /// was someone other than `bidder` (a bidder raising their own bid pays only the difference
    /// and is refunded nothing). Both a plain bid and a buyout displace the standing bid.
    /// upstream: `AuctionEntry::UpdateBid` — `if (bidder) WorldSession::SendAuctionOutbiddedMail`
    /// on the `newbidder != bidder` branch.
    #[must_use]
    pub fn displaced(&self, bidder: u32) -> Option<(u32, u32)> {
        let (prev_bidder, prev_bid) = match *self {
            BidOutcome::Accepted {
                prev_bidder,
                prev_bid,
            }
            | BidOutcome::Bought {
                prev_bidder,
                prev_bid,
                ..
            } => (prev_bidder, prev_bid),
            BidOutcome::Rejected | BidOutcome::Stale => return None,
        };
        (prev_bidder != 0 && prev_bidder != bidder).then_some((prev_bidder, prev_bid))
    }
}

/// A listing's bid state as a caller read and validated it. Passed back with a bid or cancel so the
/// actor applies it only if the listing is still in exactly that state — the compare-and-set that
/// makes the actor's answer authoritative. Every map task reaches one shared actor, and a handler
/// awaits (a DB read, the snapshot itself) between reading a listing and acting on it; upstream
/// handles auction opcodes serially on the world thread and has no such window.
/// upstream: the single authoritative `AuctionEntry` `HandleAuctionPlaceBid` /
/// `HandleAuctionRemoveItem` validate and update in one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListingBid {
    /// The standing bid (`0` = none).
    pub current_bid: u32,
    /// The standing high bidder's low guid (`0` = none).
    pub bidder: u32,
}

impl ListingBid {
    /// The bid state of `row`.
    #[must_use]
    pub fn of(row: &AuctionRow) -> Self {
        Self {
            current_bid: row.current_bid,
            bidder: row.bidder,
        }
    }
}

/// The result of a cancel request. upstream: `HandleAuctionRemoveItem`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveResult {
    /// The listing is gone; settle from the outcome.
    Removed(RemoveOutcome),
    /// The listing's bid state moved since the caller's snapshot (see [`ListingBid`]); nothing
    /// changed.
    Stale,
    /// The listing is gone, or is not the requester's.
    Refused,
}

/// The result of cancelling a listing, for the caller to return the item / refund the high bidder.
/// upstream: `HandleAuctionRemoveItem`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// The seller's low guid (the item returns here).
    pub owner: u32,
    /// The listed item's `item_instance` guid.
    pub item_guid: u32,
    /// The listed item's template entry.
    pub item_entry: u32,
    /// The listed item's stack size.
    pub item_count: u32,
    /// The current high bid (`0` = none) — a non-zero value owes the high bidder a refund and the
    /// seller the cancellation cut.
    pub current_bid: u32,
    /// The current high bidder's low guid (`0` = none).
    pub bidder: u32,
}

impl AuctionHouses {
    /// An empty auction house.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Total live listings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.listings.len()
    }

    /// Whether there are no live listings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.listings.is_empty()
    }

    /// Add an authoritative listing (its id is allocated and item fields cached by the caller/actor).
    /// upstream: `AuctionHouseObject::AddAuction`.
    pub fn post(&mut self, listing: SearchRow) {
        self.listings.insert(listing.row.id, listing);
    }

    /// A single listing by id (the bid/remove validation snapshot). upstream: `GetAuction`.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<AuctionRow> {
        self.listings.get(&id).map(|l| l.row.clone())
    }

    /// The listings a player is selling in a house. upstream: `BuildListOwnerItems`.
    #[must_use]
    pub fn owner(&self, house: u8, owner: u32) -> Vec<AuctionRow> {
        self.listings
            .values()
            .filter(|l| l.row.house == house && l.row.owner == owner)
            .map(|l| l.row.clone())
            .collect()
    }

    /// The listings a player is the high bidder on, in a house. upstream: `BuildListBidderItems`.
    #[must_use]
    pub fn bidder(&self, house: u8, bidder: u32) -> Vec<AuctionRow> {
        self.listings
            .values()
            .filter(|l| l.row.house == house && l.row.bidder == bidder)
            .map(|l| l.row.clone())
            .collect()
    }

    /// Every listing in a house, with its search fields, for the searcher's filter pass. upstream:
    /// `BuildListAuctionItems` (the filtering stays on the map task, which holds the searcher).
    #[must_use]
    pub fn search_candidates(&self, house: u8) -> Vec<SearchRow> {
        self.listings
            .values()
            .filter(|l| l.row.house == house)
            .cloned()
            .collect()
    }

    /// Every listing across all houses (the AHbot's scrape). upstream: the AHbot's full-table read.
    #[must_use]
    pub fn scrape(&self) -> Vec<AuctionRow> {
        self.listings.values().map(|l| l.row.clone()).collect()
    }

    /// Apply a bid or buyout to a listing. The caller has already checked the bidder can afford
    /// `price`; this is the authoritative accept/reject + state swap. With `expected`, the bid
    /// applies only while the listing's bid state is still the one the caller validated against,
    /// and answers [`BidOutcome::Stale`] otherwise (see [`ListingBid`]); without it (the AHbot,
    /// which validates nothing) it applies to whatever stands. upstream: `AuctionEntry::UpdateBid`
    /// and the buyout branch of `HandleAuctionPlaceBid`.
    pub fn bid(
        &mut self,
        id: u32,
        bidder: u32,
        price: u32,
        expected: Option<ListingBid>,
    ) -> BidOutcome {
        let Some(listing) = self.listings.get_mut(&id) else {
            return BidOutcome::Rejected;
        };
        if bidder == listing.row.owner {
            return BidOutcome::Rejected;
        }
        if expected.is_some_and(|expected| expected != ListingBid::of(&listing.row)) {
            return BidOutcome::Stale;
        }
        // Buyout: the listing is settled and removed.
        if listing.row.buyout > 0 && price >= listing.row.buyout {
            let row = &listing.row;
            let outcome = BidOutcome::Bought {
                house: row.house,
                seller: row.owner,
                item_guid: row.item_guid,
                item_entry: row.item_entry,
                item_count: row.item_count,
                deposit: row.deposit,
                paid: row.buyout,
                prev_bidder: row.bidder,
                prev_bid: row.current_bid,
            };
            self.listings.remove(&id);
            return outcome;
        }
        // A regular bid must beat the standing bid (or meet the start bid when there is none).
        let floor = if listing.row.current_bid > 0 {
            listing.row.current_bid
        } else {
            listing.row.start_bid
        };
        if price < floor {
            return BidOutcome::Rejected;
        }
        let prev_bidder = listing.row.bidder;
        let prev_bid = listing.row.current_bid;
        listing.row.current_bid = price;
        listing.row.bidder = bidder;
        BidOutcome::Accepted {
            prev_bidder,
            prev_bid,
        }
    }

    /// Cancel a listing on its owner's request: [`RemoveResult::Refused`] if it is gone or not the
    /// requester's, [`RemoveResult::Stale`] if `expected` no longer matches its bid state (the
    /// owner's cut and the bidder's refund were priced from a bid that has since moved).
    /// upstream: `HandleAuctionRemoveItem`.
    pub fn remove(
        &mut self,
        id: u32,
        requester: u32,
        expected: Option<ListingBid>,
    ) -> RemoveResult {
        let Some(listing) = self.listings.get(&id) else {
            return RemoveResult::Refused;
        };
        if listing.row.owner != requester {
            return RemoveResult::Refused;
        }
        if expected.is_some_and(|expected| expected != ListingBid::of(&listing.row)) {
            return RemoveResult::Stale;
        }
        let outcome = RemoveOutcome {
            owner: listing.row.owner,
            item_guid: listing.row.item_guid,
            item_entry: listing.row.item_entry,
            item_count: listing.row.item_count,
            current_bid: listing.row.current_bid,
            bidder: listing.row.bidder,
        };
        self.listings.remove(&id);
        RemoveResult::Removed(outcome)
    }

    /// Remove and return every listing whose expiry has passed (the sweep). The caller decides sold
    /// (`current_bid != 0`) vs unsold from each row and sends the matching mail. upstream:
    /// `AuctionHouseObject::Update`.
    pub fn collect_expired(&mut self, now: i64) -> Vec<AuctionRow> {
        let due: Vec<u32> = self
            .listings
            .values()
            .filter(|l| l.row.expire_time <= now)
            .map(|l| l.row.id)
            .collect();
        due.into_iter()
            .filter_map(|id| self.listings.remove(&id).map(|l| l.row))
            .collect()
    }
}

/// A request to the auction-house actor. Each carries a `oneshot` reply where the caller awaits the
/// outcome.
enum AuctionReq {
    Post {
        row: Box<AuctionRow>,
    },
    Get {
        id: u32,
        reply: oneshot::Sender<Option<AuctionRow>>,
    },
    ListOwner {
        house: u8,
        owner: u32,
        reply: oneshot::Sender<Vec<AuctionRow>>,
    },
    ListBidder {
        house: u8,
        bidder: u32,
        reply: oneshot::Sender<Vec<AuctionRow>>,
    },
    Search {
        house: u8,
        reply: oneshot::Sender<Vec<SearchRow>>,
    },
    Scrape {
        reply: oneshot::Sender<Vec<AuctionRow>>,
    },
    Bid {
        id: u32,
        bidder: u32,
        price: u32,
        expected: Option<ListingBid>,
        reply: oneshot::Sender<BidOutcome>,
    },
    Remove {
        id: u32,
        requester: u32,
        expected: Option<ListingBid>,
        reply: oneshot::Sender<RemoveResult>,
    },
}

/// A cloneable handle to the global auction-house actor. Obtain it with [`handle`].
#[derive(Clone)]
pub struct AuctionHandle {
    tx: mpsc::UnboundedSender<AuctionReq>,
    /// Each pool's `AuctionHouse.dbc` rates, indexed by [`HouseType::code`], for a caller with no
    /// DBC of its own (the AHbot settling a buyout). upstream: `AuctionEntry::auctionHouseEntry`.
    rates: [Option<auction::HouseRates>; 3],
    /// `Rate.Auction.Cut`, for the same caller. upstream: `CONFIG_FLOAT_RATE_AUCTION_CUT`.
    cut_rate: f32,
    /// `AllowTwoSide.Interaction.Auction`, which makes every listing answer house 1.
    /// upstream: `CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_AUCTION`.
    two_side: bool,
}

/// The process-global handle, installed once by [`start`] at world boot (mirrors
/// [`crate::persist`]'s shard senders).
static HANDLE: OnceLock<AuctionHandle> = OnceLock::new();

/// The global auction-house handle, or `None` before [`start`] has run (tests, headless tooling).
#[must_use]
pub fn handle() -> Option<&'static AuctionHandle> {
    HANDLE.get()
}

/// Installs a handle backed by the returned sink instead of a running actor, so a unit test can
/// observe the requests a gameplay path enqueues without a database, a spawned task, or the item
/// template projection [`start`] loads.
///
/// `cargo nextest` runs each test in its own process, so the `OnceLock` this sets is private to the
/// test that set it; a second call in one process is asserted against rather than silently handing
/// back a receiver nothing will ever feed.
#[cfg(test)]
pub(crate) fn install_test_sink() -> TestAuctionSink {
    let (tx, rx) = mpsc::unbounded_channel();
    assert!(
        HANDLE
            .set(AuctionHandle {
                tx,
                rates: [None; 3],
                cut_rate: 1.0,
                two_side: false,
            })
            .is_ok(),
        "the auction handle was already installed in this process"
    );
    TestAuctionSink { rx }
}

/// The receiving end of [`install_test_sink`] — the requests a gameplay path sent the actor.
#[cfg(test)]
pub(crate) struct TestAuctionSink {
    rx: mpsc::UnboundedReceiver<AuctionReq>,
}

#[cfg(test)]
impl TestAuctionSink {
    /// The next listing posted, or `None` when nothing was. Requests of other kinds are stepped
    /// over: a caller that only sells never issues them, and a test asserting on a Post has no
    /// business failing because one appeared.
    pub(crate) fn next_post(&mut self) -> Option<AuctionRow> {
        while let Ok(req) = self.rx.try_recv() {
            if let AuctionReq::Post { row } = req {
                return Some(*row);
            }
        }
        None
    }

    /// Answers the next owner-listing request with `rows`, standing in for the actor's
    /// [`AuctionHouses::owner`] read. Silently does nothing when no such request is pending, which
    /// leaves the awaiting handler to take its own "the actor went away" empty-list path — a test
    /// that mis-sequences the two therefore fails on an empty packet rather than deadlocking.
    pub(crate) fn answer_list_owner(&mut self, rows: Vec<AuctionRow>) {
        while let Ok(req) = self.rx.try_recv() {
            if let AuctionReq::ListOwner { reply, .. } = req {
                let _ = reply.send(rows);
                return;
            }
        }
    }

    /// Plays the actor for `handler`: answers every request it sends from `houses` — the same
    /// in-memory transitions the real actor runs, without its write-behind DB rows — until the
    /// handler finishes. After each answered request `between` runs with that request's kind and
    /// the house, which is the seam where a test lets ANOTHER map's bid, buyout or cancel land in
    /// the handler's await window, exactly as the shared actor would interleave it.
    pub(crate) async fn serve<F>(
        &mut self,
        houses: &mut AuctionHouses,
        handler: F,
        mut between: impl FnMut(TestReqKind, &mut AuctionHouses),
    ) where
        F: std::future::Future<Output = ()>,
    {
        tokio::pin!(handler);
        loop {
            tokio::select! {
                biased;
                () = &mut handler => return,
                Some(req) = self.rx.recv() => {
                    let kind = answer_in_memory(houses, req);
                    between(kind, houses);
                }
            }
        }
    }
}

/// Which request a test's stand-in actor just answered.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TestReqKind {
    /// A single-listing snapshot (`get`).
    Get,
    /// A bid or buyout.
    Bid,
    /// A cancel.
    Remove,
    /// Anything else (post, lists, search, scrape).
    Other,
}

/// The in-memory half of [`handle_req`], for [`TestAuctionSink::serve`].
#[cfg(test)]
fn answer_in_memory(state: &mut AuctionHouses, msg: AuctionReq) -> TestReqKind {
    match msg {
        AuctionReq::Post { row } => {
            state.post(SearchRow::from_meta(*row, &ItemSearchMeta::default()));
            TestReqKind::Other
        }
        AuctionReq::Get { id, reply } => {
            let _ = reply.send(state.get(id));
            TestReqKind::Get
        }
        AuctionReq::ListOwner {
            house,
            owner,
            reply,
        } => {
            let _ = reply.send(state.owner(house, owner));
            TestReqKind::Other
        }
        AuctionReq::ListBidder {
            house,
            bidder,
            reply,
        } => {
            let _ = reply.send(state.bidder(house, bidder));
            TestReqKind::Other
        }
        AuctionReq::Search { house, reply } => {
            let _ = reply.send(state.search_candidates(house));
            TestReqKind::Other
        }
        AuctionReq::Scrape { reply } => {
            let _ = reply.send(state.scrape());
            TestReqKind::Other
        }
        AuctionReq::Bid {
            id,
            bidder,
            price,
            expected,
            reply,
        } => {
            let _ = reply.send(state.bid(id, bidder, price, expected));
            TestReqKind::Bid
        }
        AuctionReq::Remove {
            id,
            requester,
            expected,
            reply,
        } => {
            let _ = reply.send(state.remove(id, requester, expected));
            TestReqKind::Remove
        }
    }
}

impl AuctionHandle {
    /// The deposit and cut rates of the pool stored as `house_code`, or `None` when the DBC has
    /// no row for it.
    #[must_use]
    pub fn rates(&self, house_code: u8) -> Option<auction::HouseRates> {
        self.rates.get(usize::from(house_code)).copied().flatten()
    }

    /// The cut a listing in pool `house_code` pays on a winning `bid`: the house's
    /// `AuctionHouse.dbc` cut scaled by `Rate.Auction.Cut`; nothing for a pool the DBC lacks.
    /// upstream: `AuctionEntry::GetAuctionCut`.
    #[must_use]
    pub fn cut(&self, house_code: u8, bid: u32) -> u32 {
        self.rates(house_code)
            .map_or(0, |rates| auction::cut(rates, bid, self.cut_rate))
    }

    /// Whether `AllowTwoSide.Interaction.Auction` is in force (every listing answers house 1).
    #[must_use]
    pub fn two_side(&self) -> bool {
        self.two_side
    }

    /// Add a listing (and persist the auction row write-behind). Fire-and-forget, but the caller MUST
    /// enqueue this before telling the client the auction started: the actor is a single FIFO consumer,
    /// so the client's subsequent "My Auctions" read is processed after this Post and therefore sees
    /// the listing — the read-your-writes guarantee that fixes the "posted auction disappears until
    /// reopen" bug, without blocking the seller's tick on the actor.
    pub fn post(&self, row: AuctionRow) {
        let _ = self.tx.send(AuctionReq::Post { row: Box::new(row) });
    }

    /// A single listing by id (validation snapshot for bid/remove).
    pub async fn get(&self, id: u32) -> Option<AuctionRow> {
        self.request(|reply| AuctionReq::Get { id, reply })
            .await
            .flatten()
    }

    /// A player's own listings in a house.
    pub async fn list_owner(&self, house: u8, owner: u32) -> Vec<AuctionRow> {
        self.request(|reply| AuctionReq::ListOwner {
            house,
            owner,
            reply,
        })
        .await
        .unwrap_or_default()
    }

    /// A player's bidder listings in a house.
    pub async fn list_bidder(&self, house: u8, bidder: u32) -> Vec<AuctionRow> {
        self.request(|reply| AuctionReq::ListBidder {
            house,
            bidder,
            reply,
        })
        .await
        .unwrap_or_default()
    }

    /// Every listing in a house with its search fields (the map task filters).
    pub async fn search(&self, house: u8) -> Vec<SearchRow> {
        self.request(|reply| AuctionReq::Search { house, reply })
            .await
            .unwrap_or_default()
    }

    /// Every listing across all houses (the AHbot scrape).
    pub async fn scrape(&self) -> Vec<AuctionRow> {
        self.request(|reply| AuctionReq::Scrape { reply })
            .await
            .unwrap_or_default()
    }

    /// Apply a bid/buyout; the reply tells the caller how to settle money/item/mail. `expected` is
    /// the bid state the caller validated against ([`ListingBid`]); `None` applies unconditionally.
    pub async fn bid(
        &self,
        id: u32,
        bidder: u32,
        price: u32,
        expected: Option<ListingBid>,
    ) -> BidOutcome {
        self.request(|reply| AuctionReq::Bid {
            id,
            bidder,
            price,
            expected,
            reply,
        })
        .await
        .unwrap_or(BidOutcome::Rejected)
    }

    /// Cancel a listing on its owner's request; the reply carries the item/refund details. With
    /// `expected`, only while the listing's bid state is still that one ([`ListingBid`]).
    pub async fn remove(
        &self,
        id: u32,
        requester: u32,
        expected: Option<ListingBid>,
    ) -> RemoveResult {
        self.request(|reply| AuctionReq::Remove {
            id,
            requester,
            expected,
            reply,
        })
        .await
        .unwrap_or(RemoveResult::Refused)
    }

    async fn request<T, F>(&self, make: F) -> Option<T>
    where
        F: FnOnce(oneshot::Sender<T>) -> AuctionReq,
    {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(make(reply)).is_err() {
            return None;
        }
        rx.await.ok()
    }
}

/// Load the existing auctions from the DB and spawn the actor task, installing the global [`handle`].
/// `expiry` receives each sweep's expired rows for the world loop to mail. Idempotent: a second call
/// is a no-op.
///
/// # Errors
/// Returns [`LoadError`] if the initial load query fails.
pub async fn start(
    pool: PgPool,
    expiry: mpsc::UnboundedSender<Vec<AuctionRow>>,
    rates: [Option<auction::HouseRates>; 3],
    cut_rate: f32,
    two_side: bool,
) -> Result<(), LoadError> {
    if HANDLE.get().is_some() {
        return Ok(());
    }
    let mut state = AuctionHouses::new();
    let mut meta: HashMap<u32, ItemSearchMeta> = HashMap::new();
    for house in [HouseType::Alliance, HouseType::Horde, HouseType::Neutral] {
        for listing in auction::search(&pool, house).await? {
            meta.entry(listing.row.item_entry)
                .or_insert_with(|| listing.meta());
            state.post(listing);
        }
    }
    let (tx, rx) = mpsc::unbounded_channel();
    // If the handle was installed by a racing caller, drop ours and keep theirs.
    if HANDLE
        .set(AuctionHandle {
            tx,
            rates,
            cut_rate,
            two_side,
        })
        .is_err()
    {
        return Ok(());
    }
    tokio::spawn(run(state, meta, pool, rx, expiry));
    Ok(())
}

/// The actor loop: serialize every state transition, persist the auction row write-behind, and sweep
/// expired listings on a timer.
async fn run(
    mut state: AuctionHouses,
    mut meta: HashMap<u32, ItemSearchMeta>,
    pool: PgPool,
    mut rx: mpsc::UnboundedReceiver<AuctionReq>,
    expiry: mpsc::UnboundedSender<Vec<AuctionRow>>,
) {
    let mut sweep = tokio::time::interval(SWEEP_INTERVAL);
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = sweep.tick() => sweep_expired(&mut state, &pool, &expiry),
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                handle_req(&mut state, &mut meta, &pool, msg).await;
            }
        }
    }
}

fn sweep_expired(
    state: &mut AuctionHouses,
    pool: &PgPool,
    expiry: &mpsc::UnboundedSender<Vec<AuctionRow>>,
) {
    let expired = state.collect_expired(now_unix());
    if expired.is_empty() {
        return;
    }
    for row in &expired {
        enqueue_delete(pool, row.id);
    }
    let _ = expiry.send(expired);
}

async fn handle_req(
    state: &mut AuctionHouses,
    meta: &mut HashMap<u32, ItemSearchMeta>,
    pool: &PgPool,
    msg: AuctionReq,
) {
    match msg {
        AuctionReq::Post { row } => {
            let item = ensure_meta(meta, pool, row.item_entry).await;
            enqueue_insert(pool, &row);
            state.post(SearchRow::from_meta(*row, &item));
        }
        AuctionReq::Get { id, reply } => {
            let _ = reply.send(state.get(id));
        }
        AuctionReq::ListOwner {
            house,
            owner,
            reply,
        } => {
            let _ = reply.send(state.owner(house, owner));
        }
        AuctionReq::ListBidder {
            house,
            bidder,
            reply,
        } => {
            let _ = reply.send(state.bidder(house, bidder));
        }
        AuctionReq::Search { house, reply } => {
            let _ = reply.send(state.search_candidates(house));
        }
        AuctionReq::Scrape { reply } => {
            let _ = reply.send(state.scrape());
        }
        AuctionReq::Bid {
            id,
            bidder,
            price,
            expected,
            reply,
        } => {
            let outcome = state.bid(id, bidder, price, expected);
            match &outcome {
                BidOutcome::Accepted { .. } => enqueue_update_bid(pool, id, price, bidder),
                BidOutcome::Bought { .. } => enqueue_delete(pool, id),
                BidOutcome::Rejected | BidOutcome::Stale => {}
            }
            let _ = reply.send(outcome);
        }
        AuctionReq::Remove {
            id,
            requester,
            expected,
            reply,
        } => {
            let outcome = state.remove(id, requester, expected);
            if matches!(outcome, RemoveResult::Removed(_)) {
                enqueue_delete(pool, id);
            }
            let _ = reply.send(outcome);
        }
    }
}

/// The cached item-template projection for `entry`, fetching and caching it on first use. A missing
/// template yields a neutral default (the listing is still browsable, just never matches "usable").
async fn ensure_meta(
    meta: &mut HashMap<u32, ItemSearchMeta>,
    pool: &PgPool,
    entry: u32,
) -> ItemSearchMeta {
    if let Some(found) = meta.get(&entry) {
        return found.clone();
    }
    let fetched = auction::item_search_meta(pool, entry)
        .await
        .unwrap_or_default()
        .unwrap_or_default();
    meta.insert(entry, fetched.clone());
    fetched
}

fn enqueue_insert(pool: &PgPool, row: &AuctionRow) {
    let pool = pool.clone();
    let listing = NewAuction {
        house: HouseType::from_code(row.house),
        house_id: row.house_id,
        item_guid: row.item_guid,
        item_entry: row.item_entry,
        item_count: row.item_count,
        owner: row.owner,
        start_bid: row.start_bid,
        buyout: row.buyout,
        deposit: row.deposit,
        expire_time: row.expire_time,
    };
    let id = row.id;
    crate::persist::submit(u64::from(id), async move {
        if let Err(err) = auction::insert(&pool, id, &listing).await {
            tracing::error!(?err, id, "could not persist auction listing");
        }
    });
}

fn enqueue_update_bid(pool: &PgPool, id: u32, bid: u32, bidder: u32) {
    let pool = pool.clone();
    crate::persist::submit(u64::from(id), async move {
        if let Err(err) = auction::update_bid(&pool, id, bid, bidder).await {
            tracing::error!(?err, id, "could not persist auction bid");
        }
    });
}

fn enqueue_delete(pool: &PgPool, id: u32) {
    let pool = pool.clone();
    crate::persist::submit(u64::from(id), async move {
        if let Err(err) = auction::delete(&pool, id).await {
            tracing::error!(?err, id, "could not delete auction listing");
        }
    });
}

/// Wall-clock unix seconds.
fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auction::{ItemUsability, SearchRow};

    /// The AHbot's buyout settles with the same cut a player's sale pays: the house's DBC cut
    /// scaled by `Rate.Auction.Cut`.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `AuctionEntry::GetAuctionCut`
    /// (`* sWorld.getConfig(CONFIG_FLOAT_RATE_AUCTION_CUT)`).
    #[test]
    fn the_handle_cut_applies_the_cut_rate() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let rates = Some(auction::HouseRates {
            deposit_percent: 5,
            cut_percent: 15,
        });
        let handle = AuctionHandle {
            tx,
            rates: [rates, rates, rates],
            cut_rate: 2.0,
            two_side: false,
        };
        assert_eq!(handle.cut(HouseType::Neutral.code(), 1_000), 300);
    }

    fn listing(
        id: u32,
        house: u8,
        owner: u32,
        start_bid: u32,
        buyout: u32,
        expire: i64,
    ) -> SearchRow {
        SearchRow {
            row: AuctionRow {
                id,
                house,
                house_id: 0,
                item_guid: 1000 + id,
                item_entry: 4604,
                item_count: 1,
                owner,
                start_bid,
                current_bid: 0,
                buyout,
                bidder: 0,
                deposit: 5,
                expire_time: expire,
                item_perm_enchant: 0,
                item_random_prop: 0,
                item_spell_charges: None,
            },
            name: crate::locales::LocaleText::new("Spongy Morel".to_owned()),
            quality: 1,
            required_level: 0,
            item_class: 0,
            item_subclass: 0,
            inventory_type: 0,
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

    #[test]
    fn a_posted_listing_is_immediately_visible_to_its_owner() {
        // Arrange
        let mut houses = AuctionHouses::new();
        // Act
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        // Assert
        let owned = houses.owner(1, 4962);
        assert_eq!(owned.len(), 1);
        assert_eq!(owned.first().map(|r| r.id), Some(1));
    }

    #[test]
    fn a_listing_is_only_visible_in_its_own_house() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        assert!(houses.owner(0, 4962).is_empty());
        assert_eq!(houses.owner(1, 4962).len(), 1);
    }

    #[test]
    fn a_higher_bid_is_accepted_and_reports_the_outbid_player() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        // First bid meets the start bid; second outbids it.
        assert_eq!(
            houses.bid(1, 7, 100, None),
            BidOutcome::Accepted {
                prev_bidder: 0,
                prev_bid: 0
            }
        );
        assert_eq!(
            houses.bid(1, 8, 150, None),
            BidOutcome::Accepted {
                prev_bidder: 7,
                prev_bid: 100
            }
        );
    }

    /// Outbidding a player (by bid or buyout) names them for the refund; a first bid, a bidder
    /// raising their own bid, and a refused bid name nobody.
    #[test]
    fn a_displaced_high_bidder_is_named_for_the_refund() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 500, 9999));
        assert_eq!(houses.bid(1, 7, 100, None).displaced(7), None, "first bid");
        assert_eq!(houses.bid(1, 7, 120, None).displaced(7), None, "own raise");
        assert_eq!(
            houses.bid(1, 8, 150, None).displaced(8),
            Some((7, 120)),
            "a player outbid by another"
        );
        assert_eq!(
            houses.bid(1, 9, 500, None).displaced(9),
            Some((8, 150)),
            "a buyout displaces the standing bid too"
        );
        assert_eq!(BidOutcome::Rejected.displaced(9), None);
    }

    #[test]
    fn a_bid_below_the_standing_bid_is_rejected() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        assert_eq!(houses.bid(1, 7, 50, None), BidOutcome::Rejected);
    }

    #[test]
    fn the_owner_cannot_bid_on_their_own_listing() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        assert_eq!(houses.bid(1, 4962, 200, None), BidOutcome::Rejected);
    }

    #[test]
    fn meeting_the_buyout_settles_and_removes_the_listing() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 500, 9999));
        let outcome = houses.bid(1, 9, 500, None);
        assert_eq!(
            outcome,
            BidOutcome::Bought {
                house: 1,
                seller: 4962,
                item_guid: 1001,
                item_entry: 4604,
                item_count: 1,
                deposit: 5,
                paid: 500,
                prev_bidder: 0,
                prev_bid: 0,
            }
        );
        assert!(houses.owner(1, 4962).is_empty());
    }

    /// A buyout displaces the standing bid like any bid does, and says whose — the caller owes
    /// that bidder a refund. upstream: the buyout runs through `AuctionEntry::UpdateBid`, whose
    /// `SendAuctionOutbiddedMail` refunds the old bidder.
    #[test]
    fn a_buyout_reports_the_bid_it_displaced() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 500, 9999));
        houses.bid(1, 7, 200, None);
        assert!(matches!(
            houses.bid(1, 9, 500, None),
            BidOutcome::Bought {
                prev_bidder: 7,
                prev_bid: 200,
                ..
            }
        ));
    }

    /// A bid or cancel validated against a bid state that has since moved changes nothing and
    /// says so; validated against the current one, it applies.
    #[test]
    fn a_stale_bid_or_cancel_changes_nothing() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        let unbid = ListingBid {
            current_bid: 0,
            bidder: 0,
        };
        houses.bid(1, 7, 150, Some(unbid));
        assert_eq!(houses.bid(1, 8, 160, Some(unbid)), BidOutcome::Stale);
        assert_eq!(houses.remove(1, 4962, Some(unbid)), RemoveResult::Stale);
        assert_eq!(houses.get(1).map(|row| row.bidder), Some(7));
        let current = ListingBid {
            current_bid: 150,
            bidder: 7,
        };
        assert!(matches!(
            houses.remove(1, 4962, Some(current)),
            RemoveResult::Removed(_)
        ));
    }

    #[test]
    fn only_the_owner_can_remove_a_listing() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 9999));
        assert_eq!(houses.remove(1, 999, None), RemoveResult::Refused);
        assert!(matches!(
            houses.remove(1, 4962, None),
            RemoveResult::Removed(_)
        ));
        assert!(houses.owner(1, 4962).is_empty());
    }

    #[test]
    fn collect_expired_drains_only_past_due_listings() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 1, 4962, 100, 0, 1000));
        houses.post(listing(2, 1, 4962, 100, 0, 5000));
        let expired = houses.collect_expired(2000);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired.first().map(|r| r.id), Some(1));
        assert_eq!(houses.len(), 1);
    }

    #[test]
    fn scrape_returns_every_house() {
        let mut houses = AuctionHouses::new();
        houses.post(listing(1, 0, 1, 100, 0, 9999));
        houses.post(listing(2, 1, 2, 100, 0, 9999));
        houses.post(listing(3, 2, 3, 100, 0, 9999));
        assert_eq!(houses.scrape().len(), 3);
    }
}
