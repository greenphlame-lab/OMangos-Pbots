# Hand-off — AHbot Part B tail: the last three faithful refinements

Paste this into a FRESH `claude` session in the repo root. First instruction:
**read this file end-to-end, then land the three remaining AHbot refinements (fleet-parallel).**

## Context — what already shipped

The standalone server-side **AuctionHouseBot ("AHbot")** is ported and **committed on `main`**
(`63d37e94` feature + `51a575d8` docs). It populates the auction house and bids on player listings with
no bots online, driven by the random-bot manager tick, self-throttled (~15 min), **default-off**
(`[playerbots.ahbot] enabled = false`). The full history-backed economy is done: faithful
`PricingStrategy` (market memory + dynamic supply/demand multipliers), `ai_playerbot_ahbot_{history,
price,category}` tables behind an `AhbotStore`, buy/sell-time throttles, answer-count cap, immediate
buyout settlement, negotiation mail, quest-item pricing. Gate was green (2754 nextest).

Repo `/home/cg/Code/forgejo/cg/mangos-rs`, branch `main`. The user commits to main concurrently —
`git rev-parse HEAD` before integrating; never touch their worktrees. C++ oracle:
`/home/cg/Code/github/theCarlG/playerbots/ahbot/`. Load memory `ahbot-port` first (+ `postgres-dev-connection`,
`never-edit-applied-sqlx-migrations`, `sqlx-compile-time-queries`, `faithful-means-functional-not-literal`).

## Where the AHbot lives (read these first)

- `crates/playerbot/src/random_mgr/ahbot.rs` — orchestrator (`run`/`tick`, `build_available_bag`,
  `refresh_category_multipliers`, `passes_filter`, `AhbotItem`/`AvailableBag`/`EnrichedListing`,
  `SYSTEM_CHARACTER_GUID = 50_000_000`).
- `ahbot/categories.rs` — the `Category` **enum** (`Equip, Consumable, Trade, Recipe, Quest, Container,
  Quiver, Projectile, DevicesAndParts`), `Cell{category,quality}`, `contains`/`name`/
  `default_max_item_count`/`stack_count`/`display_name`/`demand_key`/`cells_for`/`primary_category`.
- `ahbot/pricing.rs`, `ahbot/sell.rs` (AddAuctions), `ahbot/buy.rs` (Answer), `ahbot/mail.rs`
  (CheckSendMail), `ahbot/config.rs` (`AhbotTickConfig`).
- `crates/playerbot-world/src/ahbot_store.rs` — `AhbotStore` trait + `MockAhbotStore` + `won` consts.
- `crates/playerbot-host/src/ahbot_store.rs` — `NativeAhbotStore` (SQL).
- `crates/playerbot-host/src/random_mgr_world.rs` — the seam impls (`ahbot_*`, `dispatch_ahbot_*`).
- `crates/world-core/src/auction.rs` — `insert_system_post`, `resolve_buyout`, `send_negotiation_mail`.
- itempool: `crates/playerbot/src/itempool/host.rs` (`is_item_used_by_skill`, `prototype`,
  `for_each_prototype_with_rarity`) + `itempool/manager.rs`.

## The three refinements to land (fleet: ~3 parallel units + a synthesis/gate pass)

