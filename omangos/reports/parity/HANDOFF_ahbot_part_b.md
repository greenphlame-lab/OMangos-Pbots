# Hand-off — AHbot Part B: the standalone server-side AuctionHouseBot

Paste this into a FRESH `claude` session in the repo root. First instruction to the new agent:
**read this file end-to-end, then implement Part B v1.**

## Mission

Port the **standalone server-side AuctionHouseBot ("AHbot")** into OMaNGOS — a server-side economy
simulator that **populates the auction house and bids on player auctions independently of whether any
playerbots are logged in**. Implement **v1 first** (scope below); v2 is a follow-up. The approved design
is `~/.claude/plans/is-the-ahbot-ported-vivid-lamport.md` — read it.

Repo: `/home/cg/Code/forgejo/cg/mangos-rs`, branch `main`. The user commits to main concurrently —
`git rev-parse HEAD` before integrating; never touch their worktrees.

## Background (what's already done — do NOT redo)

"Is the AHbot ported and working?" was answered: the per-bot AH model exists (price mirror + guild-share
buy), and **Part A** (commit `19a99fdb`, on main) just wired up per-bot AH posting/bidding
(`strategies/economy.rs` + an `AUCTION` flag + config). **Part B is the OTHER half** the user wants: the
standalone server-side bot that keeps the AH alive with no players/bots online. The two are complementary.
See the memory `ahbot-port` (and `playerbots-cpp-oracle-location`, `playerbot-parity-coverage-2026-06-26`).

## Oracle (the C++ to port)

`/home/cg/Code/github/theCarlG/playerbots/ahbot/` — `AhBot.cpp/.h` (the `ForceUpdate` loop, `Answer`=buy,
`AddAuctions`=sell, `GetBuyPrice`/`GetSellPrice`/`GetMarketPrice`, `GetAvailableMoney`,
`GetRandomBidder`), `Category.cpp/.h`, `ItemBag.cpp/.h` (the available-items filter), `PricingStrategy.cpp/.h`,
`AhBotConfig.cpp/.h`. SQL: `theCarlG/playerbots/sql/characters/ai_playerbot_ahbot.sql`
(`ahbot_history`/`ahbot_category`/`ahbot_price` — these are v2). The behaviour: a ~15-min loop iterates the
3 AH factions × item categories; per category it posts new auctions up to a per-category max
(`MaxAuctionCount.<category>`) and bids/buyouts matching player auctions within constraints. Uses random-bot
account GUIDs (or one configured GUID) as the auction owner/bidder. Runs server-side, no bots online.

## Where it lives + how to wire it (verified)

- **Home:** new module `crates/playerbot/src/random_mgr/ahbot/{mod,categories,pricing,sell,buy}.rs`,
  driven by the EXISTING server-side manager loop `crates/playerbot/src/random_mgr/update_loop.rs::tick`
  (the `RefreshAh` price-mirror call is at ~`:232`). Add a `super::ahbot::tick(state, world, cfg,
  now_epoch_s)` call right after it. Self-throttle on a new `state.timers.ahbot_check` field (~15 min),
  exactly like `ah_mirror.rs::refresh_ah_mirror` seeds-then-fires. This loop runs whether or not bots are
  online (it is the random-bot manager thread).
- **Reuse — pricing needs NO new seam:** `crates/playerbot/src/item_usage.rs`
  (`get_bot_sell_price`, `price_item_for_ah`, base/vendor value) and `crates/playerbot/src/itempool/`
  (`prototype`, `item_rarity`, item enumeration) run IN this crate — so the C++ `PricingStrategy` maps to
  in-process Rust. world-core auction primitives to reuse: `crates/world-core/src/auction.rs`
  `insert` / `update_bid` / `NewAuction`; `entities::make_new_item` + `insert_new_item` to mint a
  system-owned item; `db::auction_ids::allocate` + `db::item_ids::allocate`; the player `auction_sell`
  path in `world.rs` (~`:75586`) as the structural model for a post.
- **New `RandomMgrWorld` seam methods** (declare on the trait in `crates/playerbot-world/src/random_mgr_world.rs`
  with a default no-op + a `MockRandomMgrWorld` impl; real impl in `crates/playerbot-host/src/random_mgr_world.rs`):
  - `ahbot_owner_guids() -> Vec<...>` — the owner/bidder pool (`LoadRandomBots`).
  - `query_auction_listings() -> Vec<AhListingRow>` where `AhListingRow { id, house, item_entry,
    item_count, owner, start_bid, current_bid, buyout, bidder }` — the BUY phase needs the auction id +
    bids that the existing `query_ah_rows()` (used by the price mirror) does NOT carry.
  - `query_unlimited_vendor_items() -> HashSet<u32>` — `npc_vendor WHERE maxcount = 0` exclusion set.
  - `dispatch_ahbot_post(AhbotPost)` — mint `item_instance` + `auction::insert` owned by the ahbot guid.
  - `dispatch_ahbot_bid(AhbotBid)` — `update_bid` (or buyout→resolve the sale) as the ahbot bidder.
  Item-pool enumeration stays in-crate via `itempool`; only the vendor-unlimited set + the listings cross
  the seam.

## v1 SCOPE (do this)

