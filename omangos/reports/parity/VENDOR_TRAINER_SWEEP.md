# Vendor + Trainer economy parity sweep

CMaNGOS 1.12.1 oracle vs OMaNGOS. Slice: vendor buy/sell/buyback, trainer buy/list/gate, repair.
Method: parity-verifier pass, then every finding re-verified against the oracle by hand.

## Summary

The vendor/trainer/buyback/repair economy is a high-fidelity port. Buy/sell price math, the
reputation-discount formula, the 12-slot buyback ring (FIFO/cursor + exact `PLAYER_FIELD_*` indices),
vendor stock decrement/restock, the trainer gate (level/skill/required-spell/already-known →
GRAY/RED), the trainer cost discount, and the DBC repair-cost math all MATCH the oracle line-for-line.
Two Low-severity gaps only; nothing High, nothing unported.

## Findings

### F1 — Sell handler missing the non-empty-bag / currently-looted guards — SEVERITY: Low
- ORACLE `ItemHandler.cpp:502-514` — `HandleSellItemOpcode` refuses with `SELL_ERR_CANT_SELL_ITEM`
  when the item is a non-empty bag (`IsBag() && !IsEmpty()`) or the item is currently being looted
  (`GetLootGuid() == item`). The owner check (`GetOwnerGuid`) precedes both.
- OURS `world.rs:9479-9502` (pre-fix) — `sell_item` found the item in the player's own list (owner
  check implicit, OK) but had neither the non-empty-bag nor the currently-looted guard, so a bag with
  contents could be sold (orphaning its items) and a lockbox could be sold mid-loot.
- VERDICT: **DIVERGE** (minor; the real client UI prevents both, but it's a correctness/anti-cheat gap).

### F2 — Trainer state ignores the GM profession level/skill skip — SEVERITY: Low
- ORACLE `Player.cpp:4030-4048` — `GetTrainerSpellState` skips the level (and separately skill) gate
  for **profession** spells when the account security is at/above
  `CONFIG_UINT32_TRADE_SKILL_GMIGNORE_LEVEL` / `_GMIGNORE_SKILL`.
- OURS `world.rs:39133-39153` — `trainer_spell_state` always applies the level and skill checks.
- VERDICT: **DIVERGE** (minor, GM-only, gated behind two config knobs).

## Verified MATCH (re-checked against the oracle)
1. Buy price = `floor(BuyPrice * count * repDiscount)` (`world.rs:9363` vs `Player.cpp:17767`); the
   reputation discount IS applied. `reputation_price_discount` (`world.rs:38409`) matches
   `Player::GetReputationPriceDiscount` (`Player.cpp:18555`): base 100, −10 at REP_HONORED, −10 more
   when PvP visual rank ≥ 3 and friendly to the vendor; returns `discount/100`.
2. Sell price = `SellPrice * count`; `SellPrice == 0` refused; the prorated charged-item branch
   matches `ItemHandler.cpp:539-559`.
3. Buyback ring: 12 slots, rotating cursor with first-empty-then-oldest fallback, stored price = the
   sell money, re-buy costs it back; `PLAYER_FIELD_VENDORBUYBACK_SLOT_1=624`, `BUYBACK_PRICE_1=1226`,
   `BUYBACK_TIMESTAMP_1=1238` all verified against headers.
4. Vendor stock: `maxcount == 0` never decrements (reports 0xFFFFFFFF); limited rows deplete and
   restock on `incrtime`.
5. Trainer: cost = `floor(spellCost * repDiscount)`, money check, and the GRAY/RED gate
   (already-known / level / prev-rank / req-spell / req-skill / req-ability / class-race fit /
   primary-profession-points) match `GetTrainerSpellState` + `HandleTrainerBuySpellOpcode`.
6. Failure packets: `SMSG_BUY_FAILED` / `SMSG_SELL_ITEM` / `SMSG_TRAINER_BUY_SUCCEEDED` reasons match.
7. Repair cost = `lost * multiplier * quality_mod` with the subclass multiplier and the artifact
   `costs == 0 → 1` floor (`dbc/src/lib.rs:1033`), discount applied after with a `.max(1)` re-floor.

## Resolution (2026-06-22, all on `main`)
- **F1 — FIXED** (`6255d45e`). `sell_item` now refuses a non-empty bag (`container_slots > 0` plus a
  contained-item scan) and a currently-looted item (the `looting` map), both with
  `SellItemResult::CantSellItem`, matching the oracle order.
- **F2 — FIXED** (`c15a7149`). Ported the TradeSkill.GMIgnore checks: a profession spell skips its
  level/skill requirement when the trainee's security tier is at/above
  `gm.trade_skill_gmignore_level`/`_skill` (both default SEC_CONSOLE = 4, so no in-game GM bypasses
  unless configured). New `is_profession_spell` mirrors `SpellMgr::IsProfessionSpell`.

Status: vendor/trainer economy at parity — both findings fixed (F1 sell guards, F2 TradeSkill.GMIgnore).

## Counts
2 findings — 0 High, 0 Med, 2 Low. Both fixed. 7/7 audit items MATCH. Unported: 0.