File-ownership is mostly disjoint, so a fleet can run these in parallel. The ONLY shared file is
`categories.rs` (unit 1 owns it; units 2 & 3 don't touch it). Coordinate the final gate + commit.

### Unit 1 — per-profession `TradeSkill` + consumable subcategories (the big one; owns `categories.rs`)

Today the categories are class-level. Upstream `CategoryList` (in `ahbot/ItemBag.cpp` ctor) registers
**subcategories**, NOT the broad `Trade`/`Consumable`. Replace the enum with a **data-driven registry**
(a `Vec`/slice of category definitions), because `TradeSkill` is parameterized by skill. Registration
order + predicates:

- `Equip, Quiver, Container, Projectile, Recipe` — unchanged (class-level).
- **Consumable subcategories** (`ahbot/ConsumableCategory.h`, all = `Consumable::Contains` + a subclass
  test): `consumables.alchemy` (POTION|ELIXIR|FLASK), `consumables.scroll` (SCROLL|ITEM_ENHANCEMENT),
  `consumables.food` (FOOD **|CONSUMABLE generic** — vanilla/`MANGOSBOT_ZERO`), `consumables.bandage`
  (BANDAGE), `consumables.enchant` (CONSUMABLE_OTHER). **Verify the exact vanilla consumable subclass
  numbers** (`crates/wire/src/item_class.rs` has the subclass enums; `SharedDefines.h`
  `ITEM_SUBCLASS_CONSUMABLE_*` in the oracle).
- `Reagent` (class REAGENT), `Quest`, `DevicesAndParts` — unchanged.
- **`TradeSkill(skill, reagent)`** (`ahbot/TradeCategory.{h,cpp}`): reagent variants for 12 skills
  [TAILORING, LEATHERWORKING, ENGINEERING, BLACKSMITHING, ALCHEMY, ENCHANTING, FISHING, FIRST_AID,
  COOKING, MINING, HERBALISM, SKINNING], then craft variants (`reagent=false`) for 9 [the same minus
  MINING/HERBALISM/SKINNING]. Names: `GetName` = `"trade.<skill>"` + (`reagent ? "" : ".craft"`).
  - **reagent variant** `Contains` = `Trade::Contains(proto) && item is a reagent of a spell of that
    skill` → already available: `itempool::host::is_item_used_by_skill(item_id, skill_id)`.
  - **craft variant** `Contains` = `Trade::Contains(proto) && item is CREATED by a spell of that skill`.
    NEEDS NEW DATA: add `ItemWorld::query_craft_item_skills() -> Vec<(skill_id, item_id)>` joining
    `vanilla.skill_line_ability` (skillid→spellid) to `vanilla.spell_template` where an effect is
    `SPELL_EFFECT_CREATE_ITEM` (effect 24 → its `effectitemtype`), in `crates/playerbot-host/src/item_world.rs`
    + a mock + an `ItemPoolManager`/host accessor `item_crafted_by_skill(item, skill) -> bool`. (The C++
    also walks trainer spells + recipe item subclasses; the `skill_line_ability × create-item` join is the
    faithful core — extend with trainer/recipe if cheap.)
- **Caps/keys**: `default_max_item_count` per category (`defaultMaxType`: trade/quest/projectile=5,
  consumable=10, rest=1). Supply key = `display_name()` = `"<name>.<qualityword>"`; demand key/history =
  `GetName()` (base name, no quality). The cap-fallback chain (`MaxAuctionCount.<display>` →
  `<getname>` → `<typename>` → 5) maps to the single `cfg.max_auction_count` today — fine.
- **Coverage caveat (faithful + must log):** with subcategories, trade goods/consumables matching no
  registered subcategory are no longer auctioned (upstream behaves the same). Confirm Reagent +
  DevicesAndParts + the TradeSkill set + consumable subcats cover the intended items; `log()`/comment
  the deliberate non-coverage so it doesn't read as a bug.
- Touch points: `categories.rs` (registry), `ahbot.rs` (`build_available_bag`/`categorize_listing`/
  `refresh_category_multipliers` iterate `ALL` cells — make them iterate the registry), `sell.rs`/`buy.rs`
  use `cell.category.*` (keep those methods on whatever the registry entry is). Unit tests for each new
  predicate. `is_item_used_by_skill`/`item_crafted_by_skill` need the itempool installed, so gate those
  in tests behind a mock or test the pure subclass predicates directly.

### Unit 2 — random-property roll on posted items (owns `world-core/src/auction.rs` + entities)

`auction::insert_system_post` writes `randomprop_id = 0`. Upstream `AddAuction` rolls
`Item::GenerateItemRandomPropertyId(proto)`. Roll the "of the …" suffix from the item's
`random_property_group`. The existing roller is `LootStore::roll_random_property(group)`
(`crates/world-core/src/loot.rs:441`), but `LootStore` is per-`MapState` and the AHbot runs off-map.
Options to investigate: (a) the random-property data is static (`ItemRandomProperties.dbc`) — expose a
process-wide roller or a pool helper; (b) have `insert_system_post` look up `item_template.RandomProperty`
+ roll. Whichever, thread a `rand` roll through and write the rolled id into the `item_instance` insert.
Item template entry → `random_property_group` lookup: `vanilla.item_template.randomproperty`. Keep the
`#[allow]`/`// SAFETY`/provenance conventions. Add a test if a roller seam is introduced.

### Unit 3 — `/ahbot {stats,update,expire,<item>}` admin commands (owns `random_mgr/commands.rs` + admin plane)

Upstream `AhBot::HandleCommand`: `stats` (auction counts per house), `update` (force a pass now),
`expire` (mark all AHbot-owned auctions expired + clear `ahbot_category` + shift history back a day),
`<itemId>` (print computed sell/buy/market price for an item). Home: `crates/playerbot/src/random_mgr/
commands.rs` (`ConsoleCommand`/`BotCommand`/`parse`/`run_console_command`) for the verbs, invoked via the
gRPC admin control plane (see memory `grpc-admin-control-plane`; `RunGmCommand`). `expire` needs a new
`AhbotStore`/world method to mark owner=`SYSTEM_CHARACTER_GUID` auctions expired (set `expire_time = now`
so the existing sweep resolves them) + `clear`/shift history; `update` forces `ahbot::run` (or resets
`state.timers.ahbot_check = 0`); `stats`/`<item>` are read-only (reuse `query_auction_listings` +
`pricing`). Add tests for the parser + the read paths.

## GOTCHAS (all hit during Part B — heed them)

- **sqlx**: new `query!` macros need the live DB (`postgres://mangos:mangos@127.0.0.1:5432/mangos`).
  `cargo sqlx prepare --workspace` **deletes ~22 feature-gated caches** — after running it,
  `git checkout -- .sqlx/` to restore the deletions and keep ONLY the new `??` files, then commit `.sqlx/`.
- **Migrations** (if any new table/column): add a NEW numbered file (`characters/0071_*`); apply to the
  dev DB sqlx-tracked with
  `DATABASE_URL="postgres://mangos:mangos@127.0.0.1:5432/mangos?options=-csearch_path%3Dvanilla" sqlx migrate run --source crates/db/migrations/characters`
  (characters migrations track in `vanilla._sqlx_migrations`). Never edit an applied migration.
- **Config change** → `cargo run -p docgen` (regenerates `docs/config/world.example.toml`; a
  `docgen::up_to_date` test enforces it). Never hand-edit the generated file.
- **clippy** (`-D warnings`, pedantic on): no raw `as` casts (use `try_from`/`f64::from`); no indexing
  (use `.get()`; test modules need `#![allow(clippy::indexing_slicing)]`); functions > 100 lines need
  `#[allow(clippy::too_many_lines, reason=...)]`; `>3` bools need `#[allow(clippy::struct_excessive_bools)]`;
  prose terms `AHbot`/`AuctionHouseBot` are already in `clippy.toml doc-valid-idents`.
- **Throttle semantics are faithful**: `GetBuyTime`/`GetSellTime` DEFER an item/auction on its FIRST
  encounter (they set the delay, then skip), so nothing bids/posts the first time it sees a given
  auction/item — tests must seed a past delay marker to exercise a bid/post (see `buy.rs`/`sell.rs` tests).
- itempool accessors are `pub(crate)`; `for_each_prototype_with_rarity`'s closure must NOT re-enter
  itempool (non-reentrant `parking_lot` lock).
- `TickConfig` is no longer `Copy` (it carries the AHbot ignore-id sets).

## Gate (every commit — tree green)

`cargo fmt --all --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo check --workspace`, `cargo nextest run --workspace`, `cargo test --workspace --doc`, `typos`,
`ast-grep scan`. Run all with `DATABASE_URL="postgres://mangos:mangos@127.0.0.1:5432/mangos"`.
`clippy.toml` bans `.unwrap()`/`println!`/`eprintln!` (use `.expect()`/`tracing`).

## On landing
Update memory `ahbot-port` (drop the items from the REMAINING list as they land). Engineering standards:
principal-level idiomatic Rust, faithful = all the behaviour (idiomatic, not line-for-line), no stubs,
small reviewable commits, design-before-code for the category-registry refactor. See `~/.claude/CLAUDE.md`
+ `AGENTS.md`. Live-verify once landed: enable `[playerbots.ahbot] enabled = true`, run the world, watch
`SELECT house, count(*) FROM vanilla.auction WHERE owner_guid = 50000000 GROUP BY house;` climb.
