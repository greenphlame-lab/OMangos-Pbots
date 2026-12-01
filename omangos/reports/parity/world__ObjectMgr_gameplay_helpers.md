---
unit: world (ObjectMgr gameplay helpers)
area: world
slice: "ObjectMgr.cpp gameplay-logic helpers: GetCreatureModelRandomGender, GetCreatureModelOtherTeamModel (+ Creature::ChooseDisplayId), GetGossipText/npc_text, GetXPForPetLevel, GetTaxiMountDisplayId; data-loaders + player level-info + areatrigger getters excluded"
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F2/F3/F4 verified resolved 2026-08-03 against the oracle and the live DB; F1 stays OPEN — the ChooseDisplayId roll and the 50% gender swap shipped, but the swapped model's own bounding_radius/combat_reach do not, which is the second half of F1's stated Difference; 1379 of 2516 gendered model pairs differ)
generated: 2026-06-19
---

# Summary
The gameplay helpers that *resolve* data (gossip text, pet XP) are at parity,
but the creature-model SELECTION pipeline that the spawn path runs on top of
the loaded data is collapsed in the Rust port. `Creature::ChooseDisplayId`
(probability-weighted pick across `displayid1..4`) and
`ObjectMgr::GetCreatureModelRandomGender` (50% other-gender swap) are both
absent: every creature spawn, totem, and taxi mount in the Rust server always
uses `displayid1` and never rolls gender. `GetCreatureModelOtherTeamModel`
(the Alliance-totem alternative-model swap) is likewise unimplemented, and
`GetTaxiMountDisplayId` is additionally missing the cross-team mount-entry
fallback. None of these are in MAPPING's "Do NOT port" set or tracked in
UPSTREAM_SYNC.md, so they are untracked gaps. The `npc_text` query
(`GetGossipText`) is a faithful field-for-field port except that it ignores
the `npc_text_broadcast_text`/`broadcast_text` override branch. The
xp-for-pet-level helper is exact. `GetGoBackTrigger`/`GetMapEntranceTrigger`
(instance-exit) and `GetPlayerClassLevelInfo`/`GetXPForLevel` are excluded —
covered by `world__ObjectMgr_levelinfo_areatrigger.md`.

# Findings

## F1: creature display id never rolled — ChooseDisplayId + random-gender collapsed to displayid1 [severity: major]
- C++: `Entities/Creature.cpp:359-375` (`Creature::CreateFromProto`) calls
  `ChooseDisplayId` then `GetCreatureModelRandomGender`.
  `ChooseDisplayId` (`Creature.cpp:670-716`) walks `cinfo->DisplayId[0..3]` and
  picks one weighted by `DisplayIdProbability[i]` via
  `roll = irand(0, chanceTotal-1)`.
  `GetCreatureModelRandomGender` (`Globals/ObjectMgr.cpp:1613-1631`): if
  `minfo->modelid_other_gender != 0 && urand(0,1) == 0`, swaps to the
  other-gender model (and the bounding_radius / combat_reach that come with it).
- Rust: `crates/world-core/src/entities.rs:1496-1547` (creature loader) and the
  parallel spawn loaders at `entities.rs:5553` and `entities.rs:5759` all do
  `LEFT JOIN vanilla.creature_model_info m ON m.modelid = t.displayid1` and set
  `display_id: count(row.displayid1, "displayid1")?` unconditionally. The schema
  carries `displayid2..4` + `displayidprobability1..4`
  (`crates/db/migrations/vanilla/0001_initial_schema.sql:459-465`) and
  `creature_model_info.modelid_other_gender`
  (`0001_initial_schema.sql:327`), but no Rust code reads them
  (`rg "displayid2|modelid_other_gender|random_gender|choose_display"` finds
  only the schema). No `ChooseDisplayId`/`GetCreatureModelRandomGender`
  counterpart exists. Tag searched: `upstream:.*ChooseDisplayId`,
  `upstream:.*GetCreatureModelRandomGender` — none.
