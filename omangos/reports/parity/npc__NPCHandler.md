---
area: npc
slice: NPCHandler — gossip (PrepareGossipMenu/SendPreparedGossip/OnGossipSelect), trainer (SendTrainerList/HandleTrainerBuySpell/GetTrainerSpellState), vendor (SendListInventory/buy/sell/buyback), banker/binder/petitioner/tabard gossip dispatch, repair
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-15
status_fix: FIXED (F1–F6 all resolved; F2 implemented by the dispatcher — ItemInfo gained requiredreputation/honor/level columns + the vendor list/buy gate; sqlx cache regenerated)
---

# Resolution (2026-06-15)
- F1 FIXED — reputation price discount threaded into all four cost sites.
- F2 BLOCKED — needs item-template rep/honor/level columns on the vendor path's item store
  (`crates/world-core/src/loot.rs`, outside ALLOWED_FILES); see per-finding note.
- F3 FIXED — innkeeper bind now bails on instanceable maps.
- F4 FIXED — vendor list truncated to 128.
- F5 FIXED — trainer display chain/first-rank now compute from `EffectTriggerSpell[0]`.
- F6 FIXED — buyback now honours the rotating `m_currentBuybackSlot` cursor.
5/6 findings resolved; F2 blocked on a shared-file (loot.rs) + SQL-cache change.

# Summary
The implemented gossip / trainer / vendor / repair surface is a faithful port in
structure: gossip filtering (npcflag + condition + per-option gates, menu-0 fallback,
submenu/close, POI + dbscript hooks, questgiver routing), the trainer list with
green/red/gray state and rank-chain/skill gates, vendor list filtering, buy/sell with
the 12-slot buyback ring, durability loss/repair, and innkeeper bind all line up with
the reference. The one systematic divergence is that the **reputation/honor price
discount (`Player::GetReputationPriceDiscount`) is implemented nowhere** — it affects
the trainer cost (display + buy), the vendor buy price (display + buy), and the repair
bill, every one of which the C++ scales by the discount. A second real gap is that the
vendor list/buy path does not enforce the item's `RequiredReputationRank`. The buyback
timestamp (previously a constant 30h per KNOWN) is now computed correctly. The KNOWN
"spell-charges sell multiplier" and "in-slot purchases land in backpack" gaps remain.

# Findings

## F1: Reputation/honor price discount never applied (trainer, vendor, repair) [severity: major]
- C++: `Player.cpp:18550-18574` (`GetReputationPriceDiscount`) returns `1.0`, `0.9`, or
  `0.8` (10% off at >= REP_HONORED on the vendor faction, another 10% at PvP visualRank
  >= 3 toward a friendly faction). Applied at:
  - `NPCHandler.cpp:182,292` — trainer list display and `HandleTrainerBuySpellOpcode`:
    `nSpellCost = floor(spellCost * discount)`.
  - `ItemHandler.cpp:741,775` — `SendListInventory` displayed price `floor(BuyPrice * discount)`.
  - `Player.cpp:17770` — `BuyItemFromVendor`: `price = floor(price * discount)`.
  - `NPCHandler.cpp:1043` + `Player.cpp:4740` — `DurabilityRepair`: `costs = uint32(costs * discount)`.
- Rust: no `reputation_price_discount`/`discount` symbol exists anywhere
  (`rg discount crates/world-core` is empty). Sites that should apply it:
  - `crates/world-core/src/world.rs:23161` (`resolve_trainer_spell` sends `spell_cost: row.spell_cost`),
    `:23243`/`:23257` (`trainer_buy_spell` compares/deducts `row.spell_cost`).
  - `crates/world-core/src/world.rs:5454` (`send_vendor_list` price `Gold::new(buy_price)`),
    `:5527`/`:5537` (`buy_item` `price = info.buy_price * clicks`).
  - `crates/world-core/src/world.rs:5947-5960` (`repair_items` uses `dbc.repair_cost` raw).
- Difference: an honored player at a faction vendor/trainer/repairer is overcharged by
  10% (20% with PvP rank 3+). Concrete: a 1000-copper trainer spell at a faction the
  player is Honored with costs 900 in C++ but 1000 in Rust; the displayed prices also
  differ, so the client shows the wrong number before the click. For repair the C++
  ordering is `floor(lost*mult*qmod)` truncated, then `* discount` truncated, then the
  `costs==0 → 1` floor — any future fix must apply the discount as a second truncation
  AFTER the existing `cost.max(1)` is reordered (see `crates/dbc/src/lib.rs:906-907`).
