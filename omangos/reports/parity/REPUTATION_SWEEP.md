---
area: game/Reputation (+ Player::RewardReputation/CalculateReputationGain, ObjectMgr rep loaders)
slice: ReputationMgr.cpp (ReputationToRank, SetReputation/SetOneFactionReputation, SetAtWar/Visible/Inactive, SendState), Player.cpp (CalculateReputationGain, RewardReputation kill+quest, ReputationChanged)
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-21
---

# Summary
The reputation port (in `crates/world-core/src/world.rs`, with the rank function in
`conditions.rs`) is faithful on the load-bearing math: the rank-banding thresholds, the
[-42000, 42999] clamp, base+earned split, the at-war auto-toggle on hostile/neutral crossings,
the peace-forced / invisible / hidden guards, the SMSG_SET_FACTION_STANDING / _VISIBLE /
_FORCED_REACTIONS wire layouts, the kill-rep low-level taper, the quest-rep over-level decline,
and the team-award half-share are all byte/branch-accurate against the oracle. Three behavioral
gaps remain: (1) reputation **spillover** (`reputation_spillover_template`) is entirely unmodeled
— a DB table exists but nothing reads it; (2) **aura-driven reputation-gain bonuses**
(`SPELL_AURA_MOD_REPUTATION_GAIN` 156, `MOD_FACTION_REPUTATION_GAIN` 190 — the "10% rep" /
Diplomacy effects) are not applied to kill or quest gains; (3) a **rep-objective quest** does not
auto-complete when standing crosses its threshold (no `ReputationChanged` recompute hook), and the
threshold check compares earned-only standing rather than base+earned. None are rate-gated; all are
ACTIVE at default config.

# Findings

## F1: Reputation spillover to related factions is not modeled [severity: major]
- C++: ReputationMgr.cpp:269-299 (`SetReputation` / spillover loop) + Player.cpp:6506-6509
  (`RewardReputation(Quest)` passes the per-index `noSpillover` mask). For each faction with a
  `reputation_spillover_template` row, if the player's rank in the related faction is ≤ the
  template's `faction_rank[i]`, it adds `standing * faction_rate[i]` to that related faction
  (e.g. gaining rep with a sub-faction spills a fraction onto its parent).
- Rust: MISSING. Searched `upstream:.*spillover`, `RepSpillover`, `reputation_spillover` — the only
  hit is the DB table `vanilla.reputation_spillover_template`
  (crates/db/migrations/vanilla/0001_initial_schema.sql:2443) and the quest column
  `reputationspillovermask` (line 2372); neither is loaded or consulted.
  `modify_reputation` (world.rs:38005) applies only to the single named faction.
- Difference: Killing a creature / completing a quest that grants rep to faction X with a spillover
  template grants 0 rep to the related factions the client and oracle would credit. Concrete: in
  vanilla the Steamwheedle Cartel spillover rows mean gaining rep with Booty Bay also moves Gadgetzan/
  Everlook/Ratchet — the Rust port moves only Booty Bay.
- Suggested fix: Load `reputation_spillover_template` into a read-only store and, in
  `modify_reputation` (before the main faction update, mirroring `SetReputation`), apply each
  `standing * rate[i]` to related factions gated by the player's rank ≤ `rank[i]`; honor the quest
  per-index `noSpillover` mask in the quest reward loop (world.rs:45551).
- Resolution: done as suggested (`5c4477f7`), re-verified 2026-08-02. `ReputationSpilloverStore`
  (`crates/world-core/src/world/reputation_state.rs:170-199`) SELECTs all thirteen
  `reputation_spillover_template` columns into a `HashMap<u32, [SpilloverTarget; 4]>`, loaded once at
  startup (`crates/world-core/src/world.rs:11245-11258`) and threaded onto the map task.
  `modify_reputation` (`world.rs:47033-47036`) is now
  `self.apply_reputation_spillover(...); self.set_one_faction_reputation(...);`, matching
  `SetReputation`'s spillover loop feeding `SetOneFactionReputation`; the loop itself
  (`world.rs:47047-47063`) skips a zero target faction, skips one where
  `self.reputation_rank(player_guid, target.faction) > target.max_rank`, and applies
  `(delta as f32 * target.rate) as i32` through the NON-spilling
  `set_one_faction_reputation`, so a spill never recurses. The quest per-index mask is honoured at
  the reward loop: `if template.reputation_spillover_mask & (1 << index) != 0 { set_one_faction... }
  else { modify_reputation... }` (`crates/world-core/src/world/questgiver_ops.rs:666-671`), fed by
  `QuestTemplate::reputation_spillover_mask` loaded from `quest_template.reputationspillovermask`
  (`crates/world-core/src/quests.rs:101-104`, `:417`, `:469`). WIRE NOTE, unchanged: each spilled
  faction gets its own `SMSG_SET_FACTION_STANDING` where the reference batches them into one packet;
  the resulting client standings are identical.