- **Categories** (`categories.rs`): the C++ `CategoryList` as a Rust enum keyed `(category, quality)`.
  v1 = class-level buckets: Equip, Consumable, Trade/Reagent, Recipe, Quest, Container, Quiver, Projectile,
  DevicesAndParts. (Per-profession TradeSkill subcategories are v2.) Each with a `contains(&BotItemPrototype)`.
- **Available-items filter** (from `ItemBag.cpp`): drop BoP/quest-bind, over-level (`max_item_level`/
  `max_required_level`), `Duration > 0`, area-bound, the ignore list, qa/test/deprecated-named items, and
  vendor-unlimited items.
- **Pricing** (`pricing.rs`): reuse `get_bot_sell_price`/base value for the sell side; port the pure
  `PricingStrategy` default-buy/level/rarity/quality multipliers + `RoundPrice` bucketing for the bid ceiling.
  v1: dynamic demand multipliers = 1.0 (no history); available-money = a flat config value.
- **Sell** (`sell.rs` = `AddAuctions`): post new auctions up to the per-category max count, randomized
  stack/price, owned by an ahbot guid; counts measured from the live `query_auction_listings` scrape.
- **Buy** (`buy.rs` = `Answer`): scan player listings, bid/buyout cheap in-category non-ahbot listings within
  the price ceiling (buyout if affordable+worthwhile else bid).
- **DB:** ONE new migration `crates/db/migrations/characters/0069_ai_playerbot_ahbot.sql` (check the actual
  next free number first!) creating a dedicated `ahbot` system character with a stable guid so
  `auction.owner_guid` FKs resolve. NO history/price/category tables in v1.
- **Config:** new `ahbot` section in `crates/playerbot/src/config/{typed.rs,toml.rs}`: `enabled`,
  `update_interval_s`, `max_item_level`, `max_required_level`, `default_min_price`, `price_multiplier`,
  `price_quality_multiplier`, `always_available_money`, per-category `max_auction_count`/`max_item_count`,
  `ignore_item_ids`. Snapshot into the `TickConfig` the loop receives.

## v2 (DEFER — note in the plan, do not build now)

`ai_playerbot_ahbot_{history,price,category}` migrations → history-derived available money, dynamic
supply/demand multipliers, buy/sell-interval throttles, negotiation mail (`CheckSendMail`), full
per-profession TradeSkill subcategories, and `/ahbot {update,stats,expire,<item>}` admin commands.

## GOTCHAS (learned in Part A)

- **`docs/config/world.example.toml` is GENERATED** — after any config-struct change run
  `cargo run -p docgen` to regenerate it (and `docs/gm-commands.md`). A `docgen::up_to_date` test fails
  otherwise. NEVER hand-edit the generated file.
- A config struct with >3 `bool`s needs `#[allow(clippy::struct_excessive_bools)]` (house style).
- world-core denies `clippy::indexing_slicing` + `cast_precision_loss` — use scoped `#![allow(...)]` with a
  justification (precedent: `transports.rs`/`trade.rs`) or `.get()`/`f32::from`.
- After any `query!` change run `cargo sqlx prepare --workspace` with a NON-search-path `DATABASE_URL`
  (else it deletes ~22 feature-gated caches — `git checkout -- .sqlx/` to restore) and commit `.sqlx/`.
- Never edit an applied migration; add a NEW numbered one. DB is up at `postgres://mangos:mangos@127.0.0.1:5432/mangos`
  (schema `vanilla` for world content; characters DB for `character`/`auction`/`item_instance`).
- Mirror the existing `random_mgr/*` style (bg_lfg/ah_mirror) for the seam + mock + tick patterns.

## Gate (every commit — tree green)

`cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo check --workspace`, `cargo nextest run --workspace`, `cargo test --workspace --doc`, `typos`,
`ast-grep scan`. `clippy.toml` bans `.unwrap()`/`println!`/`eprintln!` (use `.expect()`/`tracing`).

## Verification

- Unit tests vs `MockRandomMgrWorld`: cadence seed-then-fire; sell respects per-category + per-item caps;
  deterministic pricing; buy selects only cheap non-ahbot in-category listings and picks buyout-vs-bid
  correctly; vendor-unlimited exclusion; the available-items filter drops the right items.
- Live: run the world server, then `psql … -c "SELECT house, count(*) FROM vanilla.auction WHERE owner_guid
  = <ahbot guid> GROUP BY house;"` — the count climbs toward the caps **with no bots online**.

## On landing Part B
Update the Do-NOT-port records that Part B reverses: `docs/porting/MAPPING.md:141`,
`docs/porting/PLAYERBOTS.md:431`, and a note in `docs/porting/UPSTREAM_SYNC.md`. Then update the `ahbot-port`
memory. Engineering standards: principal-level idiomatic Rust, no stubs/`todo!()`, small reviewable commits,
design-before-code for anything non-obvious. See `~/.claude/CLAUDE.md` + `AGENTS.md`.

## Load these memories first
`ahbot-port`, `playerbots-cpp-oracle-location`, `playerbot-parity-coverage-2026-06-26`,
`postgres-dev-connection`, `never-edit-applied-sqlx-migrations`, `sqlx-compile-time-queries`,
`playerbots-port-location-and-design`, `full-port-no-deferrals-nothing-niche`.