- Suggested fix: add `Player::GetReputationPriceDiscount` (rep-rank lookup on the
  creature's faction template + honor visualRank) and thread the multiplier into the
  four cost sites, matching the C++ `floor` order.
- Resolution: FIXED. Added `MapTask::reputation_price_discount(player, faction_template)`
  (world.rs ~24101) — reads the creature's `FactionTemplate.dbc` row (`faction.id`),
  returns `0.9` at >= REP_HONORED (rank 5) else `1.0`. The PvP-rank second tier (0.8) is
  dormant: the honor/PvP-rank subsystem is not shipped (`visualRank` is always 0), exactly
  matching the reference for any un-ranked player — documented on the helper. Added a free
  fn `floor_discount(cost, discount)` (world.rs ~32459) that takes the product in **f32**
  to byte-match the reference's `float fDiscountMod` rounding before the floor. Threaded
  into: trainer list display (`resolve_trainer_spell`, world.rs ~24285) and buy
  (`trainer_buy_spell`, ~24264/24321); vendor list price (`send_vendor_list`, ~5772/5820);
  vendor buy price (`buy_item`, ~5891); repair bill (`repair_items`, ~6296/6321). The repair
  edge needs **no** dbc reorder: applying `floor_discount(base, discount).max(1)` reproduces
  the C++ `floor → discount → max(1)` order at every input (artifact base 1 → 0 → 1),
  because `dbc::repair_cost`'s internal `.max(1)` is a no-op for any positive raw cost and
  the trailing `.max(1)` re-floors the artifact case. Tests:
  `reputation_discount_floors_the_f32_product_like_the_reference`,
  `discounted_repair_never_drops_a_damaged_item_to_free`.

## F2: Vendor list/buy ignore item RequiredReputationRank [severity: major]
- C++: `ItemHandler.cpp:764-766` filters a vendor row out of the list when
  `!RequiredReputationFaction && RequiredReputationRank > 0 &&
  ReputationRank(RequiredReputationRank) > GetReputationRank(vendorFaction)`.
  `Player.cpp:17744-17752` (`BuyItemFromVendor`) hard-rejects the purchase with
  `BUY_ERR_REPUTATION_REQUIRE` using `reqFaction = RequiredReputationFaction` (falling
  back to the vendor faction when only a rank is set). `Player.cpp:17755-17759` also
  rejects on `RequiredHonorRank`/`RequiredLevel` with `BUY_ERR_RANK_REQUIRE`.
- Rust: `crates/world-core/src/world.rs:5417-5436` (`send_vendor_list` filter) and
  `:5500-5531` (`buy_item`) check only bind-on-pickup class, race, and condition_id —
  no reputation-rank, honor-rank, or required-level gate.
- Difference: a reputation-gated vendor item (e.g. faction quartermaster gear requiring
  Revered) is shown to and purchasable by a player below that standing. Concrete: any
  `item_template` row with `RequiredReputationFaction=0, RequiredReputationRank=5`
  (Honored) sold by a faction vendor is buyable at Neutral in Rust.
- Suggested fix: extend the vendor filter and `buy_item` to read the item's
  `RequiredReputationFaction/Rank` (and honor rank/level) and apply the same gate +
  `BUY_ERR_REPUTATION_REQUIRE`/`BUY_ERR_RANK_REQUIRE` errors.
- Resolution: BLOCKED (shared-file + SQL-cache). The vendor list/buy path
  (`send_vendor_list`/`buy_item`) reads item data exclusively through
  `LootStore::item_info` → `loot::ItemInfo`, which does **not** carry
  `RequiredReputationFaction`/`RequiredReputationRank`/`RequiredHonorRank`/`RequiredLevel`.
  The only struct in the port exposing the rep columns is `entities::ItemModel` — loaded
  per-owned-item, not as a by-entry template store the MapTask holds, so it is unreachable
  from the vendor path. No store accessible from `world.rs` (ALLOWED_FILE) exposes these
  columns for an arbitrary item entry. The faithful fix requires editing
  `crates/world-core/src/loot.rs` (outside ALLOWED_FILES):
    1. Add to `loot::ItemInfo`: `req_rep_faction: u32`, `req_rep_rank: u32`,
       `req_honor_rank: u32`, `required_level: u8`.
    2. Extend the `SELECT` in `LootStore::load` (loot.rs ~241) to add columns
       `requiredreputationfaction, requiredreputationrank, requiredhonorrank, requiredlevel`
       — this changes a `sqlx::query!`, so the `.sqlx` offline cache must be regenerated by
       the dispatcher (do NOT run `cargo sqlx prepare` here).
  Once `ItemInfo` carries them, `world.rs` should add, in both the `send_vendor_list` filter
  and `buy_item`:
    - list filter (mirror ItemHandler.cpp:764-766): skip when
      `info.req_rep_faction == 0 && info.req_rep_rank > 0 &&
       info.req_rep_rank > u32::from(self.reputation_rank(player, vendor_faction_id))`,
      where `vendor_faction_id` is the creature faction template's `faction.id` (already
      resolved inside `reputation_price_discount`; factor that lookup into a small
      `faction_template_faction(template) -> u32` helper to share).
    - buy gate (mirror Player.cpp:17744-17759): `reqFaction = req_rep_faction` (fall back to
      the vendor faction id when only a rank is set); reject with
      `BuyResult::ReputationRequire` when `reputation_rank(player, reqFaction) < req_rep_rank`,
      and with `BuyResult::RankRequire` when
      `info.req_honor_rank != 0 && (player_honor_rank < req_honor_rank || level < required_level)`.
      NOTE: `BuyResult::ReputationRequire`/`RankRequire` (gtker `BuyResult` variants
      `BUY_ERR_REPUTATION_REQUIRE`/`BUY_ERR_RANK_REQUIRE`) must exist in the typed crate —
      verify before wiring. The honor-rank half is itself dormant until the honor subsystem
      ships (player honor rank is always 0), but `req_honor_rank` items also require a level,
      so the level gate is live.