- Difference: any creature template with a populated `displayid2/3/4` (model
  variety packs — e.g. the assorted critters, kobolds, and humanoid mobs that
  vanilla gives 2-4 model variants) always spawns as variant 1 in the Rust
  server; in C++ the variant is rolled per spawn by probability. Separately,
  any creature whose model has a `modelid_other_gender` (most humanoid/beast
  models) always spawns the base gender; C++ flips a coin. Observable: a field
  of mobs that should be a visual mix is uniform, and the
  bounding_radius/combat_reach that ride the gendered model never vary.
- Suggested fix: port `ChooseDisplayId` (probability roll over the four
  display+probability pairs, with the entry-1 fallback) and the
  `GetCreatureModelRandomGender` 50% swap at spawn time, selecting the
  bounding_radius/combat_reach from the chosen model row.
- Status 2026-08-03: PARTIALLY FIXED — NOT closing. The roll and the gender coin-flip did ship: `choose_display_id` (`crates/world-core/src/entities/creature_stats.rs:613`) is `Creature::ChooseDisplayId` (`classic/src/game/Entities/Creature.cpp:670-716`) faithfully — chanceTotal summed only over non-zero `DisplayId` slots, `roll < probability` then `roll -= probability`, first-non-zero fallback — and `resolve_creature_model` (`creature_stats.rs:643`) is the `urand(0,1)` 50% `modelid_other_gender` swap; both are wired on every spawn path (`build_spawn_creature`, `crates/world-core/src/entities/world_load.rs:301/322`, plus `world_load.rs:146/746` and `creature_stats.rs:827/963`), and `choose_display_id_falls_back_to_first_model_when_all_probabilities_zero`, `choose_display_id_only_returns_weighted_models`, `resolve_creature_model_only_swaps_to_the_paired_gender_model`, `resolve_creature_model_uses_defaults_without_model_info` are green (`cargo nextest run -p world-core` 2026-08-03). What did NOT ship is the half this finding's Difference names last. `ObjectMgr::GetCreatureModelRandomGender` (`classic/src/game/Globals/ObjectMgr.cpp:1613-1631`) returns `minfo_tmp`, the OTHER-gender model's own `creature_model_info` row, so upstream's bounding_radius/combat_reach come from the swapped model; `resolve_creature_model` is handed only the BASE display id's row (`ctx.model_infos.get(&rolled)`) and returns `info.bounding_radius, info.combat_reach` unchanged after swapping the id, so a gender-swapped creature keeps the base gender's dimensions — every one of the four call sites does this. The ledger row's phrase "then 50% gender-swap it and take its bounding radius / combat reach" is therefore wrong on the second clause. Measured live 2026-08-03: 1379 of the 2516 `vanilla.creature_model_info` rows with `modelid_other_gender <> 0` have a bounding_radius or combat_reach differing from their paired row, so this is reachable on over half of all gendered spawns. `resolve_creature_model_only_swaps_to_the_paired_gender_model` explicitly discards the two dimensions (`let (id, _, _)`), so nothing pins them. The fix is a second lookup of the swapped id in the already-loaded `load_creature_model_infos` map (`creature_stats.rs:684`).
- Resolution: FIXED — `resolve_creature_model` now takes the paired model's OWN row and returns its
  dimensions, which is upstream's `return minfo_tmp` (`ObjectMgr.cpp:1622-1628`).
  **Not done as "a second lookup inside the function", which was the obvious shape and is a trap.**
  Two of the four call sites are async single-row paths (`fetch_rolled_display_id` and the summon
  builder) with no map to look into; handing them a `None` lookup would have silently disabled the
  gender swap on those paths — including the taxi-mount one. The resolution instead uses the fact that
  **the paired id is known before the coin is flipped**: `info.other_gender` is fixed, so every caller
  can resolve both rows up front. Two small helpers do that — `paired_model` for the bulk-loaded map
  and `paired_gender_model` for the async single-row path — so all four sites get the real swap.
  **The missing-row branch reverts the display id too.** Upstream logs and `return minfo` — the WHOLE
  base row — so swapping the id while keeping the base dimensions would be a third behaviour belonging
  to neither side. The test pins that arm separately.
  Re-measured live: **1,379 of the 2,516** `creature_model_info` rows with a pair differ in bounding
  radius or combat reach, and the largest combat-reach delta between a pair is **5.0 yards** — melee
  range, not decoration.
  The existing pin `resolve_creature_model_only_swaps_to_the_paired_gender_model` had explicitly
  discarded the two dimensions (`let (id, _, _)`), which is why this survived; it now asserts that the
  dimensions travel WITH whichever model won, that the swap actually fires at least once over 200
  rolls, and the missing-pair revert. Mutation-checked against the exact pre-fix behaviour — returning
  the swapped id with the base dimensions fails exactly one of world-core's 1,640 tests.
  4117 workspace tests, clippy clean, `.sqlx` untouched (both new helpers reuse the existing queries).