## F2: Aura reputation-gain bonus (MOD_REPUTATION_GAIN / faction-specific) not applied [severity: major]
- C++: Player.cpp:6366-6376 (`CalculateReputationGain`). `repMod =
  GetTotalAuraModifier(SPELL_AURA_MOD_REPUTATION_GAIN)` (aura 156), plus for kills
  `GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_FACTION_REPUTATION_GAIN, faction)` (aura 190);
  `percent += rep>0 ? repMod : -repMod` BEFORE the level taper. This is the "+10% reputation"
  family (e.g. the human Diplomacy racial spell 20599, holiday/WCB rep buffs).
- Rust: `kill_reputation_gain` (world.rs:55809) and `quest_reputation_gain` (world.rs:55900) take
  only `(rep, level, rate, low_level_rate)` — no aura term. Auras 156/190 are absent from
  `auras.rs` (grep for 156/190/`reputation` in auras.rs returns no handler). Comment at
  world.rs:55801 acknowledges "no reputation-gain auras".
- Difference: A human with Diplomacy active gains exactly the base reputation instead of +10%.
  Concrete: a 100-rep quest turn-in that should yield 110 with Diplomacy yields 100.
- Suggested fix: Sum the active `MOD_REPUTATION_GAIN` (and, for kills, faction-matched
  `MOD_FACTION_REPUTATION_GAIN`) aura amounts into a percentage and fold it into the gain helpers
  as `percent += rep>0 ? mod : -mod` before the level taper, matching the oracle ordering.
- Resolution: done (`97f5c8eb`), re-verified 2026-08-02, as an equivalent multiplicative factor
  rather than the additive `percent +=` the suggestion names. `AuraState::reputation_gain_aura_pct`
  (`crates/world-core/src/world/aura_state.rs:257-274`) sums
  `modifier_total(player, AURA_MOD_REPUTATION_GAIN, 0)` and, only when `kill` is true, the
  faction-keyed `modifier_total(player, AURA_MOD_FACTION_REPUTATION_GAIN, faction)` — the same
  kill-only restriction as Player.cpp:6373-6374. `reputation_aura_factor`
  (`crates/world-core/src/world/reputation_state.rs:92-94`) is
  `1.0 + (if rep > 0 { rep_mod } else { -rep_mod }) / 100.0`, and every gain helper multiplies by it:
  `kill_reputation_gain` (`reputation_state.rs:86`), `quest_reputation_gain`
  (`reputation_state.rs:324`) and `spell_reputation_gain` (`reputation_state.rs:347`).
  ALGEBRA CHECKED, NOT ASSUMED: upstream computes `percent = 100 + repMod`, then `percent *= taper`,
  then `percent *= repRate`, then `RATE_GAIN * rep * percent / 100` — which is
  `RATE * rep * taper * repRate * (1 + repMod/100)`, exactly the port's product. The one place the
  two can differ is upstream's `if (percent <= 0.0f) return 0` guard, which sits AFTER `repMod` is
  folded in while the port's sits before it: a `repMod <= -100` aura would return 0 upstream and a
  non-zero (sign-flipped) value here. No 1.12 spell carries such a modifier, so this is unreachable
  on vanilla data. Confirmed live at the time of the fix: `apply_known_passives` casts Diplomacy on
  login, so this was an ACTIVE divergence, not a dormant one.

## F3: Rep-objective quests don't auto-complete on rep change; threshold check ignores base standing [severity: minor]
- C++: Player.cpp:13881-13907 (`ReputationChanged`) is invoked from
  ReputationMgr.cpp:351 (`SetOneFactionReputation` → `m_player->ReputationChanged`). It walks the
  quest log and `CompleteQuest`/`IncompleteQuest`s any quest whose `RepObjectiveFaction` matches,
  comparing `GetReputation(factionEntry)` (= base + earned) to `RepObjectiveValue`.