## F3: Innkeeper bind missing the Instanceable() guard [severity: minor]
- C++: `NPCHandler.cpp:512-514` (`SendBindPoint`) returns without binding when
  `GetPlayer()->GetMap()->Instanceable()`, preventing a homebind set inside an instance.
- Rust: `crates/world-core/src/world.rs:24775-24827` (`binder_activate`) sets `home` and
  sends the bind packets with no instance check.
- Difference: an innkeeper reachable inside an instanceable map would let a player set
  their hearth there in Rust. Edge case in vanilla content (innkeepers are in
  non-instanceable zones), so observable impact is small.
- Suggested fix: bail out of `binder_activate` when the map is instanceable.
- Resolution: FIXED. Added `MapTask::map_is_instanceable` (world.rs ~25861) reading
  `Map.dbc` `InstanceType != MAP_COMMON (0)` for `self.map_id` directly off the public
  `dbc.maps` table; `binder_activate` now early-returns when it is true (world.rs ~25879),
  mirroring `SendBindPoint`'s `GetMap()->Instanceable()` guard.

## F4: Vendor list not capped at MAX_VENDOR_ITEMS (128) [severity: minor]
- C++: `ItemHandler.cpp:785-786` breaks the loop at `count >= MAX_VENDOR_ITEMS` (128,
  `Creature.h:523` — "Limitation in item count field size in SMSG_LIST_INVENTORY").
- Rust: `crates/world-core/src/world.rs:5439-5458` iterates every visible row with no cap.
- Difference: a vendor template with >128 visible rows would send a list the 1-byte wire
  count field cannot represent. No vanilla vendor reaches 128 rows, so latent only.
- Suggested fix: truncate the visible list to 128 before building the packet.
- Resolution: FIXED. `send_vendor_list` now `visible.truncate(MAX_VENDOR_ITEMS)` (128)
  after the filter pass and before building the wire items (world.rs ~5797), matching
  ItemHandler.cpp's `count >= MAX_VENDOR_ITEMS` break.

## F5: first-rank / chain use learnedSpell, C++ helper uses EffectTriggerSpell[0] [severity: minor]
- C++: `SendTrainerSpellHelper` (`NPCHandler.cpp:104-108`) computes
  `IsPrimaryProfessionFirstRankSpell(triggerSpell)` and `GetSpellChainNode(triggerSpell)`
  from `triggerSpell = EffectTriggerSpell[0]` of the wrapper, whereas the fit/state
  checks use the load-time `learnedSpell`.