## F2: Alliance totems do not swap to the alternative model (GetCreatureModelOtherTeamModel unimplemented) [severity: minor]
- C++: `Entities/Totem.cpp:46-49` — when a totem's owner is a Player on the
  ALLIANCE team, `GetCreatureModelOtherTeamModel(GetDisplayId())` returns
  `creature_model_info.modelid_alternative` (`Globals/ObjectMgr.cpp:1605-1611`,
  "the opposite team; generally for alliance totem") and the totem's display is
  overwritten with it.
- Rust: `crates/world-core/src/world.rs:26875-26921` (`summon_totem`) routes
  through `temp_summon_creature`, which loads `displayid1` like any other
  creature (F1). There is no team check and no `modelid_alternative` read;
  `rg "modelid_alternative"` matches only the schema column
  (`0001_initial_schema.sql:328`). Tag searched:
  `upstream:.*GetCreatureModelOtherTeamModel` — none.
- Difference: an Alliance shaman's totems render with the Horde/default totem
  model instead of the Alliance-styled `modelid_alternative`. Cosmetic; no
  combat effect.
- Suggested fix: in `summon_totem`, when the owner is an Alliance player, look
  up `creature_model_info.modelid_alternative` for the chosen display and
  override it before sending the create.
- Resolution: an Alliance shaman's totems rendered with the default model because `GetCreatureModelOtherTeamModel` had no port and `modelid_alternative` was read nowhere. The swap is applied in the totem-slot arm of the summon path — `crates/world-core/src/world.rs:38559-38569`, `let owner_is_alliance = matches!(self.sim.map.get(owner), Some(Entity::Player(p)) if is_alliance_race(p.race))` then `self.sim.npc_store.alternative_model(creature.display_id)` overwriting `creature.display_id` — backed by `NpcStore::alternative_model` (`crates/world-core/src/npc.rs:576`) over the `SELECT modelid, modelid_alternative FROM vanilla.creature_model_info WHERE modelid_alternative <> 0` load at `npc.rs:459-471`. Matches `Totem::Create` (`classic/src/game/Entities/Totem.cpp:44-48`), which applies the swap only when the owner is a Player on the ALLIANCE team, via `ObjectMgr::GetCreatureModelOtherTeamModel` (`ObjectMgr.cpp:1605-1611`).

## F3: GetTaxiMountDisplayId — no display roll and no cross-team mount fallback [severity: minor]
- C++: `Globals/ObjectMgr.cpp:6496-6531` (`GetTaxiMountDisplayId`). Picks
  `MountCreatureID[1]` (alliance) / `[0]` (horde) and, crucially, falls back to
  the other index when the team's entry is `0`
  (`if (!mount_entry) mount_entry = node->MountCreatureID[other]`, lines
  6507-6515). It then runs `Creature::ChooseDisplayId(mount_info)` +
  `GetCreatureModelRandomGender` (lines 6522-6528) to pick the mount's display.
