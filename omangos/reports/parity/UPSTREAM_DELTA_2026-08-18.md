# Upstream delta parity check - 2026-08-18

## Scope

- OMaNGOS checkout: `.`.
- Core oracle checked: `../mangos-classic`.
- Core range checked: `4d42ae0bfac5b70b6c3f73a6827f57fdf27d32b2..ca0775fe352fb67a0e82dc6051f0563187d569a5`.
- Core delta size: 148 commits, 186 files, 3,225 insertions, 2,209 deletions.
- classic-db oracle checked: `../classic-db`.
- classic-db range checked: `88add8200c4ec9cb2ad7485e76d17d57abde4c4c..250a705a462c1acb457d3002359c7e0052c4dafe`.
- classic-db delta size: 2 commits, both content-only.

The user-mentioned `../mangos/classic` path was not present from this checkout. The audit used the
adjacent `../mangos-classic` checkout, which is a valid `cmangos/mangos-classic` tree.

## Machine checks

Commands were run with `RUSTC_WRAPPER=` and `SCCACHE_DISABLE=1` because the sandbox blocks `sccache`.

- `cargo run -q -p parity -- coverage --cpp-root ../mangos-classic --check`: initially failed, then passed after fixing the only constant mismatch.
  - Constants: 199 literal declarations, 175 verified, 0 mismatched.
  - Fixed mismatch: `crates/world-core/src/spells.rs` now uses `AURA_GHOST = 95`, matching upstream `SPELL_AURA_GHOST`.
  - Coverage hints: 24 expected spell effects absent by mention, 3 expected aura rows absent by mention, 27 expected client opcodes absent by mention.
- `cargo run -q -p parity -- drift`: failed.
  - 110 errors and 10 warnings across 243 reports and 1,091 ledger rows.
  - Main classes: class reports with findings outside `# Findings`, frontmatter marked `FIXED` while actionable findings lack resolutions, unledgered `CLASS_*` and `NPC_RECHECK_2026-08-07_*` findings, and several orphan rows.
- `cargo run -q -p parity -- burndown --top 30`: passed after normalizing two invalid `PARTIAL` states to `OPEN`.
  - Open queue is now 2 rows: `COVERAGE_outbound_opcodes#F1` at P0 and `COVERAGE_outbound_opcodes#F3` at P1.
- `cargo run -q -p parity -- burndown --check`: initially failed because `BURNDOWN.md` was stale; regenerated with `burndown --write`.
- `cargo test -q -p world-core solo_loot_money_sends_money_notify`: passed.

## Delta buckets

Files touched by upstream since the ledger baseline, grouped through `docs/porting/MAPPING.md`:

| Bucket | Files | Disposition |
|---|---:|---|
| Content scripts | 37 | mapped to `crates/content`; needs symbol-level port triage |
| Entities | 20 | mapped to `crates/world-core::entities` / `world`; high-priority |
| Spells | 16 | mapped to `crates/world-core::spells`, `auras`, and class scripts; high-priority |
| Maps/spawns | 11 | mapped to `world`, `maps`, spawn groups, nav/terrain edges |
| SQL/schema-data | 10 | core schema/data import review; classic-db has two content-only updates through 4837 |
| Shared infra | 9 | mostly supporting code; review only if called from gameplay path |
| Server/DBC/session | 7 | mapped to `dbc`, session, auth/wire paths |
| Battlegrounds | 7 | mapped to `bg_*` and `world/battlegrounds.rs` |
| BaseAI/EventAI/PlayerAI | 10 | mapped to `ai`, charm AI, and PetAI paths |
| Chat/GM commands | 4 | mapped to `chat`, admin/debug surfaces |
| Loot | 2 | mapped to `loot` / raw outbound packets |
| DBScripts | 2 | mapped to `ai` script interpreter |
| World lifecycle/state | 2 | mapped to `world` / state services |
| Do-not-port or deferred | 25 | CI, PlayerBot module, Anticheat, extractor, mangosd console/infra, third-party dependency |

The range has 132 commits touching mapped gameplay/data paths and 14 commits touching only clear
do-not-port or infrastructure surfaces. Some commits have old author dates because this is a graph
range, not a date filter.

## Ported from this queue

| Commit | Area | Rust change |
|---|---|---|
| `cbb8fb6f3` | Loot | `Loot::SendGold` parity: solo `CMSG_LOOT_MONEY` now sends `SMSG_LOOT_MONEY_NOTIFY` after crediting coin, covered by `solo_loot_money_sends_money_notify`. |

## First triage queue

Prioritize these remaining upstream commits before trying to bump any `UPSTREAM_SYNC.md` row:

| Commit | Area | Why it matters |
|---|---|---|
| `c7066dbd2` / `ca0775fe3` | Molten Core spell script | Fire Blossom target selection changed and then had its LOS check corrected. Map to `crates/content` Molten Core scripts and `spell_script_target` behavior. |
| `1408d4163`, `080084ef0`, `14fe6a306`, `f8ce5c311` | PetAI | Autocast, self-cast, pet spell-list, and special-script safeguards; map to pet AI and pet spell-list logic. |
| `1c599aac4`, `aa7ddd2d9`..`48275eca6` | GameObject use | Summoning ritual owner safety and `CanUseNow` gate expansion; map to gameobject use/session handlers. |
| `7f98ba0f0` | Chat/SQL | `gobject near` crash and dyngo link backport, plus `z2837` SQL. Map to GM command surface and schema/import review. |
| `10942d91a`, `3fd1087c5`, `f1d8112d0` | DBScripts | `SCRIPT_COMMAND_MOVE_TO` flag/travel-speed changes and spawn-group command. Map to `ScriptMgr` interpreter semantics. |
| `9c4fb5556`, `101a87e2a` | Creature stats / CLS | AP with damage multiplier and CLS formulae. The classic-db schema side is already at `88add820`, but core runtime math still needs comparison. |
| `3b08b4d55`, `ead2f062b`, `9ba2ca458` | Movement/charm packets | Charm/possess movement packet delivery and visibility broadcast behavior; map to movement relay and `MapState` fan-out. |
| `7937b5450`, `7d7ed27ad` | Outbound spell packet | `SMSG_SPELL_UPDATE_CHAIN_TARGETS` evidence changed upstream; already listed as genuinely open in `COVERAGE_outbound_opcodes#F1/#F3`. |
| `2d55ee392`, `aa09222a` | Battlegrounds | WSG flag carrier HUD and AV honor reward fixes; compare against `bg_wsg` and `bg_av`. |

## Notes

- Do not bump any core `docs/porting/UPSTREAM_SYNC.md` subsystem from this audit alone. No core
  subsystem was proven fully synced through `ca0775fe`.
- The existing parity CLI coverage mode is a mention audit, not dispatch proof. The constant mismatch
  was a proof-level finding and is now fixed; the absent rows are triage seeds.
- `cbb8fb6f3` is carried without bumping the Loot row wholesale: only `Loot::SendGold`'s solo notify
  delta was proven in this pass.
- The two `PARTIAL` ledger states were invalid for the parser and are now represented as `OPEN`,
  preserving the existing evidence and notes.
- `classic-db` is synced through `250a705`: `4836_badlands.sql` and `4837_mangos_string_near.sql`
  touch existing imported content tables only, so no schema migration is needed.
