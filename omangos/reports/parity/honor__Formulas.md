---
area: honor
slice: MaNGOS::Honor formulas (Formulas.h) + Player.cpp honor methods + ObjectMgr.cpp weekly maintenance
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1-F4 verified resolved 2026-08-03; F5 filed that pass — MinHonorKills is a hard const and the parsed config knob has no reader)
checked: 2026-08-03
---

# Summary
The pure rank-ladder and per-kill point math (`calculate_honor_rank` / `fill_rank_info`,
`hk_honor_at_level`, `dishonorable_kill_points`, `generate_scores`, `calculate_rp_earning`,
`calculate_rp_decay`) is a faithful, line-by-line port of `Formulas.h`; all constants
(NEGATIVE/POSITIVE/HONOR_RANK_COUNT = 4/15/19, HONORABLE/DISHONORABLE = 1/2, the BRK fractions,
the FY breakpoints, the -2500 decay floor, the 0.2*rp+0.5 decay, the halving-when-unearned) were
checked against the upstream source and match. The award/runtime wiring (racial-leader 398 un-split,
trivial-enemy-civilian dishonor, honorless-target gate, same-team gate, group split = near-member
count) is correct. Two real divergences exist in the economy: (F1) the weekly standings list is not
filtered by `MinHonorKills`, so sub-threshold characters both skew the RP breakpoints and wrongly earn
RP; and (F2) the per-kill group split is float division in Rust vs C++ integer-truncating division,
so grouped awards differ by a fractional CP. Plus minor cosmetic/precision items.

# Findings

## F1: weekly maintenance ignores MinHonorKills standing threshold [severity: major]
- C++: `ObjectMgr.cpp:3747-3762` (`LoadStandingList`) — a character is added to a team's
  `HonorStandingList` only if its weekly honorable-kill count
  `kills >= sWorld.getConfig(CONFIG_UINT32_MIN_HONOR_KILLS)` (default `MinHonorKills = 15`,
  `World.cpp:565`, `mangosd.conf.dist.in:831`). Characters below the threshold are absent from the
  list, so (a) they do not contribute to `standingList.size()` used in
  `GenerateScores`' `BRK[group] = floor(frac * size + 0.5)`, and (b) `UpdateHonor`
  (`Player.cpp:6590-6595`) finds no standing for them → `rankP = StoredHonor` → they earn 0 RP that
  week.
- Rust: `crates/world-core/src/entities.rs:3586-3604` (`load_honor_standings`) selects every
  `vanilla.character` row unconditionally; `crates/world-core/src/world.rs:7797-7813`
  (`run_honor_maintenance`) only partitions by team and feeds every `this_week_cp` into
  `generate_scores` and `calculate_rp_earning`. No `this_week_kills >= MIN_HONOR_KILLS` filter exists.
- Difference: with, e.g., 100 active players above 15 kills and 900 trivially-active players below,
  C++ builds breakpoints over `size = 100` (so BRK[1] = floor(0.858*100+0.5) = 86) while Rust builds
  them over `size = 1000` (BRK[1] = 858), shifting every FX breakpoint to a different CP cohort and
  changing the RP every ranked player earns. Separately, a player with 3 weekly kills and 600 CP
  earns 0 RP upstream but a positive RP in Rust. Concrete: a single character with 1 kill / 600 CP on
  an otherwise empty team gets `generate_scores(&[600.0])` and a non-zero `calculate_rp_earning` in
  Rust; upstream it is never in the list and stays at its stored RP.
- Suggested fix: filter the standings list (and the per-character maintenance loop) to rows with
  `this_week_kills >= MIN_HONOR_KILLS` before calling `generate_scores`; carry the config value.
- Resolution: `load_honor_standings` selected every `vanilla.character` row and the maintenance loop fed all of them into `generate_scores`. `run_honor_maintenance` (`crates/world-core/src/world.rs`) now builds the standing list with `.filter(|row| row.this_week_kills >= honor::MIN_HONOR_KILLS)` -- so `standingList.size()`, and hence every breakpoint, is the qualified cohort only -- and gates the RP earning on the same predicate (`if row.this_week_kills >= honor::MIN_HONOR_KILLS && let Some(scores)`, else `row.stored_rp` untouched), reproducing `ObjectMgr::LoadStandingList`'s `if (kills < sWorld.getConfig(CONFIG_UINT32_MIN_HONOR_KILLS)) continue` (ObjectMgr.cpp:3751-3752) and `DistributeRankPoints` looping the list only. `honor::MIN_HONOR_KILLS = 15` checked BY NUMBER against `#define HONOR_STANDING_MIN_KILL 15` (SharedDefines.h:102) and `MinHonorKills = 15` (mangosd.conf.dist.in:831). This report's worked example recomputed by hand against the new code: 100 qualified + 900 sub-threshold now gives `BRK[1] = floor(0.858 * 100 + 0.5) = 86`, not 858, and a 1-kill/600-CP character keeps its stored RP. The `MinHonorKills` value is still a hard const rather than the config knob -- filed separately as #F5, not left silent.

