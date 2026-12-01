---
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
generated: 2026-06-20
mangos_rs_head: 29131c0603c829d14979635316315239dd633fdd
cpp_root: ../mangos-classic (verified @ 2137d99)
scope: whole upstream src/ tree — classification only (behaviour is /parity-sweep's job)
---

# Headline numbers

Upstream `src/` total: **706,067 loc** (`.cpp` + `.h`). The upstream reference is unchanged from the
2026-06-18 run (same SHA `2137d99`). The OMaNGOS side has advanced (`d3dcf05` → `29131c06`):
the three areas the last run flagged as *not started / untracked* (`game/Accounts`,
`game/AI/PlayerAI`, `game/Reputation`) have all since acquired `upstream:` provenance tags and are
now partially ported. One genuinely-untracked surface surfaced this run: two `game/Tools` files
(`PlayerDump`, `CharacterDatabaseCleaner`) the prior run had silently folded into the XP/honor rows.

| Bucket | Loc | % of tree | Notes |
|---|---:|---:|---|
| **Excluded** (Do-NOT-port / n/a) | ~362,825 | 51.4% | LuaEngine + PlayerBots dominate (see below) |
| **Ported / partial** (tracked) | ~342,305 | 48.5% | the entire portable subsystem surface is in the ledger; includes `Reputation` (ported, but doc-untracked — needs a row) |
| **Not started** (tracked) | ~0 | 0.0% | the ledger's "Untracked peripherals" row is now stale — both its areas advanced to *partial* |
| **Untracked** (in no doc) | ~937 functional | 0.13% | `game/Tools/PlayerDump.*` + `CharacterDatabaseCleaner.*` — GM/DB-maintenance tooling, never classified |

> Numbers are line-count classifications, not behavioural coverage. "Partial" means a Rust
> counterpart exists and carries provenance — not that every C++ symbol is faithful. `/parity-sweep`
> owns faithfulness.

## Excluded breakdown (Do-NOT-port, per MAPPING.md)

| Area | Loc | Disposition |
|---|---:|---|
| `game/LuaEngine/*` | 102,995 | Replaced by the WASM mod layer (ADR 0007) |
| `src/modules/*` (PlayerBots + ahbot) | 228,670 | PlayerBots — separate Rust project |
| `game/PlayerBot/*` | 18,712 | PlayerBots — separate Rust project |
| `game/Anticheat/*` | 7,236 | Rewritten in Rust later; absent until then |
| `mangosd` SOAP (`soap*`, `MaNGOSsoap.*`) | ~3,500 | Omitted — gRPC admin replaces it |
| `mangosd/RASocket.*` | 286 | Omitted — gRPC admin replaces it |
| `mangosd/CliRunnable.cpp` | 674 | In-process REPL — replaced by the gRPC admin control plane (headless servers) |
| `game/AuctionHouseBot/*` | 752 | AHBot — rewritten in Rust later |
| **Total** | **~362,825** | |

# UNTRACKED areas (not in any doc — propose: port, defer, or Do-NOT-port)

| Path | Lines | What it is | Suggested disposition |
|---|---:|---|---|
| `game/Tools/PlayerDump.{cpp,h}` | 781 | The `.pdump write` / `.pdump load` GM command — serialises a character (and all its `character_*` rows) to a portable SQL dump and reloads it under a new GUID/account. | **Defer (named).** A GM migration tool, not gameplay. The gRPC admin control plane is the natural home; add a deferral note rather than a ledger row. |
| `game/Tools/CharacterDatabaseCleaner.{cpp,h}` | 152 | Startup sweep that drops orphaned `character_*` rows (spells/talents/skills/etc.) no longer backed by valid DBC ids, gated by a `cleanup_flags` bitmask. | **Defer (named)** or fold into a DB migration / `dbtool` maintenance subcommand. Low value pre-launch. |

Everything else in `src/` maps to a Do-NOT-port row, a ledger row, or a MAPPING subsystem row.
`game/Tools/Language.h` (1,120 loc) is **idiom-replaced**, not missing — `LANG_*` strings are
hardcoded English at their call sites (31 in `world.rs` alone); only the localisation *table* is
absent, matching the BG-announcement decision already recorded in the ledger.

# Reclassified since the last run (were "not started" / untracked → now partial)

These three carried `0 / not-started / doc-gap` in the 2026-06-18 COVERAGE; they now have Rust
counterparts and should move in the docs.

| Area | Loc | C++ symbols now tagged in Rust | Rust location | Remaining surface |
|---|---:|---|---|---|
| `game/Accounts/AccountMgr.*` | 354 | `CreateAccount`, `DeleteAccount`, `ChangePassword` (realmd admin); `CheckPassword`/`CalculateShaPassHash` → SRP via `wow_srp`; `GetSecurity`/`GetFlags`/`GetId`/`GetName`/`GetCharactersCount` (session + char-create gates) | `bin/realmd/src/admin/db.rs`, `crates/auth`, `bin/vanilla-world-server::server` | `ChangeUsername`, `normalizeString` edge cases — minor. → **partial** |
| `game/AI/PlayerAI/*` (`PlayerAI`, `CharmAI`) | 412 | `PlayerAI::ExecuteSpells` seeded by the per-class `CharmAI` constructor (charmed player casts its class spells at the controller's target) | `crates/world-core::world` | `JustGotCharmed`, `RequestFollow`, `AttackClosestEnemy`, `EnterEvadeMode` — the autonomous charmed-player driver lives in the unmerged `m7/pet-charm` worktree. → **partial**, owner = m7 |
| `game/Reputation/ReputationMgr.*` | 670 | `ModifyReputation`+`SendState`, `SetOneFactionReputation`, `ReputationToRank`, `GetBaseReputation`, `SaveToDB`, `SendInitialReputations`, at-war flag | `crates/world-core::{world,session,entities,conditions}`, `crates/dbc` | `ApplyForceReaction`/`SendForceReactions`, `SetInactive`, `SetVisible`/`SendVisible` — verify in /parity-sweep. → **ported, but no ledger row (doc gap)** |

# Partial rows: untracked surface

No partial ledger row has an *unaccounted* symbol surface this run. Every large partial row
(`Entities`, `Spells`, `AI`, `Maps`, `ScriptDevAI`, `Chat`) carries a "Missing — owners" note or a
named task id, and the only symbols without provenance map to the two untracked `Tools` files above
or to intentionally-idiom-replaced infra (`Language.h`, SOAP/RA/CLI). The previously-open M4I tail
items are tracked in `M4I_AUDIT.md` and `reports/parity/INDEX.md`, not here.

# Not-started rows, sized

The ledger's **"Untracked peripherals (not started)"** row (`game/Accounts/*`, `game/AI/PlayerAI/*`)
is now **stale**: both areas advanced to *partial* (see the reclassification table). After it is
split/retired there are **no** not-started rows — the entire portable surface is ported or partial.

# Proposed doc edits (for human review — do not apply mechanically)

**`UPSTREAM_SYNC.md`:**

1. **Retire** the `Untracked peripherals (not started)` row. Replace with two real rows:
   - `Accounts (account mgmt) | bin/realmd::admin, crates/auth, bin/vanilla-world-server::server | game/Accounts/AccountMgr.* | 2137d99 | partial (CreateAccount/DeleteAccount/ChangePassword via the gRPC admin plane; CheckPassword via wow_srp; security/flags/char-count lookups wired)`
   - `Charmed-player AI | crates/world-core::world | game/AI/PlayerAI/{PlayerAI,CharmAI}.* | 2137d99 | partial (CharmAI per-class ExecuteSpells ported; follow/evade/attack-closest autonomous driver in the m7/pet-charm worktree)`
2. **Add** a `Reputation` row:
   - `Reputation | crates/world-core::{world,session,entities,conditions}, crates/dbc | game/Reputation/ReputationMgr.* | 2137d99 | partial (modify/rank/at-war/initial-send/persist wired; force-reactions + inactive/visible flags unverified)`
3. **Add** a named-deferral note for `game/Tools/PlayerDump.*` and `CharacterDatabaseCleaner.*`
   (GM/DB maintenance tooling; candidates for the admin control plane / a `dbtool` subcommand).

**`MAPPING.md`:**

4. Add a subsystem row: `game/Reputation/ReputationMgr.* | crates/world-core::world (+ session/entities/conditions) | Faction standing, at-war, force-reactions`.
5. Optionally note under "Do NOT port" (or as a deferral) that `MaNGOSsoap`/`RASocket`/`CliRunnable`
   *and* `PlayerDump`/`CharacterDatabaseCleaner` are superseded by the gRPC admin control plane.
