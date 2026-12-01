# ADR 0012 — In-memory authoritative auction house

- Status: accepted
- Date: 2026-06-27

## Context

Auctions were stored only in `vanilla.auction` and every read (`auction_list_owner`,
`auction_list_bidder`, `auction_list_items`) queried Postgres directly, while the *write* for a
player sale was deferred through the write-behind queue (`persist::submit`). The two were not
ordered relative to each other, so the client's automatic "My Auctions" refresh immediately after a
post could run before the insert committed — the freshly posted auction appeared to vanish until the
auction window was closed and reopened (a fresh query, by then the write had landed).

The same DB-as-source-of-truth model also meant the AHbot scrape and the expiry sweep read straight
from the table, so any in-memory cache that served reads would have to be updated by *every* writer
or it would go stale. Auctions are global (house-partitioned: Alliance/Horde/Neutral), not owned by
any map instance, yet writes originate from three different threads: the per-map tasks (sell / bid /
remove), the single world-loop task (the 60 s expiry sweep), and the random-bot manager thread (the
AHbot). Upstream CMaNGOS keeps one authoritative `AuctionHouseObject` in memory and treats the DB as
write-behind persistence; reads hit memory and are therefore always self-consistent.

## Decision

Introduce a single **auction-house actor** (`auction_house.rs`) that owns the authoritative
in-memory listing set, reached by every thread over a command channel — the ADR 0001 actor idiom the
map registry already uses, not a shared lock. The DB becomes pure write-behind persistence loaded
into the actor at startup.

- **Pure state, separated from IO.** `AuctionHouses` holds three house pools of in-memory listings
  (each a `SearchRow`, i.e. the listing plus the item-template fields the search filter needs) and
  exposes synchronous, unit-testable transitions (`post`/`bid`/`remove`/`collect_expired`) and reads
  (`owner`/`bidder`/`search_candidates`/`scrape`). The actor task wraps it, performs the transition,
  then enqueues the matching DB write via `persist::submit` (keyed by auction id, preserving order).

- **The actor owns listing *state* only; side-effects stay with their current owners.** Money, item
  movement, and mail are still applied by the thread that owns the affected player (the map task) or
  by the world loop (offline mail), driven by the outcome the actor returns:
  `BidOutcome::{Accepted{prev_bidder,prev_bid} | Bought{seller,item_guid,item_entry,item_count} |
  Rejected}`, `RemoveOutcome`, and `ExpiryOutcome`. The actor never charges money or sends mail.

- **Read-your-writes.** A sell adds the listing to the actor (and so to every reader) before the
  client is told the auction started, so the client's refresh always sees it.

- **Distribution.** A process-global `OnceLock<AuctionHandle>` (mirroring `persist::SHARD_SENDERS`).
  Map tasks `.await` the handle's request methods; the non-async AHbot thread drives them through
  `rt_bridge::block_anywhere`.

## Consequences

- The reported "posted auction disappears until reopen" bug is fixed structurally: there is one
  authoritative copy and reads can never observe a half-applied write.
- Browsing no longer hits the DB per request; the `auction.rs` query functions become the actor's
  startup loader and write-behind backend.
- The expiry sweep moves into the actor's own timer; it emits outcomes the world loop drains to send
  the existing winner/expiry mail. Bid and remove follow the same command→outcome→effect flow.
- Cost: a request/reply protocol and the discipline that side-effects are applied from the actor's
  returned outcome rather than inline. This is the deliberate price of keeping player/money mutation
  on the task that owns the player while listing identity lives in one place. A lock-guarded shared
  struct was considered (simpler, and permitted for genuine multi-writer state) but rejected to stay
  with the codebase's channel-addressed-actor grain (ADR 0001).
- Durability is unchanged from the player-sell path that already shipped: writes are write-behind and
  a crash can lose the most recent unflushed write; `persist::flush()` drains at shutdown.