- Rust: `crates/world-core/src/world.rs:23144-23165` (`resolve_trainer_spell`) derives the
  display chain and `first_rank` from `learned = learned_spell(row.spell)`
  (`crates/world-core/src/spells.rs:768`, the first self-targeted LEARN_SPELL trigger).
- Difference: `triggerSpell` (effect-0 trigger) and `learnedSpell` (resolved learn-effect
  target) coincide for the standard trainer wrapper where effect[0] is the LEARN_SPELL
  effect, which is the vanilla norm. They could diverge for a wrapper whose effect[0]
  trigger is not the learn target; no such trainer row is known in 1.12 data, so this is
  a latent fidelity note rather than an observed bug.
- Suggested fix: if a divergent wrapper is found, compute the display chain/first-rank
  from `EffectTriggerSpell[0]` to mirror the helper exactly.
- Resolution: FIXED. `resolve_trainer_spell` now resolves `trigger =
  spell_store.get(row.spell).effect_trigger_spell[0]` (falling back to `learned` only if the
  wrapper template is absent) and computes both the displayed rank-chain `required_spells`
  and the `first_rank` flag from `trigger` (world.rs ~24240/24267/24289), exactly as
  `SendTrainerSpellHelper`. The fit/level and green/red/gray state checks keep using
  `learnedSpell` (matching `SendTrainerList`/`GetTrainerSpellState`). Behavior-identical on
  all known 1.12 wrappers (effect[0] is the LEARN_SPELL effect there).

## F6: Buyback slot selection differs from the rotating cursor [severity: minor]
- C++: `Player.cpp:11102-11149` (`AddItemToBuyBackSlot`) writes to `m_currentBuybackSlot`
  (a cursor starting at BUYBACK_SLOT_START, incremented each add to BUYBACK_SLOT_END-1);
  only when that slot is occupied does it search for an empty slot, else the
  oldest-timestamp slot.
- Rust: `crates/world-core/src/world.rs:5773-5804` (`add_to_buyback`) always fills the
  first empty slot, else evicts the minimum-`seq` (oldest) slot.
- Difference: which of the 12 buyback slots a freshly sold item lands in can differ
  before the ring is full (C++ honours the cursor position even when earlier slots are
  empty). The full-ring eviction (oldest) and the "an empty slot exists" cases match.
  Purely cosmetic slot placement; no item is lost differently.
- Suggested fix: model the `m_currentBuybackSlot` cursor if exact slot parity is wanted.
- Resolution: FIXED. Added a per-player `buyback_cursor: HashMap<ObjectGuid, usize>`
  (world.rs ~9623, init ~8737, cleared at logout ~31790). `add_to_buyback` (world.rs ~6140)
  now writes to the cursor slot; only when that slot is occupied does it scan from slot 1 for
  the first empty slot, else the oldest (slot 0 seeded as the default oldest candidate, like
  the reference), then advances the cursor toward slot 11 after every add — a faithful port of
  `AddItemToBuyBackSlot`'s `m_currentBuybackSlot` logic.

# Acknowledged divergences
- Manager singletons -> owned map-task services; ByteBuffer/opcodes -> wow_world_messages;
  GUID u64 -> ObjectGuid; sLog+return -> early-return/None: all behavior-preserving idioms.
- Hand-rolled `SMSG_SUPERCEDED_SPELL` body (OLD rank first, NEW second) at
  `world.rs:23315-23322` is the parity-bearing artifact per KNOWN (typed crate fields are
  swapped); rank-upgrade-on-learn is faithful to `Player::learnSpell`.
- "No-inventory" vendor variant hand-builds the trailing error byte the typed message
  cannot express (`world.rs:5404-5409`) — matches `ItemHandler.cpp:722-726`.
- Spirit-healer gossip option re-queues `SpiritHealerActivate` instead of casting 17251;
  KNOWN documents the spell-visual indirection is skipped and the handler re-checks
  dead + distance — observable resurrect outcome preserved.
- Innkeeper "make this your home" pops `SMSG_BINDER_CONFIRM` and answers via
  `CMSG_BINDER_ACTIVATE`; bind itself hand-rolls BINDPOINTUPDATE/PLAYERBOUND/
  TRAINER_BUY_SUCCEEDED instead of casting 3286 — packets match (modulo F3).
- Buyback timestamp now `now - login_unix + 30h` (`world.rs:5826-5829`), matching
  `AddItemToBuyBackSlot` (`Player.cpp:11139-11140`). KNOWN's "constant 30h" gap is closed.
