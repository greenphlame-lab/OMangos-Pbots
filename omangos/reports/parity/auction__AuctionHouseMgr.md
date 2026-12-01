---
area: auction house
slice: AuctionHouseMgr.cpp + AuctionHouseHandler.cpp (deposit/cut/outbid, AddAuction, UpdateBid, AuctionBidWinning, Send*Mail, Update/expiry, sell/bid/remove/list, BuildAuctionInfo)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY
checked: 2026-06-14
verdict: PARITY — 0 findings (0 crit / 0 maj / 0 min)
---
(Report reconstructed by the orchestrator from the verifier's inline findings — the subagent hit a
"do not write .md" sandbox override and returned its findings to the parent instead.)

# Summary
The implemented auction surface is faithful to CMaNGOS Classic. Every money formula (deposit, cut,
out-bid, sale proceeds), the incremental-bid/buyout rules, the raise-your-own-bid difference charge,
the previous-bidder refund, the cancel cut, and the sold/expired sweep all match the C++ behaviour.
All hardcoded constants (15% deposit, 5% cut, 5%/1c out-bid, MIN_AUCTION_TIME=2h, page size 50,
MailAuctionAnswers 0-5, durations 2h/8h/24h) were checked value-for-value against upstream and are
the real vanilla faction-house / default values. The `AuctionListItem` wire layout is delegated to
wow_world_messages and its field order matches `BuildAuctionInfo` byte-for-byte. No findings.

# Findings
None.

# Acknowledged divergences (KNOWN, confirmed correct)
- Rates hardcoded to vanilla faction-house values (`DEPOSIT_PERCENT=15`, `CUT_PERCENT=5`, out-bid
  `(bid/100)*5 min 1`). Verified vs `AuctionHouseMgr.cpp:741` + faction-house DBC values. The config
  rates they replace (RATE_AUCTION_DEPOSIT/CUT/TIME=1.0, AUCTION_DEPOSIT_MIN=0) are all at their
  World.cpp:454-457 defaults, so omitting the `min_deposit` floor + RATE multipliers is identical at
  stock config.
- Deposit float-vs-integer: C++ `float(price*count*blocks)*15/100.0f` truncated to uint32; Rust does
  the same in u64 integer. Bit-identical for all realistic magnitudes (product < 2^24).
- Wire (delegated vanilla `AuctionListItem`): id, item, enchantment, random_property, suffix_factor,
  count, charges, owner Guid, start_bid, minimum_bid(=outbid or 0), buyout, time_left(ms u32),
  bidder Guid, highest_bid — matches `BuildAuctionInfo` (AuctionHouseMgr.cpp:700-731) exactly,
  including `minimum_bid = bid ? GetAuctionOutBid() : 0` and `time_left = secs_left * IN_MILLISECONDS`.
- Bid logic verified line-for-line vs `HandleAuctionPlaceBid` + `UpdateBid` (own-auction reject,
  HIGHER_BID, increment check, money gate on unclamped price, start_bid gate, buyout clamp inside
  the bid, same-bidder pays the difference else full charge + outbid refund mail, buyout→resolve).
- Sale/expiry math: proceeds = `bid + deposit - cut` matches `SendAuctionSuccessfulMail`. Expired+bid
  → SUCCESSFUL(owner)+WON(bidder); expired-no-bid → EXPIRED(owner, item only). Matches Update/
  AuctionBidWinning.
- Cancel (`auction_remove` vs `HandleAuctionRemoveItem`): owner-only, bid → pay cut + CANCELLED_TO_
  BIDDER refund mail, item back via CANCELED, affordability gate on the cut.

# Deferred (tracked — in KNOWN)
- Neutral goblin (cross-faction) house (pool keyed off player faction).
- Quality/category/usable search filters (`BuildListAuctionItems` predicates); Rust applies only name
  substring + level range.
- Bidder/owner/removed UI notification packets (mails + SMSG_RECEIVED_MAIL carry the real transfer).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md table row "Mail / auction / trade ... not started" is STALE — the per-entry
  "Phase 2: auction house (2026-06-14)" note (~line 660) is the truth; the code is implemented.
- Provenance tags spot-checked correct (GetAuctionDeposit/Cut/OutBid, BuildAuctionInfo, UpdateBid,
  AuctionBidWinning; MIN_AUCTION_TIME/page-size/MailAuctionAnswers constants).

# Coverage
- 19 C++ symbols in slice; 16 mapped, 3 partially deferred (BuildListAuctionItems filters, the
  *Notification senders, neutral-house GetAuctionHouseEntry).
- Tests: `cargo test -p world-core --lib auction::` → 4 passed.
- Suggestion: a golden byte test for `AuctionListItem` would harden the wire delegation.
