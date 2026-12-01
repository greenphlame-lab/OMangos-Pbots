---
area: entities (Player money)
slice: ModifyMoney / SetMoney / GetMoney / HasEnoughMoney, MAX_MONEY_AMOUNT cap, PLAYER_FIELD_COINAGE field + persistence, all add/remove sites
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1 resolved; verified and book-keeping caught up 2026-08-03)
checked: 2026-06-16
---

# Summary
Every money *spend* path is faithful: each one pre-checks funds before
subtracting and floors at zero (via `saturating_sub`, an explicit `< price`
guard, or a clamp), matching `Player::HasEnoughMoney` + `ModifyMoney(-d)`.
The `PLAYER_FIELD_COINAGE` wire field is correct (signed `UF_TYPE_INT`, and the
Rust `field()` helper enforces `i32` range), persistence round-trips, and the
group loot-gold split matches C++'s integer division. The one real divergence
is on the *add* side: C++ routes **all** money gains through `ModifyMoney`,
which clamps at `MAX_MONEY_AMOUNT` (`0x7FFFFFFF - 1` = `0x7FFFFFFE`, i.e. the
largest positive `int32`). The Rust port has no central `modify_money` helper —
each add site re-implements the math with `saturating_add` / `i64 + try_from`,
which caps at `u32::MAX` (`0xFFFFFFFF`), roughly double the legal cap. There is
no functional finding on the remove side and no untracked gap; money is listed
as "live" in KNOWN, so this is a faithfulness defect in the implemented surface.

# Findings

## F1: Money add paths do not clamp at MAX_MONEY_AMOUNT [severity: major]
- C++: `src/game/Entities/Player.h:1391-1397` (`Player::ModifyMoney`) — on a
  positive delta: `SetMoney(GetMoney() < uint32(MAX_MONEY_AMOUNT - d) ? GetMoney()+d : MAX_MONEY_AMOUNT)`.
  `MAX_MONEY_AMOUNT` = `Player.h:733` = `0x7FFFFFFF - 1` = `0x7FFFFFFE`. Every
  gain (loot `LootMgr.cpp:2271,2285`, quest `Player.cpp:12751-12754`, vendor
  sell, trade `TradeHandler.cpp:488`, mail-take) flows through `ModifyMoney`,
  so the clamp is universal.
- Rust: the add sites each clamp at `u32::MAX` instead:
  - `crates/world-core/src/world.rs:6684` (vendor sell) — `player.money.saturating_add(money)`
  - `crates/world-core/src/world.rs:36128` (`credit_loot_money`; also the mail-take-money path at `:36537`) — `player.money.saturating_add(amount)`
  - `crates/world-core/src/world.rs:31790` (quest reward) — `u32::try_from(i64::from(player.money) + money_delta).unwrap_or(0)`
  - `crates/world-core/src/world.rs:14159` (trade swap, `apply_trade_money`) — `saturating_sub(give).saturating_add(take)`
  - `crates/world-core/src/world.rs:29012` (GM `.modify money`) — `.clamp(0, i64::from(u32::MAX))`
- Difference: the legal ceiling is off by ~2.15 billion copper. Upstream a
  player at `0x7FFFFFFE` who loots/sells/receives more stays pinned at
  `0x7FFFFFFE`; the Rust port lets the balance climb toward `0xFFFFFFFF`.
  Concrete input: a player holding `2_000_000_000` copper sells a stack worth
  `200_000_000`. C++ -> `0x7FFFFFFE` (2_147_483_646). Rust -> `2_200_000_000`
  (`0x8320_7D00`). The latter exceeds `i32::MAX`, so the *next*
  `coinage_update` build fails: `update::field()` (`crates/world-core/src/update.rs:2345-2349`,
  `i32::try_from`) returns `BuildError::OutOfRange`, the coinage SMSG is dropped
  (logged at error, see `:36135`/`:6688`/etc.), and the client never sees the
  balance — while `save_money` still persists the over-cap `u32` to the DB.
  On reload `count_i64` (`crates/world-core/src/entities.rs:5152`) accepts any
  `u32`, so the illegal balance is sticky and the coinage field stays broken
  for that character. The cap is therefore wire-semantics-bearing, not cosmetic
  (the field is signed `UF_TYPE_INT`, `UpdateFields.cpp:282`).
- Suggested fix: introduce one helper mirroring `ModifyMoney` (clamp add at
  `0x7FFFFFFE`, floor sub at 0) and route the five add sites through it, or at
  minimum replace `saturating_add`/`u32::MAX` clamps with `.min(0x7FFF_FFFE)`.
  Do NOT apply.