- Rust: `modify_reputation` (world.rs:38005-38061) never re-runs quest completion;
  `quest_completion_update` is only called from item/explore/kill paths (world.rs:45812/45842/45863).
  Separately the rep-objective gate in the completion check (world.rs:45898-45904) compares
  `player.reputations.get(faction)` — the EARNED standing only — against `rep_objective_value`,
  omitting the DBC base (`GetReputation` = base + earned).
- Difference: A "reach standing X with faction Y" quest stays INCOMPLETE after the player crosses
  the threshold via a kill/quest reward, until some unrelated quest-state event re-triggers the
  recompute. For a faction with non-zero base standing (own-race factions start at 3000), the
  earned-only comparison further mis-judges the threshold by the base amount.
- Suggested fix: Have `modify_reputation` call `quest_completion_update` for every in-log quest
  whose `rep_objective_faction` matches the changed faction (and also handle the
  COMPLETE→INCOMPLETE downgrade), and compare `base + earned` (reuse the same
  `faction_base_standing` lookup `reputation_rank` already uses) rather than earned alone.
- Resolution: both halves done as suggested (`12b8afd9`), re-verified 2026-08-02. The hook hangs off
  `set_one_faction_reputation`, not `modify_reputation`, which is where the reference puts it:
  `self.reputation_changed(player_guid, faction);` (`crates/world-core/src/world.rs:47128`) mirrors
  `ReputationMgr::SetOneFactionReputation` calling `Player::ReputationChanged`, and so it also fires
  for a spilled faction. `reputation_changed` (`world.rs:47134-47154`) collects every quest-log index
  whose template's `rep_objective_faction == faction` and runs `quest_completion_update` on each;
  that helper writes COMPLETE or INCOMPLETE from the recomputed `met`, so the downgrade direction is
  covered too. The gate itself now reads the total: `let base =
  self.sim.dbc.faction_base_standing(faction, player.race, player.class); let earned =
  player.reputations.get(&faction)...; base + earned >= template.rep_objective_value`
  (`world.rs:53629-53637`) — the same `faction_base_standing` lookup `reputation_rank` uses,
  matching `GetReputation`.

# Acknowledged divergences
- Per-faction `RepRewardRate` (`creature_rate`/`quest_rate`/`spell_rate`, Player.cpp:6419-6440) is
  not modeled — comment at world.rs:55800 notes it. At default data no `reputation_reward_rate` rows
  ship, so this is DORMANT (a 0.0 rate would disable a faction's gain; absent the table, gains are
  ungated, matching stock data). Noted, not a finding.
- `GetReputationPriceDiscount`'s honor/PvP-rank second tier (visualRank ≥ 3) IS wired
  (world.rs:37985-37995) via the honor subsystem — better than the "dormant" comment claims; matches
  oracle Player.cpp behavior.
- SMSG_SET_FACTION_STANDING batching: oracle `SendState` (ReputationMgr.cpp:169-198) folds all dirty
  factions into one packet with an incremented count; the Rust port sends count=1 per faction. Since
  spillover (the only multi-faction-per-op case) is unmodeled, this is observationally equivalent —
  same standing values reach the client. Idiom, not a finding.
- Rank thresholds: `conditions::reputation_rank` THRESHOLDS `[-6000,-3000,0,3000,9000,21000,42000]`
  exactly reproduce the oracle `PointsInRank {36000,3000,3000,3000,6000,12000,21000,1000}` +
  `Reputation_Cap 42999` algorithm (ReputationMgr.cpp:28-40). VERIFIED by recomputation.
- Clamp constants REPUTATION_BOTTOM=-42000 / REPUTATION_CAP=42999 match
  `Reputation_Bottom`/`Reputation_Cap` (ReputationMgr.h:67-68). VERIFIED.
- FACTION_FLAG bits, ReputationRank enum (HATED 0 … EXALTED 7), at-war auto-toggle conditions
  (`rankNew<UNFRIENDLY && rankNew<rankOld && rankOld>HOSTILE` → tick; mirror → untick),
  peace-forced lock (reads EARNED standing per oracle line 419), invisible/hidden guards on
  SetAtWar/SetInactive/SetVisible: all match (ReputationMgr.cpp:340-512, .h:29-35).
