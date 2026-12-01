# Granular coverage — progress & batch plan

Resumable tracker for the symbol-level coverage drill (`COVERAGE_GRANULAR.md`).
Baseline `2137d99`. CPP_ROOT `../mangos-classic/src`.

Method per file: enumerate behavioural C++ symbols → search Rust (`upstream:` tags +
ported names) + sweep reports → bucket ACCOUNTED / GAP → log GAPs sized + disposition.

Do-NOT-port (skip entirely): LuaEngine, PlayerBot, modules/ (ahbot+playerbots),
Anticheat, AuctionHouseBot, SOAP/RASocket/CliRunnable, Tools/Language.h table.
NOTE: reference checkout is a MODDED CMaNGOS (Eluna + SoloCraft) — SoloCraft also Do-NOT-port.

## Batches — ALL COMPLETE (2026-06-24)

- [x] **B1 — Entities core** → 19 gaps (DynObject periodic AoE, extra-attacks, fishing-hole, …)
- [x] **B2 — Entities handlers + Item** → visibility/farsight cluster + account-data + unhandled opcodes
- [x] **B3 — Spells I** → pipeline clean; ~15 unimplemented spell effects
- [x] **B4 — Spells II** → ★ class-scripts layer (~40 spells) + ~17 aura types; SpellMgr clean
- [x] **B5 — AI** → ★ EventAI 27/43 events + 34/65 actions (DB-confirmed used); instances ~100%; GuardAI
- [x] **B6 — Maps/Motion/Movement/Combat** → map-wide yell/sound; UnitCondition fail-closed; SoloCraft disclosure
- [x] **B7 — Globals/Server/World** → 5 ObjectMgr tables unread; 7 server-loop gaps
- [x] **B8 — Social/economy** → clean (gaps already tracked); offline-leader handoff (dup of B7)
- [x] **B9 — Peripherals** → 0 new gaps; ledger-drift (OutdoorPvP honor closed)

## Outcome
Full symbol-level sweep done in one session. Findings + headline in `COVERAGE_GRANULAR.md`.
No follow-up batches owed. Remaining work is ACTION on findings (not more coverage):
1. Verify the highest-impact items have no alternate path (Warrior Execute, Mage Shatter, EventAI
   high-count creatures with native scripts) before sizing fixes.
2. Propose doc edits (new ledger rows: class-scripts, EventAI runtime, farsight; ledger-drift fixes).
3. Optional: `rg` every `config.rs` field for zero-reader dead knobs (cheap un-wired-feature enumerator).

## Log
- 2026-06-24: scaffold created; B1–B9 all dispatched & recorded in one session. Full sweep complete.
