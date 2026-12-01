---
unit: BattleGroundAB.cpp — Arathi Basin (node capture)
area: bg (BattleGrounds)
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1 resolved 2026-08-01; F2 is a recorded non-divergence, left open in the ledger)
generated: 2026-06-18
---

# Summary
`crates/world-core/src/bg_ab.rs` (the `ArathiBasin` rules engine) plus its engine wiring in
`crates/world-core/src/world.rs` (the `ab_*` / `apply_ab_events` methods) is a faithful port of
`BattleGroundAB.cpp` + `BattleGroundAB.h`. Baseline SHA confirmed equal. The five-node
NEUTRAL→CONTESTED→OCCUPIED machine, the 60s capture timer, the 3s banner delay, `_NodeOccupied` /
`_NodeDeOccupied` base-count bookkeeping, the resource accrual scaled by held nodes
(`abTickIntervals`/`abTickPoints` reproduced exactly), the win at 2000, the 1800 near-victory warning,
honor (`GetBonusHonorFromKill(1)`) and reputation (509/510, +10) ticks, the 4/5-base quest casts
(24061/24064), the assault/defend/capture/claim/near-victory sounds, the worldstate field ids, the
exit area-triggers (3948/3949), and the match-end port-out all match. All constants
(worldstate ids 1776/1777/1778/1779/1780/1955, the per-node icon/state ids, sounds, spells, rep
factions, timers, scores) were opened in `BattleGroundAB.h` and compared by value — every one matches.
The `<` vs `<=` tick-fire boundary and the reputation-before-honor-before-near-victory ordering are
preserved. Six unit tests pass. The only divergences are subsystem-wide and minor: weekend BG bonus
rates are not implemented (no holiday calendar), and the `GraveyardLink` event is a no-op (graveyard
ownership is instead computed live).

# Findings
## F1: Weekend BG honor/reputation intervals not applied [severity: minor]
- C++: `BattleGroundAB.cpp:411-413` (`Reset`) — `m_honorTicks`/`m_reputationTics` take the weekend
  values (`BG_AB_WEEKEND_HONOR_INTERVAL`=160 / `BG_AB_WEEKEND_REPUTATION_INTERVAL`=120) when
  `BattleGroundMgr::IsBgWeekend(GetTypeId())`, else the normal 260/160.
- Rust: `crates/world-core/src/bg_ab.rs:340-341` — `ArathiBasin::default` hardcodes
  `NORMAL_HONOR_INTERVAL` (260) / `NORMAL_REPUTATION_INTERVAL` (160). The constants
  `BG_AB_WEEKEND_*` are not ported and no `IsBgWeekend` mechanism exists anywhere in `world-core`
  (`rg IsBgWeekend|BgWeekend|weekend` finds only an AV comment).
- Difference: during a Call-to-Arms weekend for AB, the C++ pays honor every 160 resources and
  reputation every 120; the Rust port always uses 260/160. Observable only on the holiday weekend:
  players earn honor/rep at the off-weekend rate. Concrete: hold 5 nodes a full match on the AB
  weekend — C++ matures ~1.6× as many honor ticks as the Rust port.
- This is a battleground-subsystem-wide gap (the holiday/Call-to-Arms calendar is unimplemented),
  not AB-specific. Suggested fix: thread a `bg_weekend: bool` into `ArathiBasin::new` once the
  BG-holiday calendar lands; until then, ledger it as a known BG gap.
- The finding's "no `IsBgWeekend` mechanism exists" premise was stale at fix time:
  `crates/world-core/src/game_events.rs:275` `is_active_holiday` already existed, so this was a
  lookup, not a subsystem. Measured against the live DB (not estimated):
  `select entry, holiday, occurence, length from vanilla.game_event where holiday in (283,284,285)`
  returns 18/283, 19/284, 20/285, each `occurence` 30240 min with `length` 6240 min, and
  `vanilla.game_event_time` gives each a window open to 2030 — **20.6 % of wall-clock time per
  battleground**.