## F2: per-kill group split uses float division, not C++ integer truncation [severity: minor]
- C++: `Formulas.h:232-233` (`HonorableKillPoints`) — `int honor_points = int(...)` then
  `return (honor_points <= 400 ? honor_points : 400) / groupsize;`. Both operands are integral
  (`int` / `uint32`), so this is C integer division that truncates toward zero; the truncated int is
  only then promoted to the `float` return / `AddHonorCP(float)` parameter.
- Rust: `crates/world-core/src/honor.rs:191-192` — `let points = points.trunc().min(400.0);
  points / group_size as f32`. The cap is applied as an f32 truncation, then divided in f32, so the
  fractional remainder survives.
- Difference: for a 3-member group and a 400-CP kill, C++ awards `400/3 = 133` CP per member; Rust
  awards `400.0/3.0 = 133.333`. The error is at most <1 CP per award but it is observable and
  accumulates into `this_week_cp`, the dated log, and ultimately the maintenance RP earning.
- Suggested fix: truncate after the division, i.e. `(points.trunc().min(400.0) / group_size as f32).trunc()`,
  matching the C++ integer-division-then-promote order.
- Resolution: the cap was truncated but the division was not, so the fractional CP survived. `honorable_kill_points` (`crates/world-core/src/honor.rs`) now ends `let points = points.trunc().min(400.0); (points / group_size as f32).trunc()`, reproducing `(honor_points <= 400 ? honor_points : 400) / groupsize` where `int honor_points` / `uint32 groupsize` are both integral and the C division truncates before the float promotion (Formulas.h:232-233). Worked example recomputed by hand: a 400-CP kill split three ways is `(400.0 / 3.0).trunc() = 133` per member, matching C's `400 / 3 = 133` instead of the old 133.333. Pinned by `the_group_split_truncates_the_per_member_remainder` (`crates/world-core/src/honor.rs:683`), which asserts the share equals `(solo / 3.0).trunc()` and carries no fraction. Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F3: honor bar byte never uses the negative-rank scale [severity: minor]
- C++: `Player.cpp:6606-6612` (`UpdateHonor`) — `RP = uint32(GetRankPoints() ...)` truncates RP to an
  integer first, then `int8(((RP - minRP)/(maxRP - minRP)) * (positive ? 255 : -255))` and stores it
  into the `PLAYER_FIELD_BYTES2` byte. For a dishonorable (negative) standing the multiplier is `-255`,
  producing a negative `int8` that wraps into the high byte range (128..255).
- Rust: `crates/world-core/src/honor.rs:261-268` (`HonorState::rank_bar`) — always multiplies by
  `255.0` and `.clamp(0.0, 255.0) as u8`; it does not truncate `stored_rp` to an integer first and
  never takes the negative-rank `-255` branch.
- Difference: for a player at a below-zero rank the cosmetic rank-progress byte differs from upstream
  (and the missing integer pre-truncation can shift the byte by 1 at boundaries). Cosmetic only;
  affects no gameplay value.
- Suggested fix: truncate `stored_rp.abs()` to an integer before the ratio, and apply the
  `positive ? 255 : -255` sign with an `as i8 as u8` store to reproduce the wrap.
- Resolution: the bar always used the `+255` scale and never pre-truncated the RP. `HonorState::rank_bar` (`crates/world-core/src/honor.rs`) is now `let rp = self.stored_rp.abs().trunc(); let scale = if rank.positive { 255.0 } else { -255.0 }; (((rp - rank.min_rp) / span) * scale).trunc() as i32 as u8`, reproducing `RP = uint32(GetRankPoints() >= 0 ? GetRankPoints() : -GetRankPoints())` then `int8(((RP - minRP) / (maxRP - minRP)) * (positive ? 255 : -255))` and the int8-to-byte wrap (Player.cpp:6604-6612). Worked example recomputed by hand: `stored_rp = -3000` -> `calculate_honor_rank` gives slot 3 / visual -3 / `min_rp 2000` / `max_rp 5000`, so `((3000 - 2000) / 3000) * -255 = -85`, and `-85 as i32 as u8 = 171` -- identical to C++'s `int8(-85)` widened to `uint32` and stored through `SetByteValue(PLAYER_FIELD_BYTES2, 0, RP)` as low byte 171. Pinned by `the_honor_bar_uses_the_negative_scale_for_a_dishonorable_standing` (`crates/world-core/src/honor.rs:697`). Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F4: no golden byte test pins the hand-written SMSG_PVP_CREDIT layout [severity: minor]
- C++: `Player.cpp:6765-6785` (`AddHonorCP`) builds `SMSG_PVP_CREDIT` as
  `uint32(signed honor) << uint64(victim guid) << uint32(rank)` (4+8+4 = 16 bytes).