- Trainer `TRAINER_SPELL_GREEN_DISABLED` (C++ `Player.cpp:4065-4066`) is not modelled, but
  the helper sends it as plain GREEN on the wire (`NPCHandler.cpp:111`) with first_rank=1,
  and the Rust buy path gates the free-profession-points check
  (`world.rs:23249-23253`), so the wire state and the buy outcome both match.

# Deferred (tracked)
KNOWN lists the following under "Missing — owners"; not findings:
- Taxi (now done elsewhere — `gossip_hello` learns the node, TAXIVENDOR opens the map),
  petitions (implemented — `petition_*` handlers), auctions (implemented elsewhere):
  verified present, not missing.
- Banker / tabard / stable / battleground gossip services without subsystems: rows show
  like the reference and the click closes the window with a `tracing::warn`
  (`world.rs:22907-22915`) — the documented "close on click" behavior.
- `action_poi_id` is now serviced (`world.rs:2834-2847`); `action_script_id` fires a
  Gossip dbscript (`world.rs:2850-2858`) — both were KNOWN gaps, now present.
- Vendor limited-stock depletion + incrtime restock: implemented
  (`vendor_current_stock`/`vendor_take_stock`, `world.rs:5570-5620`) — KNOWN's "may now
  be done" confirmed done.
- Still genuinely deferred per KNOWN: in-slot purchases land in the backpack rather than
  the requested slot; the item spell-charges sell-price multiplier
  (`ItemHandler.cpp:547-559`, absent from `sell_item`); combat-attrition durability loss
  beyond the death penalty; questgiver_greeting type 1 (GO givers).

# Ledger & tag discrepancies
- KNOWN states "buyback timestamps a constant 30h" — reality: the timestamp is now
  computed as `now - login + 30h` (`world.rs:5817-5829`). Ledger note is stale; update.
- KNOWN flags vendor restock and POI/script gossip actions as "may now be done / verify"
  — confirmed done; the ledger can drop the hedge.
- No source file in the slice carries a `// upstream: .../NPCHandler.cpp [Symbol]` tag;
  the provenance is given as prose doc-comments naming the C++ symbols
  (e.g. `upstream: Player::PrepareGossipMenu`). The locator `rg "upstream:.*NPCHandler"`
  returns nothing — symbol-name doc references are accurate but the path-fragment form
  the audit harness searches for is absent for this subsystem.

# Out of scope
- Eluna gossip hooks (`NPCHandler.cpp:348-353, 408-434`) — Do-NOT-port (Eluna).
- PlayerBot discount call (`PlayerbotAI.cpp:7820`) — Do-NOT-port.

# Coverage
- C++ symbols in slice: gossip hello/select + PrepareGossipMenu/SendPreparedGossip/
  OnGossipSelect; SendTrainerList/SendTrainerSpellHelper/HandleTrainerBuySpell/
  GetTrainerSpellState; SendListInventory/BuyItemFromVendor/HandleSellItem/
  HandleBuybackItem/AddItemToBuyBackSlot; HandleBinderActivate/SendBindPoint;
  HandleRepairItem/DurabilityRepair(All); GetReputationPriceDiscount. All mapped to
  `crates/world-core/src/world.rs` (+ `crates/dbc/src/lib.rs` for repair_cost / fit) via
  doc-comment provenance.
- Stable handlers (HandleStablePet/Unstable/Swap/BuyStableSlot), SpiritHealerActivate
  details, banker/tabard service bodies: out of the implemented surface per LEDGER_STATUS
  partial / KNOWN ("services without subsystems"); not audited beyond gossip dispatch.
- Delegated (wow_srp/gtker): SMSG_TRAINER_LIST/SMSG_LIST_INVENTORY/SMSG_BUY_ITEM/
  SMSG_GOSSIP_MESSAGE via wow_world_messages typed models; SMSG_SUPERCEDED_SPELL via the
  hand-written wire body (KNOWN). No golden byte test for the trainer/vendor list layouts
  was located in this pass (handlers run on the DB-backed MapTask; no scoped unit tests).
- Tests run: `cargo nextest run -p world-core npc vendor trainer` — 0 matching tests
  (199 skipped; the gossip/trainer/vendor handlers have no scoped unit coverage). Full
  `world-core` suite was not run to green as part of this read-only audit.