- Resolution: FIXED — `bg_ab::WEEKEND_HONOR_INTERVAL` 160 / `WEEKEND_REPUTATION_INTERVAL` 120 and
  `ArathiBasin::set_weekend` (crates/world-core/src/bg_ab.rs:33-38, :359-377); the holiday is
  resolved once per match and pushed into the rules engine on the instance's first tick, the
  counterpart of upstream reading it in `Reset`
  (`BgShared.weekend` crates/world-core/src/world/battlegrounds.rs:183-189, latched at :250-260,
  `bg_weekend_holiday` / `is_bg_weekend` at :835-852, holiday ids 283/284/285 at
  crates/world-core/src/world/battlegrounds.rs:3167-3172). Pinned by
  `bg_ab::tests::call_to_arms_weekend_matures_honor_and_reputation_ticks_sooner` and
  `world::battlegrounds::tests::each_battleground_maps_to_its_call_to_arms_holiday`.

Fail-first transcript (RED, before the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg_ab)'
error[E0599]: no method named `set_weekend` found for struct `bg_ab::ArathiBasin` in the current scope
   --> crates/world-core/src/bg_ab.rs:798:12
798 |         ab.set_weekend(weekend);
    |            ^^^^^^^^^^^ method not found in `bg_ab::ArathiBasin`
error[E0432]: unresolved imports ... no `WEEKEND_HONOR_INTERVAL` in `bg_ab` ...
```

Green (after the fix):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(bg_ab)'
        PASS [   0.003s] (7/7) world-core bg_ab::tests::call_to_arms_weekend_matures_honor_and_reputation_ticks_sooner
     Summary [   0.004s] 7 tests run: 7 passed, 1200 skipped
```

## F2: `GraveyardLink` event is a no-op; graveyard ownership computed live instead [severity: minor]
- C++: `BattleGroundAB.cpp:252, 348, 429` + `ProcessNodeCapture` — `SetGraveYardLinkTeam` relinks
  each node's graveyard to the capturing team on capture, and to `TEAM_INVALID` on loss/reset.
- Rust: `crates/world-core/src/world.rs:38912` — `AbEvent::GraveyardLink { .. } => {}` is an explicit
  no-op. Ownership is instead derived on demand in `ab_owned_graveyards`
  (`crates/world-core/src/world.rs:37726-37745`), which filters `Node::ALL` by current
  `Occupied(team)` status to route spirit-release.
- Difference: none observable for spirit-healer routing — the live computation yields the same set the
  C++ link table would. The structural translation (live derivation vs a mutated link table) is a
  documented BG approach and preserves the player-visible behavior (you release to your team's nearest
  held node). Recorded for completeness; not a behavioral divergence.

# Ledger & tag discrepancies
- The `apply_ab_events` doc comment (`crates/world-core/src/world.rs:38798-38801`) still claims the
  "banner gameobject colour-swap and the sound/chat/reputation/quest/graveyard side effects are owned
  by the next slice (the controller already emits them)" — but the body now handles `BannerSwap`,
  all sounds, chat, `ReputationTick`, and `QuestReward` inline. The comment is stale (under-claims what
  is implemented). Doc-only; no code impact.
- All provenance constants verified against `BattleGroundAB.h` by value: worldstate ids, the per-node
  icon/state quintuples in `node_visual_world_state` (1842/1767/1768/1769/1770 stables,
  1846/1782/1783/1784/1785 blacksmith, 1845/1772/1773/1774/1775 farm, 1844/1792/1793/1794/1795 lumber,
  1843/1787/1788/1789/1790 mine), sounds (8192/8173/8213/8212/8174/8457/8456), spells (24061/24064),
  rep factions (509/510, +10), timers (60000/3000), scores (1800/2000), tick tables
  `{0,12000,9000,6000,3000,1000}` / `{0,10,10,10,10,30}`, exit triggers (3948/3949). No mismatches.

# Untestable
None. The rules engine is fully unit-tested (`cargo test -p world-core --lib bg_ab` → 6 passed); the
engine wiring (sounds/chat/honor/rep/port-out) is exercised through the two-client BG harness noted in
the BattleGrounds progress memory. No golden wire test is required for this slice (it routes through
already-pinned `SMSG_PLAY_SOUND` / `SMSG_MESSAGECHAT` / world-state opcodes).