- Rust: `crates/world-core/src/world.rs:30494-30498` hand-builds the same 16 bytes
  (i32 LE honor, u64 LE guid, u32 LE rank). Correct by inspection, but no test pins it
  (`rg PVP_CREDIT` finds only world.rs).
- Difference: none observed; the layout is faithful. Risk is regression without a pin.
- Suggested fix: add a golden byte test asserting the 16-byte little-endian layout (it is not a
  movement/auth opcode, hence minor).
- Resolution: the 16 bytes were built inline in `world.rs` with nothing pinning them. They are extracted as the pure `honor::pvp_credit_body(signed_honor: i32, victim_guid: u64, victim_rank: u32)` (`crates/world-core/src/honor.rs`), called from the award path in `crates/world-core/src/world.rs`, and pinned byte-for-byte by `pvp_credit_body_serializes_signed_honor_guid_and_rank_little_endian` (`crates/world-core/src/honor.rs:718`), which asserts `-100` as `9C FF FF FF`, the u64 guid and the u32 rank all little-endian -- the 4 + 8 + 4 layout `AddHonorCP` writes as `uint32(signed honor) << uint64(victim guid) << uint32(rank)` (Player.cpp:6765-6785). Tests present by source-grep but NOT executed 2026-08-03: `cargo nextest run -p world-core` fails to compile today on an unrelated in-flight `commands::Modify` GM-command refactor (`no variant named Combat`/`SpellHaste`, missing `CombatField`/`StatKind` in `crates/world-core/src/commands.rs` + `world/gm_state.rs`), which touches nothing in this slice.

## F5: `MinHonorKills` is a hard const; the parsed config knob has no reader [severity: minor]
Filed 2026-08-03 while verifying `#F1`, which fixed the missing threshold but wired it to a constant.
- C++: the threshold is read from config on every use — `LoadStandingList` gates on
  `kills < sWorld.getConfig(CONFIG_UINT32_MIN_HONOR_KILLS)` (`ObjectMgr.cpp:3751-3752`), and the
  value comes from `setConfigMin(CONFIG_UINT32_MIN_HONOR_KILLS, "MinHonorKills",
  HONOR_STANDING_MIN_KILL, 1)` (`World.cpp:565`), whose default is `15` (`SharedDefines.h:102`,
  `mangosd.conf.dist.in:831`) and whose floor is `1`.
- Rust: `run_honor_maintenance` (`crates/world-core/src/world.rs`) gates on the hard
  `honor::MIN_HONOR_KILLS: u32 = 15` (`crates/world-core/src/honor.rs:25`). The config field
  `min_honor_kills: u32` exists and defaults to `15` (`crates/world-core/src/config.rs:129` and
  `:204`) but has **no reader anywhere in the workspace** — `rg min_honor_kills crates/ bin/ config/`
  returns only those two definition lines. Unlike `disable_water_breath`, which the config doc
  correctly marks vestigial upstream too, this key is live upstream.
- Difference: parity holds at the shipped default (both are 15). A shard that sets
  `MinHonorKills` to anything else — the classic reason being a low-population realm lowering the
  bar so anyone earns rank points — gets no effect at all: the standing list, every `GenerateScores`
  breakpoint, and every character's weekly RP earning stay computed at 15. Silent, because the
  key parses and validates fine.
- Suggested fix: thread `config.server.min_honor_kills` (clamped to a minimum of 1, per
  `setConfigMin`) into `run_honor_maintenance` in place of the const, keeping `MIN_HONOR_KILLS` as
  the documented default.
- Resolution: fixed. New `honor::qualifies_for_standing(this_week_kills, min_honor_kills)` applying
  `setConfigMin`'s floor of 1; `run_honor_maintenance` takes the config value and both gates route
  through it. `MIN_HONOR_KILLS` stays as the documented default and now backs `Config::default()`, so
  the constant and the config cannot drift apart.
- **No RED was obtainable and this is stated rather than faked:** `run_honor_maintenance` needs a
  `PgPool` and the repo has no DB test harness, so the call-site wiring itself is untested. The arm was
  deleted instead — predicate ignoring its argument and reading the const —
  `assertion failed: qualifies_for_standing(5, 5)`.

# Acknowledged divergences
- KNOWN ACCEPTED (do not fix): the repeat-kill `total_kills` falloff is an in-memory per-(killer,
  victim) `pvp_kills` counter (`world.rs:30425-30447`) instead of upstream's dated-log
  `CalculateTotalKills` (`Player.cpp:6658-6686`); relog/restart/map-transfer resets the falloff.
  Confirmed present and matches the ledger's deliberate decision.