- Rust: `crates/dbc/src/lib.rs:374-382` (`taxi_mount_creature`) returns the
  team's `mount_creature_display_info[alliance]` and `.filter(|&mount| mount
  != 0)` — i.e. it yields `None` instead of falling back to the other team's
  entry. The display is then resolved at `crates/world-core/src/world.rs:29221`
  by reading `displayid1` directly (no `ChooseDisplayId`, no gender roll).
- Difference: (a) a taxi node that populated only one team's `MountCreatureID`
  gives the cross-team rider no flight mount model (display 0) where C++ would
  still mount them on the populated entry; (b) the mount model never rolls its
  display variant/gender. Cosmetic; the flight itself proceeds either way.
- Suggested fix: in `taxi_mount_creature`, fall back to the other team's entry
  when the selected one is 0, and resolve its display through the same
  ChooseDisplayId/random-gender path as F1.
- Resolution: both halves. The cross-team fallback is in `Dbc::taxi_mount_creature` (`crates/dbc/src/lib.rs:812-824`): `let team = usize::from(alliance); let pick = |idx| row.mount_creature_display_info.get(idx).copied().filter(|&m| m != 0); pick(team).or_else(|| pick(1 - team))`, matching `ObjectMgr::GetTaxiMountDisplayId` (`classic/src/game/Globals/ObjectMgr.cpp:6496-6516`) whose ALLIANCE arm reads `MountCreatureID[1]` then falls to `[0]` and whose HORDE arm does the reverse. The display no longer comes from `displayid1`: both taxi mount sites (`crates/world-core/src/world/taxi_state.rs:433` and `:461`) call `entities::fetch_rolled_display_id` (`crates/world-core/src/entities/creature_stats.rs:815`), which runs the same `choose_display_id` + `resolve_creature_model` pair as the spawn path — upstream's `ChooseDisplayId` + `GetCreatureModelRandomGender` tail at `ObjectMgr.cpp:6518-6528`. The wrong tag called out under "Ledger & tag discrepancies" is corrected: `crates/dbc/src/lib.rs:810` now reads `upstream: ObjectMgr::GetTaxiMountDisplayId`. Note F1's residual rides along here too — the rolled mount keeps the base model's dimensions, which is invisible for a mount display.

## F4: npc_text query ignores the broadcast_text override branch [severity: minor]
- C++: `Globals/ObjectMgr.cpp:5622-5682` (`LoadGossipText`, second query)
  reads `npc_text_broadcast_text` and, for each option with a non-zero
  `BroadcastTextIdN`, sets `option.broadcastTextId`. At query time
  `Entities/QueryHandler.cpp:330-341` then sources the gendered option text from
  `GetBroadcastText(...)->GetText(loc_idx, GENDER_MALE/FEMALE)` instead of the
  inline `Text_0/Text_1` (and skips the locale merge for that record).
- Rust: `bin/vanilla-world-server/src/query.rs:515-569` (`npc_text_response`)
  reads only `vanilla.npc_text` inline `textN_0/textN_1` columns and never
  consults `npc_text_broadcast_text` (schema present at
  `0001_initial_schema.sql:1992-2009`) or `broadcast_text`. The probability,
  text-fallback, language, and emote handling otherwise match
  `QueryHandler.cpp:346-367` field-for-field, and the unknown-id "Greetings $N"
  default matches lines 307-322.
- Difference: for any `npc_text` id that cmangos data overrides via
  `npc_text_broadcast_text`, the Rust server sends the (possibly empty / stale)
  inline text and never the gendered broadcast string. With stock CMaNGOS data
  this affects the subset of greetings migrated to broadcast_text; most
  vanilla npc_text uses the inline columns and is unaffected.
- Suggested fix: when building the response, look up
  `npc_text_broadcast_text` for the id; for each option with a non-zero
  `broadcasttextidN`, source the two texts from `broadcast_text` (male/female)
  instead of the inline columns.
- Resolution: the `npc_text_broadcast_text` override branch was never read; it is now the first arm of `npc_text_response` (`bin/vanilla-world/src/query.rs:675-763`) — `SELECT prob0..prob7, broadcasttextid0..broadcasttextid7 FROM vanilla.npc_text_broadcast_text WHERE id = $1`, then `SELECT id, text, text1, languageid, emoteid1..3, emotedelay1..3 FROM vanilla.broadcast_text WHERE id = ANY($1)`. A resolved option sources its two gendered texts, its language and its three emotes from `broadcast_text` (with the mutual empty-text fallback of the response loop); an unresolved one blanks text/language/emotes while keeping its probability. That is `ObjectMgr::LoadGossipText`'s second query (`classic/src/game/Globals/ObjectMgr.cpp:5622-5686`, including its `else` arm that zeroes Text/Language/Emotes) plus the `broadcastTextId` branch of `WorldSession::HandleNpcTextQueryOpcode` (`classic/src/game/Entities/QueryHandler.cpp:328-334`). Measured live 2026-08-03: 2626 rows in `vanilla.npc_text_broadcast_text` over 11104 in `vanilla.broadcast_text`, so the branch is reachable on this dataset. The report cited `bin/vanilla-world-server/src/query.rs`; the binary now lives at `bin/vanilla-world/`.

# Ledger & tag discrepancies
- The model-selection helpers (`ChooseDisplayId`, `GetCreatureModelRandomGender`,
  `GetCreatureModelOtherTeamModel`) and the `npc_text_broadcast_text` branch are
  not mentioned anywhere in `docs/porting/UPSTREAM_SYNC.md` or
  `docs/porting/MAPPING.md` (grep returns nothing) despite the
  ObjectMgr/Globals subsystem being ledger-status `partial`. These are
  untracked gaps; the ledger's Globals partial-port note should list them under
  "Missing — owners".
- `crates/dbc/src/lib.rs:372` tags `taxi_mount_creature` as
  `upstream: ObjectMgr::GetTaxiMountCreatureId`. The vanilla source function is
  `GetTaxiMountDisplayId` (`ObjectMgr.cpp:6496`); there is no
  `GetTaxiMountCreatureId` in this baseline, and the Rust split (creature id in
  dbc, display in world.rs) drops that function's cross-team fallback and
  display roll (F3). Tag points at a non-existent symbol.

# Untestable
- F1/F2/F3 display outcomes are RNG/team-driven visuals with no wire golden
  test in-tree; verifying them requires a client render or a model-id assertion
  harness. The behavioral claim (always-displayid1, never-gender-swapped) is
  established by code inspection: no probability/gender code path exists.
- F4 depends on whether the imported CMaNGOS dataset populates
  `npc_text_broadcast_text`; the divergence is structural (the table is never
  read) regardless of current data volume.

# Coverage
- C++ gameplay helpers in slice: 8 audited —
  GetCreatureModelRandomGender (DIVERGENT, F1),
  GetCreatureModelOtherTeamModel (DIVERGENT, F2),
  Creature::ChooseDisplayId (DIVERGENT, F1, called from ObjectMgr paths),
  GetGossipText/npc_text (PARITY except F4),
  GetXPForPetLevel (PARITY, entities.rs:1409),
  GetTaxiMountDisplayId (DIVERGENT, F3),
  GetCreatureClassLvlStats (PARITY — ported via fetch_class_level_stats, prior
  parity slice),
  GetBaseXP / GetXPForLevel / GetPlayerClassLevelInfo (EXCLUDED — levelinfo
  report) and GetGoBackTrigger / GetMapEntranceTrigger (EXCLUDED — areatrigger
  report).
- Loaders (LoadGossipText, LoadCreatureModelInfo, LoadReputationOnKill,
  LoadQuests, LoadTaxi*, etc.): MAPPED to Postgres import per MAPPING; not
  audited as findings.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none available (no TEST_CMD; no golden test pins display selection
  or npc_text broadcast override).