- Resolution: no `MAX_MONEY_AMOUNT` constant existed and each add site clamped at `u32::MAX`, ~2.15 billion copper too high. `entities::MAX_MONEY_AMOUNT` (`crates/world-core/src/entities.rs:1665`) is now `0x7FFF_FFFE`, verified by number against `#define MAX_MONEY_AMOUNT (0x7FFFFFFF-1)` (Player.h:733), and `entities::modify_money` (`entities.rs:1672`) is `(i64::from(money) + delta).clamp(0, i64::from(MAX_MONEY_AMOUNT))` — one helper mirroring `Player::ModifyMoney` (Player.h:1391-1397). Every add site routes through `MapState::change_money` (`crates/world-core/src/world.rs:51817`) → `modify_money` → the `set_player_money` funnel (`world.rs:51788`, coinage SMSG + persist + on-money-change): loot and mail-take via `credit_loot_money` (`world/loot_state.rs:1580`, called from `world/mail_ops.rs:347`), quest via `world/questgiver_ops.rs:553`, trade via `world/trade_ops.rs:817`, vendor sell via `world.rs:15165`, GM `.modify money` via `world.rs:52129`. The remaining direct `set_player_money` callers (`world.rs:15514` repair, `:21784` guild emblem, `:51779` `take_player_money`) are all subtractions. Pinned by `modify_money_clamps_at_the_gold_cap_and_floors_at_zero` (`entities.rs:2246`), which asserts `2_000_000_000 + 200_000_000 -> MAX_MONEY_AMOUNT` and `MAX_MONEY_AMOUNT + 1 -> MAX_MONEY_AMOUNT` (`cargo nextest run -p world-core -E 'test(/modify_money_clamps_at_the_gold_cap_and_floors_at_zero/)'` green 2026-08-03).

# Acknowledged divergences
- Manager-singleton -> owned map-task: there is no `Player::ModifyMoney`
  method; money is a plain `u32` field on the in-map `Player` mutated in place
  by the map task. This is the prescribed idiom and is fine *except* that the
  clamp logic `ModifyMoney` centralized was not carried to each call site (F1).
- `ModifyMoney(-d)` floor-at-zero is faithfully reproduced everywhere: vendor
  buy/buyback/bank-slot/trainer/taxi/talent-reset/guild-emblem all guard with
  an explicit `money < cost` (or `<`) pre-check before subtracting (so no
  underflow), and `charge_money` (`world.rs:36436`, used by mail-send, mail-COD,
  auction deposit/bid/cut, petition charter) uses `saturating_sub`. Matches
  `HasEnoughMoney` + `ModifyMoney`.
- Repair: Rust's per-item `if money < cost { continue; }` (`world.rs:6937-6940`)
  matches C++ — `DurabilityRepair` (`Player.cpp:4745-4751`) returns on an
  unaffordable item but `DurabilityRepairAll` (`Player.cpp:4690-4697`) keeps
  iterating subsequent items, so "skip and continue" is the upstream behavior.
- Group loot-gold split: `gold / owners.len()` (`world.rs:36108`) matches
  `m_gold / m_ownerSet.size()` integer floor (`LootMgr.cpp:2263`).
- Load clamp: C++ clamps loaded money to `MAX_MONEY_AMOUNT`
  (`Player.cpp:14266-14268`). Rust does not clamp on load (`count_i64` accepts
  any `u32`); harmless for legal saves but lets an F1-induced over-cap value
  survive a reload. Folded into F1 rather than reported separately.

# Deferred (tracked)
None. KNOWN lists money as "live" (UPSTREAM_SYNC.md:87), so nothing here is a
deferred/owned gap.

# Ledger & tag discrepancies
- The `credit_loot_money` doc-comment (`world.rs:36119`) cites
  `upstream: Player::ModifyMoney` but the body omits the cap clamp that
  `ModifyMoney` is precisely there to apply (F1). The tag names the right
  symbol; the implementation under-delivers it.
- No constant tag asserts `MAX_MONEY_AMOUNT`; the cap value simply does not
  exist anywhere in `crates/world-core` (no `0x7FFF_FFFE` / `MAX_MONEY`
  constant). Not a wrong-tag case, an absent-constant case (root cause of F1).

# Out of scope
- Eluna `OnMoneyChanged` / `OnLootMoney` hooks (`Player.cpp:20009`,
  `LootMgr.cpp:2278`) — Eluna is on the Do-NOT-port list.

# Coverage
- C++ symbols in slice: `ModifyMoney`, `SetMoney`, `GetMoney`,
  `HasEnoughMoney`, `MAX_MONEY_AMOUNT`, `PLAYER_FIELD_COINAGE`, plus every
  add/remove call site (loot, quest, vendor sell, mail-take; vendor buy,
  buyback, bank-slot, trainer, taxi, talent-reset, guild-emblem, mail-send,
  mail-COD, auction deposit/bid/cut, petition charter, trade swap, GM modify).
  All located and read. No `modify_money`/`set_money` helper exists in Rust;
  logic is inlined per site (architectural note, not a missing symbol).
- Constants verified by opening upstream: `MAX_MONEY_AMOUNT` = `0x7FFFFFFE`
  (Player.h:733 — note: NOT `0x7FFFFFFF` as the dispatch brief stated);
  `PLAYER_FIELD_COINAGE` is `UF_TYPE_INT`, size 1 (UpdateFields.cpp:282).
- Delegated (wow_srp/gtker): none for money; `set_player_field_coinage` is the
  typed-builder setter and the wire value is range-guarded by `field()`.
- Tests run: `cargo test -p world-core` -> 356 passed, 0 failed, 8 ignored.
  No test exercises the `MAX_MONEY_AMOUNT` cap (it would catch F1).