- Idiom translations verified fine: rank-ladder `i8/u8` newtyping vs C++ `int8`/`uint8`; the manager
  singleton `sObjectMgr` standings replaced by `load_honor_standings` over `vanilla.character`; the
  `int(...)`-truncation reproduced via `.trunc()` in the inner point math; the `GetHonorStandingByPosition`
  1-indexed lookup reproduced by `cp_at(pos)`; the `CalculateRpEarning` `i==0` / span-zero defensive
  guards (`honor.rs:354-364`) are behavior-equivalent for the always-non-negative CP domain (C++ would
  index FX[-1] for CP<0, which never occurs).
- Racial-leader 398 honor is correctly NOT divided by group size (each near member gets the full 398),
  matching the creature branch of `RewardHonor` which calls `AddHonorCP(398.0, HONORABLE)` directly
  (`Player.cpp:6711-6716`); honorable player kills ARE divided by the near-member count, matching
  `RewardGroupAtKill_helper`'s `RewardHonor(pVictim, count)` (`Group.cpp:1524-1525`).
- The dishonorable-kill immediate RP subtraction (`HonorState::award` → `stored_rp = (stored_rp -
  honor).max(0.0)`, `honor.rs:231-236`) matches `AddHonorCP`'s `GetRankPoints() > honor ? ... : 0`
  no-negative-rank clamp (`Player.cpp:6759`). Minor architectural note: C++ subtracts from the live
  `GetRankPoints()` (stored + pending weekly earning) and writes that back into StoredHonor; Rust has
  no mid-week pending-earning concept (earnings are applied only at maintenance), so a DK mid-week can
  differ by the not-yet-applied earning. Not separately reported — it is an inherent consequence of
  the documented "earn only at maintenance" architecture.

# Deferred (tracked)
None — KNOWN lists only the repeat-kill-counter divergence, which is acknowledged above, not a finding.

# Ledger & tag discrepancies
- The ledger / RUST_HINT names the maintenance source as `Tools/HonorMaintenancer.cpp/.h` and
  `GenerateScores/CalculateRpEarning/CalculateRpDecay/DoMaintenance`. In this checkout (baseline
  2137d99) there is no `HonorMaintenancer.*`; the weekly maintenance lives in
  `ObjectMgr.cpp` (`LoadStandingList`, `FlushRankPoints`, `DistributeRankPoints`,
  `GetHonorStandingByPosition`), and `GenerateScores/CalculateRpEarning/CalculateRpDecay` are in
  `Formulas.h`. The Rust module doc-tag (`honor.rs:3-4`) correctly cites `Formulas.h` + Player.cpp;
  the maintenance functions' tags cite `DistributeRankPoints` (`world.rs:7811`,
  `entities.rs:3607`) which is the right symbol. Only the dispatch hint is stale; the code tags are
  accurate. Doc-only note.
- `entities.rs:3597` derives team via race bitset `matches!(row.race, 1|3|4|7)` (Human/Dwarf/
  Night Elf/Gnome) — matches the Alliance race set; the C++ uses `GetPlayerTeamByGUID`. Equivalent.

# Out of scope
- Eluna `PlayerMethods.h` honor accessors (LuaEngine/*) — Do-NOT-port (MAPPING.md). Not audited.
- BattleGround honor hooks (`BattleGround*.cpp`) — outside this slice (battlegrounds are a separate,
  not-yet-ported subsystem per the ledger).

# Coverage
- C++ symbols in slice: hk_honor_at_level, InitRankInfo, CalculateRankInfo, CalculateHonorRank,
  GenerateScores, CalculateRpEarning, CalculateRpDecay, DishonorableKillPoints, HonorableKillPoints,
  Player::UpdateHonor, Player::CalculateTotalKills, Player::RewardHonor, Player::AddHonorCP,
  Player::RewardSinglePlayerAtKill, Group::RewardGroupAtKill(_helper),
  ObjectMgr::{LoadStandingList, FlushRankPoints, DistributeRankPoints, GetHonorStandingByPosition} (19).
  Mapped via tags/inspection: 19; missing (no Rust counterpart): FlushRankPoints' kill-flush +
  cross-week catch-up loop is approximated by `finish_honor_maintenance` (prunes log, records day) —
  the multi-week-offline catch-up that re-runs each missed Thursday is not reproduced, but the ledger
  scopes maintenance as "restart-safe Thursday schedule" (single online refresh), so not flagged as a
  gap here.
- Delegated (wow_srp/gtker): none — all honor wire (SMSG_PVP_CREDIT, the PLAYER_FIELD_* update
  blocks) is hand-written; PVP_CREDIT golden test status: MISSING (F4).
- Tests run: `cargo test -p world-core honor` → 11 passed, 0 failed.