- Kill-rep taper and quest-rep decline: the `100/percent` oracle scale is correctly expressed as the
  1.0-scale fraction; trivial-kill gate reuses `is_trivial_level`/`green_range`; quest over-level
  uses `questLevel+5` threshold with the 0.2 floor; `Rate.Reputation.Gain` folded into the single
  truncation. Team-award half-share `donerep/2` to the parent faction, ungated by the main cap,
  matches (Player.cpp:6446-6491; world.rs:38404-38429, 55809, 55900). VERIFIED.
- On-kill: pet/guardian/totem IsNoReputation skip, team-dependent faction1=Alliance/faction2=Horde,
  `reputation_max_cap` rank gate, full (un-split) reward to each at-corpse groupmate — all match.

# Deferred (tracked)
None. The UPSTREAM_SYNC.md Reputation/world-core surface claims reputation as ported (baseline
2137d99) and does not list spillover/aura-rep/rep-objective-recompute under a "Missing — owners"
note. F1–F3 are therefore untracked gaps, not deferred items.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md treats `Rate.Reputation.{Gain,LowLevel.Kill,LowLevel.Quest}` as wired (true) but
  the Reputation gameplay surface has no "Missing — owners" note recording the spillover /
  aura-rep-gain / rep-objective-recompute gaps. The completeness implied by "ported" overstates the
  port; F1–F3 should be recorded as known gaps.
- The `reputation_price_discount` doc comment (world.rs:37965-37969) says the PvP-rank tier "is
  dormant ... `visualRank` is always 0" but the code below it (37985-37995) actually consults
  `player.honor.rank().visual_rank`. The comment is stale; the tier is live. Doc fix only.

# Out of scope
- Eluna `OnReputationChange` (ReputationMgr.cpp:274-278): the Rust port fires an equivalent
  `PendingPluginEvent::ReputationChange` (world.rs:38048-38054) for the WASM plugin layer — the
  Eluna hook itself is a Do-NOT-port item, the plugin event is the sanctioned parity translation.

# Coverage
- C++ symbols in slice: ReputationToRank, GetBaseReputation, GetReputation, GetRank, IsAtWar,
  SetReputation, SetOneFactionReputation, SetVisible(x3), SetAtWar(x2), SetInactive(x2),
  SendState, SendInitialReputations, SendForceReactions, CalculateReputationGain,
  RewardReputation(Creature), RewardReputation(Quest), ReputationChanged — 18 symbols.
  Mapped via tags/structure: 15. Behaviorally divergent/missing: 3 (spillover, aura-rep-gain,
  rep-objective recompute+base).
- Delegated (wow_srp/gtker): SMSG_INITIALIZE_FACTIONS uses the typed crate
  (`FactionInitializer`/`FactionFlag`, session.rs:111); SMSG_SET_FACTION_STANDING / _VISIBLE /
  _FORCED_REACTIONS are hand-built raw (world.rs:38006, 38193, 38282) because the typed crate writes
  dbc ids where the wire carries reputation-list indices — the hand-written bodies were verified
  field-for-field against ReputationMgr.cpp:169-198/240-244/155-166. No golden byte test pins these
  raw bodies (minor gap — non-movement/non-auth wire).
- Tests run: none available (no TEST_CMD supplied; no reputation golden test located).

---

## Fix history (2026-06-21)

HISTORICAL. Each claim below was re-verified against today's tree on 2026-08-02 and moved into the
matching finding's own `- Resolution:` bullet with current `file:line`; the reputation helpers have
since moved out of `world.rs` into `world/reputation_state.rs`.

- **F2 (reputation-gain aura)** — FIXED `97f5c8eb`. `World::reputation_gain_aura_pct` sums
  `MOD_REPUTATION_GAIN` (156) + the kill-only faction `MOD_FACTION_REPUTATION_GAIN` (190); folded
  into both gain helpers via `reputation_aura_factor`. Confirmed live: `apply_known_passives` casts
  Diplomacy on login, so this was an active divergence.
- **F1 (spillover)** — FIXED `5c4477f7`. Loads `reputation_spillover_template`; `modify_reputation`
  now spills `delta * rate` onto related factions (rank-capped, non-recursive) and honours the quest
  `reputationspillovermask`. Wire note: per-faction packets vs the reference's one batched packet —
  identical client standings.
- **F3 (rep-objective auto-complete + base+earned)** — FIXED `12b8afd9`. A reputation_changed hook
  re-evaluates rep-objective quests on every standing change, and the gate now compares base+earned.
