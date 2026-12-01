---
area: handlers — GM command set (Level1/2/3 in-world commands)
slice: commandTable + modify/go/gobject/npc/learn/lookup/quest sub-tables (player/world-state commands)
cpp_root: ../mangos-classic
baseline: 2137d99 (== CPP_ROOT HEAD)
checked: 2026-06-16
status: DIVERGENT
---

# Summary
The Rust GM command surface is defined entirely by `commands::GmCommand` (the parser in
`crates/world-core/src/commands.rs`) and executed one-to-one by `run_gm_command` in
`crates/world-core/src/world.rs`. What IS implemented is faithful in behavior, with one
real divergence: the most common targeting idiom of the `.modify` family — "act on the
*selected* player, self only as fallback" (`getSelectedPlayer()`) — is not honored for
`.modify hp|mana|money|speed`; those arms hard-code the issuer. The verdict is otherwise
PARITY for the implemented surface, but the ledger/MEMORY claim that "the full in-world GM
command set is done (spawning/.tele/.lookup included)" is **overstated**: a large set of
in-world player/creature/gameobject commands a GM routinely uses are genuinely absent and
are not on any KNOWN "Missing — owners" list, so they are untracked gaps. Since
LEDGER_STATUS=partial I do not flag every absent command as a defect, but the completeness
claim itself is wrong and is recorded under Ledger discrepancies plus the highest-value
absences as findings.

# Findings

## F1: `.modify hp|mana|money|speed` ignore target selection (act on issuer, not selected player) [severity: minor]
- C++: `src/game/Chat/Level2.cpp:1453` (`HandleModifyHPCommand`), `:1512` (Mana),
  `HandleModifyMoneyCommand`, `HandleModifySpeedCommand` — each begins
  `Player* target = getSelectedPlayer();` (`Chat.cpp:2158`: returns the selected player,
  falling back to self only when nothing is selected).
- Rust: `crates/world-core/src/world.rs:30030-30084` — the `Modify::Money/Hp/Mana/Speed`
  arms all do `self.map.get_mut(player_guid)` / `refresh_run_speed(player_guid)`; they never
  consult `self.selections`. (The helper `gm_target` at `world.rs:29972` exists and is used
  by `.modify scale`, `.aura`, `.cast`, `.npc info/delete`, `.wp` — so the pattern is known,
  just not applied here.)
- Difference: a GM who selects another player and types `.modify hp 5000` heals *themselves*
  in the Rust port; in CMaNGOS the selected player is healed. Same for `money`/`mana`/`speed`.
  Concrete: select PlayerB, `.modify money 100000` → PlayerA (the GM) gains the gold.
- Suggested fix: route these four arms through `gm_target(player_guid)` and require the
  resolved entity be a player (matching `getSelectedPlayer`), as `.modify scale` already does.
  Do NOT apply.
- Resolution: the four arms read the selection now. `Modify::Money` (`crates/world-core/src/world.rs:52127`), `Modify::Hp` (`:52131`) and `Modify::Speed` (`:52151`) each open with `let target = gm_state::gm_player_target(self, player_guid);` and act on `target` (`change_money(target, ..)`, the `map.get_mut(target)` write, `refresh_run_speed(target)`), and `Modify::Mana` (`:52142`) routes through `gm_state::gm_set_power`, which takes the same target at `crates/world-core/src/world/gm_state.rs:424`. `gm_player_target` (`gm_state.rs:75`) reads `sim.selections` and falls back to the issuer, matching `ChatHandler::getSelectedPlayer` (`classic/src/game/Chat/Chat.cpp:2158-2169`), which returns the caster when no guid is selected. One narrower divergence survives and is filed separately as F9, not left silent: upstream returns nullptr for a non-player selection and the handlers then refuse with `LANG_NO_CHAR_SELECTED` (`classic/src/game/Chat/Level1.cpp:687-693`), where `gm_player_target` falls back to the issuer.

## F2: `.modify speed` sets only run speed; C++ sets run+swim+flight back-walk as one group [severity: minor]
- C++: `HandleModifySpeedCommand` (Level2.cpp) sets MOVE_RUN and the client receives the
  matching speed opcodes; the related `.modify aspeed`/`swim`/`bwalk` cover the rest. The
  Rust port collapses to run-speed only and never implements `aspeed/swim/bwalk`.
- Rust: `world.rs:30078-30084` — sets `player.gm_speed` then `refresh_run_speed`; reply
  "Run speed set to {rate}x".
- Difference: observable only if a GM expects `.modify speed` to also affect swim speed
  (vanilla `.modify speed` is run-only, so this is mostly faithful) — recorded for
  completeness with the missing `swim/aspeed/bwalk` siblings (F3).
- Suggested fix: none required for `.modify speed` itself; track the missing siblings.

## F3: Many in-world commands a GM uses are absent and untracked [severity: major (as a completeness/ledger gap)]
The C++ `commandTable` (Chat.cpp:907) plus sub-tables expose these PLAYER/WORLD-state
commands that have NO `GmCommand` variant and are not in KNOWN's "Missing — owners" list:

- `.modify` family: `rage`, `energy`, `swim`, `bwalk`, `aspeed`, `faction`, `tp`(talentpoints),
  `mount`, `honor`, `rep`, `drunk`, `standstate`, `morph`, `gender`, and the whole stat block
  (`strength`/`agility`/`stamina`/`intellect`/`spirit`/`armor`/resists/`ap`/`crit`/`haste`/
  `block`/`dodge`/`parry`). Only `money/hp/mana/speed/scale` exist. (Chat.cpp:461-506)
- `.morph` / `.demorph` (top-level `demorph`, Chat.cpp:965) — no variant.
- `.go`: only `xyz` is implemented; `creature`, `object`, `graveyard`, `grid`, `taxinode`,
  `trigger`, `warp`, `zonexy`, `xy`, `next` are absent (Chat.cpp:309-324).
- `.gobject`: only `add`/`delete`; `move`, `turn`, `near`, `target`, `activate`,
  `despawn`, `respawn` absent (Chat.cpp:326-339).
- `.npc`: only `info`/`add`/`delete`; the heavily-used `setmovetype`, `move`, `factionid`,
  `flag`, `changelevel`, `changeentry`, `setmodel`, `spawndist`, `spawntime`, `follow`,
  `tame`, `say`/`yell`/`whisper`/`textemote`/`playemote`, `tempspawn`, `evade`, `despawn`,
  `allowmove`, `additem`/`delitem` are absent (Chat.cpp:530-572).
- `.learn` sub-table: `all_default`, `all_lang`, `all_myclass`, `all_recipes`, `all_crafts`,
  `all` etc. absent (only bare `.learn <spell>`) (Chat.cpp:369-382).
- `.kill`/`.damage` (top-level `damage`, Chat.cpp:1011) — `.die` exists, but the explicit
  `.damage <amount>` command does not.
- `.mount`/`.dismount` (top-level `dismount`, `gm mountup`, Chat.cpp:968/302) — absent.
- `.taxicheat`, `.explorecheat`, `.showarea`/`.hidearea`, `.waterwalk`, `.gm fly`,
  `.gm visible`, `.maxskill`, `.start`, `.recall`, `.save`/`.saveall`, `.distance`/`.los`,
  `.guid`, `.itemmove`, `.linkgrave`/`.neargrave`, `.additemset`, `.bank`, `.stable`,
  `.groupgo`, `.pinfo`, `.combat stop`, `.cast` variants (back/dist/self/target) — absent.
- `.lookup`: `faction`, `itemset`, `event`, `pool`, `taxinode` sub-kinds absent (the eight
  implemented kinds cover the common cases).

These are real in-world commands (not account/server admin), so the "full in-world GM
command set is done" claim is inaccurate. Per partial-status rules these absences are not
each a code defect to fix now, but the **completeness claim is under audit** and is wrong;
the gap is untracked (no owner/task in KNOWN). Highest-value absences for a content-debugging
GM: `.npc setmovetype`/`.npc move`/`.npc factionid`/`.npc flag`, `.gobject move`/`turn`,
`.go creature`/`.go object`, `.modify morph`/`.morph`/`.demorph`, `.modify faction`/`rep`.
- Suggested fix: either implement the high-value subset or re-scope the ledger note from
  "full in-world command set" to the explicit supported list, and add a tracked "Missing —
  owners" entry for the remainder. Do NOT apply.
- NOT ATTEMPTED, 2026-08-02, and deliberately not written as a `- Resolution:` bullet so the ledger
  does not retire it. This finding was in the Batch E queue, but the eight residual commands
  (`.save`, `.saveall`, `.los`, `.go zonexy`, `.npc allowmove`, `.npc additem`, `.npc delitem`, and
  the `.cast back|dist|self|target` sub-table, per `reports/parity/TRIAGE_p2_p3.md`) each need a
  parse arm in **`crates/world-core/src/commands.rs`** before their `world.rs` handler exists, and
  `commands.rs` was outside this dispatch's allowed files. It is the ONLY file blocking it — the
  handler halves all belong in `world.rs`, which was in scope. STILL OPEN.
- Status 2026-08-03: **NOT attempted, and this finding's own list is WRONG — re-scope before
  dispatching it again.** Six of the named leaves are genuinely mechanical (`.save`, `.saveall`, `.los`,
  `.go zonexy`, `.npc allowmove`, and the `.cast back|dist|self|target` sub-table; upstream at
  `Level0.cpp:135`, `Level1.cpp:1404`/`:1817`, `Level3.cpp:3138`/`:3493`/`:5852-6017`).
  But **`.npc delitem` is not a leaf at all**: `NpcStore` is an `Arc` snapshot with no mutation path, so
  it needs a mutable vendor store, `npc_vendor` DB writes and hand-authored `.sqlx` entries. **And
  `.npc additem` is absent too**, which this finding does not mention — so the list undercounts.
  Landing 6 of 8 was refused deliberately rather than leaving a partial command table.
- Status 2026-08-03 (second pass): **RE-SCOPED against a full mechanical walk of the command table.
  STILL OPEN. The two prior lists were both wrong, and this finding's own body is stale in BOTH
  directions** — it was written pre-hardening and describes a port that no longer exists.
  Ground truth: `Chat.cpp` `getCommandTable()` and every sub-table transitively (plus
  `AnticheatChatCommands.h`, referenced at `Chat.cpp:909`) hold **530 leaves**, 9 of them behind a
  non-default `#ifdef` → **521 in a default build**; minus 14 `SEC_CONSOLE` (untypeable in-world),
  174 admin/out-of-scope and 69 debug/developer tooling → **264 in-world gameplay leaves, of which
  186 are implemented and 78 are absent**. The headline "~140 upstream leaves / 33 implemented" is
  wrong in both terms. The port has 86 top-level `GmCommand` variants, all 86 handled with no
  fallthrough arm.
- **Ten of this finding's bullets are now false.** The whole `.modify` stat block, `.morph`/`.demorph`,
  seven of ten `.go` leaves, all seven named `.gobject` leaves, eighteen of twenty-two named `.npc`
  leaves, the `.learn all_*` family, `.kill`/`.damage`, `.mount`/`.dismount`/`.gm mountup`, twenty of
  the named top-level utilities, and all thirteen `.lookup` kinds are IMPLEMENTED. The absent set is
  a different 78 commands, dominated by families this finding never mentions: `.worldstate` (9),
  `.list` (6), `.link` (5), `.auction` (5), `.instance` (4), `.reset` (4), `.trigger` (3), `.tele` (3),
  `.wp` (3).
- The one thing both prior passes got right: **`.npc delitem` is not a leaf.** Confirmed —
  `npc_store: Arc<NpcStore>` with `vendors` reachable only through `&self` accessors
  (`npc.rs:178`, `:616`). It shares that shape with `.npc additem`, the `.link` family (`linking.rs`
  is load-only over 1,183 `creature_linking` rows) and the `.wp` editor (53,469 `creature_movement`
  rows) — four separate mutable-content-store arcs, not one.
- Work is ordered into 15 sequential batches (0–14; every batch needs both `commands.rs` and
  `world.rs`, and `world.rs` is single-owner) with infrastructure ahead of its dependents. Batch 0 is
  `#F5` below and must land first, because every later batch appends to `required_level()`.
- **THE BATCH TABLE.** Added 2026-08-03 after batch 2 stalled on its absence: the ordering below was
  produced by the mechanical walk but only ever existed in a dispatch message, so batch 3 could not be
  started. Every batch needs BOTH `crates/world-core/src/commands.rs` (parser + `required_level()`) and
  `crates/world-core/src/world.rs` (handler arms), and `world.rs` is strictly single-owner, so these run
  **sequentially**. Infrastructure batches precede their dependents.

| # | batch | leaves | infrastructure it builds |
|---|---|---|---|
| 0 | per-leaf security tiers (`#F5`) | 0 | the tier table every later batch appends to — **DONE** |
| 1 | free leaves | 14 | `gm_chat` toggle, `world_safe_locs`-by-id, `Zone2MapCoordinates`, cross-map `.go` — **DONE (13 of 14; `.pool <id>` refused, see below)** |
| 2 | `.cast` sub-table + `.cooldown` completion | 6 | the `triggered` literal, creature-cast-at-player with facing, ground-target cast — **DONE** |
| 3 | `.modify` stat family → QA-spell casts (`#F6`) | 5 | the `ModSpells` id table + `CastCustomSpell` applied to auras — **DONE, landed early as `#F6`** |
| 4 | `.reset` completion | 4 | `at_login_flags` read-modify-write, world-router fan-out for `.reset all` — **DONE** (all four leaves + the `[player name]` argument) |
| 5 | `.npc` mutating vendor store | 4 | **mutable vendor store**, `npc_vendor` INSERT/DELETE, world-level `allow_movement` switch — **DONE**; `allowmove` needed no broadcast, see the note below |
| 6 | `.npc` formation/group readouts | 4 | live formation/group handle over `spawn_group`/`spawn_group_formation` — **DONE**; exposed that `slotid` was never read at all, see below |
| 7 | `.tele` completion | 3 | `game_tele` INSERT/DELETE; cross-character teleport by name — **DONE** |
| 8 | `.trigger` + `.list` readouts | 9 | **DONE**. The accessor already existed (`area_trigger_contains`); the gap was ENUMERATION. All runtime queries, no `.sqlx` |
| 9 | `.loot` + `.channel` | 4 | `.channel list\|static` **DONE**; **`.loot stats\|fullstats` REFUSED** — three verified blockers, see below |
| 10 | `.instance` family | 4 | bind list/unbind queries; a world-router cross-map aggregate — **DONE**; exposed that this port has no group-level instance binding at all, see below |
| 11 | `.worldstate` family | 9 | **DONE** — and it exposed that db-scripts write a worldstate store nothing reads (`ai__ScriptMgr_dbscripts#F12`); readable/enumerable per-map `VariableManager`; AQ and Scourge setters |
| 12 | `.auction` family | 5 | per-player `auction_access_mode`; self-addressed `auction_hello`; GM post-to-house |
| 13 | `.link` family | 5 | **mutable link store**; `creature_linking` INSERT/UPDATE/DELETE; live re-binding |
| 14 | `.wp` waypoint editor | 3 | **mutable waypoint store** over 53,469 `creature_movement` rows; `VISUAL_WAYPOINT` markers; file export |

  Four of the 78 are **not leaves** and are the reason batches 5, 13 and 14 are late and expensive:
  `.npc additem`/`delitem`, the five `.link` commands and the three `.wp` editor commands each need a
  mutable content store plus DB writes. `.pool <id>` was refused in batch 1 rather than shipped —
  `PoolStore::summaries()` exposes neither the auto-spawn flag, the mother-pool link nor the
  chanced/equal-chanced split, so its handler would have lied.
- **`.loot stats` / `.loot fullstats` were refused rather than started, and each blocker is verified.**
  (a) **This port never loads `mail_loot_template`** — `LootStore` carries creature, gameobject,
  pickpocketing, skinning, disenchant, fishing, reference and `item_containers` only, so
  `.loot stats m <id>` could only lie. (b) `fullstats` needs upstream's `LootStatsData` instrumentation
  threaded through `LootStore::process_ref` **and** the free `roll_group`, recording per-`(lootId or
  -refId, group)` provenance — an invasive change to the loot hot path, not a readout. (c) the default
  simulation is 100,000 rolls and must move off the map loop. Shipping `stats` without `fullstats`, or
  `fullstats` without a mail store, is the partial command table batches 1 and 5 refused.
- **Four of batch 8's dispatch premises were wrong — all mine.** The `AreaTrigger.dbc` box/radius
  accessor I said was needed **already existed** (`area_trigger_contains`, built for the playerbot
  portal work); the gap was ENUMERATION. Only `.trigger active` needs the geometry at all —
  `HandleTriggerNearCommand` is a raw 2D squared-delta test and `HandleListAreaTriggerCommand` filters
  on `GetAreaId`, not containment. And a static channel does **not** auto-join: `IsStatic()` has
  exactly two readers in the whole classic tree (its own accessor and `IsPublic()`), verified by grep.
- **One deliberate divergence in `.list item`, documented at `inventory_position()`.** Upstream's
  position labels cannot work: its `character_inventory.bag` holds the container's item guid and the
  self-join resolves to 0 rather than `INVENTORY_SLOT_BAG_0` (255), so `IsEquipmentPos`/`IsInventoryPos`/
  `IsBankPos` all answer false and equipped, backpack and bank items print no position. This port
  stores the bag SLOT there — verified live: 232,684 rows at 255 and 13,703 at 19-22 — which is what
  the three predicates expect. Reproducing the bug would mean mapping 255 to 0 on purpose.
- **Batch 6 found a live defect the readout was only supposed to print.** `spawn_group_spawn.slotid`
  — 4,530 rows, 1,475 of them slotted 0..9 — **was never read anywhere in the crate**. Formation
  leader selection was `alive.first()` over a query with no `ORDER BY`, i.e. arbitrary. It is now
  upstream's rule (slot 0's owner, promoted from the first occupied slot via
  `TrySetNewMaster`/`GetFirstAliveSlot`), and the fan geometry is sized by the **slot count** rather
  than the survivor count — so a dead follower leaves a hole instead of pulling everyone forward,
  which is what upstream's `totalMembers` does whenever `KEEP_COMPACT` is off. All 231 live
  `formationoptions` rows are 0, so that is every one of them. Data verified sound first: all 227
  formation groups with members are contiguous `0..n-1`, no gaps, no duplicates, none spanning more
  than one map.
- **Batch 5 refuted a premise I put in its own dispatch, and the refutation saved inventing a
  subsystem.** I described `.npc allowmove` as toggling "a process-global creature-movement freeze"
  needing a `World` flag broadcast to every map task. It is not a freeze. `m_allowMovement` has exactly
  six references in the whole tree — the command at `Level3.cpp:3495-3502`, the accessor pair, the
  declaration and its `= true` init — and `World.h:519` carries `/// \todo Actions on m_allowMovement
  still to be implemented`. **Its only reader is the command handler choosing which of two messages to
  print.** Building the broadcast would have shipped behaviour upstream does not have; the flag lives
  in the world router with one owner and one reader instead.
- **Batch 4's one deliberate divergence, recorded so nobody "fixes" it back.** Upstream's
  `HandleResetAllCommand` follows its bulk `UPDATE` with a fan-out setting the bit on every ONLINE
  player, because `Player::SaveToDB` writes `at_login` (`Player.cpp:15848`) and would otherwise clobber
  the UPDATE. **This port has no such save** — verified: the only writers of `at_login_flags` are the
  targeted `add_at_login_flag`/`clear_at_login_flag` helpers and `character::rename`, so the stored bit
  already survives. Mirroring it in memory would be actively worse: `complete_worldport` re-enters
  `MapState::enter` carrying the in-memory `Player`, and `enter` pays
  `at_login_flags_paid_on_login` — so the mirrored bit would fire `.reset all` on a player's next
  **zeppelin ride** rather than their next login. Porting the literal upstream code here produces less
  faithful behaviour than omitting it.
- **Three defects fell out of the inventory that are NOT this finding** — they are wrong behaviour in
  the 186 commands that already exist, not absences — and are filed separately as `#F5`, `#F6`, `#F7`.

- Status 2026-08-03 (third pass): **batch 0 and batch 1 landed. STILL OPEN — 65 of the 78 absent
  in-world leaves remain.** `#F5` (the per-leaf tier table) and `#F7` closed; 13 of batch 1's 14
  leaves landed: `.save`, `.saveall`, `.start`, `.los`, `.gobject respawn`, `.honor add`,
  `.learn all`, `.event <id>`, `.modify morph`, `.gm chat`, `.go (bare)`, `.go graveyard`,
  `.go zonexy`. The `.go` argument shapes are corrected too (`.go xyz` requires z and takes an
  optional map id, rejecting battlegrounds; `.go xy` grounds z and takes a map id), and four renamed
  aliases now answer their real invocations (`.testing bags`, `.movement cometome`, `.wp show`,
  `.cooldown clear`).
- Status 2026-08-04: **batch 10 landed — all four `.instance` leaves, no refusals. STILL OPEN, 22
  leaves remain (batches 11-14).** `listbinds`, `unbind`, `stats`, `savedata`. 4094 tests (+10), all
  gates green, `.sqlx` untouched (four runtime `query`/`query_as` accessors).
- Status 2026-08-04: **batch 11 landed — all nine `.worldstate` leaves, no refusals. STILL OPEN, 13
  leaves remain (batches 12-14).** 4107 tests, all gates green, `.sqlx` untouched (every leaf reads
  owned in-memory state; zero DB queries added).
- **Batch 11's headline is a live defect, not a command: this port has TWO per-map worldstate stores
  and db-scripts write the one nothing reads.** Filed as `ai__ScriptMgr_dbscripts#F12`. `MapData::
  variables` is read by conditions, worldstate expressions, gossip and `.worldstate`; `MapData::
  map_world_states` (`world.rs:19768`) has one writer — `SCRIPT_COMMAND_SET_WORLDSTATE`, arm 53 — and
  zero readers anywhere, verified by grep. Both carry an `upstream:` tag pointing at the SAME
  `WorldStateVariableManager::m_variables`. Measured: 55 command-53 rows write 25 distinct ids, and all
  25 are read by `CONDITION_WORLDSTATE` rows that therefore always read 0. Perfect overlap. Blocked
  only on `world/harness.rs:287`, which names the doomed field in an explicit struct literal.
- **`scourgeinvasion show` prints nothing, and that is correct** — upstream's body is
  `{ return true; }`. It was the single most likely place in this batch to invent behaviour the
  reference does not have.
- Upstream oddities reproduced rather than tidied, each documented at its call site: `wareffort phase`
  prints the readout instead of a usage line on a bad argument and never validates the phase;
  `startzone` is unchecked and its `default:` sits on Azshara, so anything outside 0-7 invades Azshara;
  `battleswon` is signed and wraps below zero like upstream's `uint32 +=`; `set` takes both arguments
  signed. `scourgeinvasion state` is a real 3-state setter, which is what the port's invented
  `.scourge on|off` boolean could never express.
- **Three more of my dispatch premises were wrong** (that is now eleven across batches 8-11, all mine).
  The two-store split above; `.scourge` is intercepted in `bin/vanilla-world/src/server.rs` and so
  could not be retired from the batch's files; and `WorldStateNames`/`World::worldstate_name` had
  **zero callers** before this batch, so the accessor had never been exercised.
- Filed while there: `#F11` below — the world-router intercept hardcodes its tiers instead of calling
  `required_level()`, so a GAMEMASTER can currently toggle the Scourge Invasion one tier below
  `scourgeInvasionTable`'s `SEC_ADMINISTRATOR`.
- **Arithmetic correction, and a discrepancy in the table itself.** An earlier draft of this note said
  "61 of the 78 remain" — that subtracted only batches 1 and 10 and skipped 2 through 9. The real
  tally, summed from the batch table's own leaf column: **57 leaf slots in batches 0-10, of which 54
  landed and 3 were deliberately refused** (`.pool <id>`, `.loot stats`, `.loot fullstats`), leaving
  **22 in batches 11-14** (9 + 5 + 5 + 3). Separately, **the table's leaf column sums to 79, one more
  than the 78 the finding's headline claims.**
- **Status 2026-08-04: the 78-vs-79 discrepancy is re-derived, and 78 is right.** All fifteen cells
  were walked against the upstream sub-tables and the landing commits: **batch 3's cell should be 4,
  not 5.** `#F6` converted exactly four refused `.modify` leaves
  (`spellpower|spellcrit|meleehaste|rangehaste`), and `.reset mods` belongs to batch 4 per its own
  commit. Knock-on to the tally above: **56 leaf slots in batches 0-10, of which 53 landed**; the
  22-in-11-14 figure is unaffected. Batches 0-12 are confirmed done (`.auction`, batch 12, landed).
- **Status 2026-08-04: batch 13 (`.link`, 5 leaves) LANDED. Batch 14 remains — do not close #F3.**
  All five leaves parse, tier at `SEC_ADMINISTRATOR`, and run off the map loop as one spawned task
  replying through `MapCommand::GmReply`; nothing they touch is map-owned state. The family uses
  exactly one `mangos_string` (id 1, the selection refusal), so every other line is a hardcoded C
  literal reproduced verbatim — including `"Created link for guid = %u , master_guid = ..."`'s space
  before the comma and `"Link did not exist. Inserted link"` ending without a period.
  **Three of the five could never have run, and the port ships the intent, not the typo.** `edit` and
  `toggle` name a `flags` column against a table whose column is `flag` (singular — confirmed three
  ways: the upstream DDL, the loader's own SELECT, and the live schema), and `edit`'s DELETE carries
  a stray trailing paren; between them that is five invalid write paths. `add`'s defect is different
  and was not in the original note: `creature_linking`'s PRIMARY KEY is **`guid` alone** (verified —
  1,183 rows, 1,183 distinct guids), so re-mastering an already-linked spawn passes upstream's
  `(guid, master_guid)` guard, violates the key, and upstream then prints "Created link" over a
  rejected write. The guard is widened to the key's own shape so the existing link is reported;
  anything more (an implicit re-master) would invent behaviour.
  **Two defects in my own implementation that only checking against the live schema caught**, both
  of which would have shipped broken: `guid`/`master_guid` are `bigint`, not `integer`, so the first
  draft's `i32` binds would have failed at runtime on every leaf; and the docgen provenance gate
  rejected two successive drafts because `upstream` appeared in an operator-facing field doc and then
  in prose ahead of the `upstream:` cut marker. Every statement shape was then dry-run against the
  real table inside a transaction and rolled back — the mask round-trips (`3 | 4` then `& ~4` → 3).
  Pinned by `link_parses_its_five_leaves_and_toggles_odd_argument`, which asserts the `toggle`
  argument BOTH ways round because upstream's sense is inverted from the obvious reading
  (`uint32 toggle; // 0 add flags, 1 remove flags`) and getting it backwards would silently invert
  every use. Mutation-checked: inverting that argument fails it.
  Deliberately NOT done, and it is upstream's own omission: no flag-validity check at the command.
  `linking::flag::INVALID` (0x8000) and `flag_is_valid` exist, and upstream applies neither here.
- **Status 2026-08-04: batch 14 (`.wp`) — one of its two prerequisites LANDED; the other is a
  MEASURED missing subsystem. Do not start the three leaves until it exists.**
  **Prerequisite 1, DONE.** Waypoint orientation had no reader at all — `entities::Waypoint` carried
  no field and none of the three loaders selected one, so `.wp modify orientation` had nowhere to
  land. Ported as `entities__Creature_movement#F2`, which also made 1,283 stored facings live on 501
  spawns. The three `query!` macros became runtime by-name queries in the process, so the `.sqlx`
  churn `.wp` would have caused is already absorbed.
  **Prerequisite 2, MISSING, and this is what blocks the leaves: there is no visual-waypoint marker
  subsystem.** Verified three ways — no `VISUAL_WAYPOINT`, no waypoint-id-carrying temp spawn, no
  spawner-guid field, and nothing in `summon_state.rs` mentions waypoints. The DB half exists
  (`creature_template` entry 1, `Waypoint (Only GM can see it)`), so it is genuinely the code that is
  absent, not the data.
  It blocks all three leaves because each resolves its target through a selected marker FIRST:
  `.wp add` reads the marker's `TemporarySpawnWaypoint` for its owner, path origin, path id and
  insert position (`wpPointId = GetWaypointId() + 1` — insert AFTER the selected marker);
  `.wp modify` **requires** one, replying `LANG_WAYPOINT_VP_SELECT` (226) when the selection is not a
  marker; and both re-summon the whole marker set after mutating the path. Landing the leaves on
  their no-selection `dbGuid` paths alone would ship three commands missing their primary mode and
  their entire visual feedback — a placeholder, which this project does not accept.
  **This is deliberately NOT the same call as `entities__Creature_movement#F1`**, where filing
  instead of fixing was wrong: there the mechanism existed (a `creature_run_speed` slot applied in
  exactly the right place) and only its input was missing, which is a fix. Here the mechanism does
  not exist in any form. That is the "missing prerequisite" the rules permit holding on, and it is
  measured rather than asserted.
- **Status 2026-08-04 (same day): prerequisite 2 is now BUILT — the marker subsystem exists.**
  `.wp show on` places a `VISUAL_WAYPOINT` (entry 1) temp summon on every node of the selected
  creature's path; `.wp show off` clears them; a bare `.wp show` keeps the port's existing path
  readout. The re-summon UNSUMMONS first, which is upstream's own ordering and matters because every
  editing leaf calls it — a set that grew each time would strand a marker on a node that no longer
  exists.
  **The registry deliberately stores marker → owner and nothing else.** Upstream's
  `TemporarySpawnWaypoint` also carries the node id, the path id and the path ORIGIN, because its
  editing leaves write back through whichever table the path came from. A first draft carried all
  four and the compiler proved three of them dead: `WaypointOrigin::Entry` was never constructed and
  `origin`/`path_id`/`point_id` were never read. They were cut rather than `#[allow]`-ed. This port's
  `paths.waypoint` is keyed by spawn guid, so an origin field would be a constant and a path id a
  literal 0 — speculative structure, not a head start. Batch 14 widens the value to a struct when it
  adds the writers that consume it.
  `.wp show on|off` is a fourth leaf the batch table does not count; **re-derive the leaf total when
  batch 14 lands** (the 78 established above does not include it).

- **Status 2026-08-05: the "fourth leaf" note above is RETRACTED — it is a category error, and
  following it would have corrupted the census.** The 78 was produced by a **row-level** walk of
  upstream's `ChatCommand` tables: one table row is one leaf. `wpCommandTable` has **four rows**, so
  `show` is one leaf and its five sub-verbs are not leaves — exactly as `.wp modify`'s five sub-verbs
  are not (batch 14's cell is 3, and `modify` is annotated "5 sub-verbs, one leaf"). `show` was
  excluded from the 78 because the census **credited it as implemented**: the port answered `.wp` and
  `.wp show` with a readout. Hence batch 14's cell of 4 − 1 = 3.
  So `on|off` is not a 79th absent leaf; it is completion work on a leaf already credited. Counting
  it would mix a row-level census with a sub-verb-level increment, and applied consistently would
  make `.wp modify` five leaves and force a re-count of `.cast`, `.modify`, `.reset`, `.worldstate`
  and every other family. **The headline stays 78.**
  What IS true, and is the honest version of the note: **`.wp show` was over-credited.** The port
  implemented a readout, not upstream's five sub-verbs. `on`/`off` landed 2026-08-04;
  **`info`/`first`/`last` landed 2026-08-05** (below). The leaf total is unaffected.

- **Status 2026-08-05: `.wp show` is complete, and the marker registry is widened for batch 14's
  editing leaves.** This is the infrastructure half of batch 14; the three editing leaves
  (`add`/`modify`/`export`) remain, so **#F3 stays open**.
  - `visual_waypoints` is now `marker -> VisualWaypoint { owner, origin, path_id, point_id }`, the
    shape upstream's `TemporarySpawnWaypoint` carries. The three extra fields were cut from the first
    draft because the compiler proved them dead; they are live now, and the thing that makes them
    live is the next bullet.
  - **The marker summon resolved the wrong path, and that was a real bug, not just a dead field.**
    `summon_waypoint_markers` read `paths.waypoint` — the per-spawn `creature_movement` table — and
    nothing else, so `.wp show on` answered "has no path or path empty" for **every creature whose
    path is a `creature_movement_template` one**: city guards, Undercity roamers, dungeon captives.
    It now resolves through `PathTemplates::default_path`, which is upstream's `GetDefaultPath`
    (guid path first, entry template second) — and that is also what makes `WaypointOrigin::Entry`
    constructible rather than an argument nobody types.
  - `default_path` is a **lift, not a third copy**: the same fallback was inlined at the spawn-time
    patrol arm and in `walk_default_waypoints_patrol`, and the marker summon had a third, wrong
    variant of it. One quantity, three computations, one of them a defect — the shape this campaign
    keeps finding.
  - `.wp show info|first|last` ported. `info` reads the selected MARKER's own node (wait time, script
    id, facing, origin) and is what gives `point_id` a reader independent of any mutating leaf;
    `first`/`last` place exactly one marker and deliberately do **not** clear the existing set, which
    is upstream's behaviour and the point of the two sub-verbs. Upstream's
    `LANG_WAYPOINT_INFO_AISCRIPT` line is omitted rather than faked — `PATH_FROM_EXTERNAL` has no
    store in this port.
  - Two corrections made while in the file. A marker now takes its node's **facing**
    (`wpNode->orientation ? *wpNode->orientation : 0.f`) instead of a hardcoded `0.0`. And
    `summon_waypoint_markers`' doc claimed upstream "prints `LANG_WAYPOINT_VP_NOTCREATED` per failure
    and carries on"; upstream `return false`s on the first failure (`Level2.cpp:2988`, `:3410`). The
    port's carry-on is a **divergence**, now labelled as one rather than claimed as parity.
  - Five mutations were applied to the production code and each killed exactly one new test.
  - **NOT LIVE-VERIFIED, and this one genuinely needs it.** `creature_template` entry 1 carries
    `CREATURE_EXTRA_FLAG_INVISIBLE`, and the port's invisibility gate has no GM exemption at its own
    site — parity holds only because `hidden_from` hoists the GM early-out ahead of it, mirroring
    `Creature::IsVisibleInGridForPlayer`. **So markers are visible and selectable only to a GM with
    `.gm on`.** Every test writes `sim.selections` directly and therefore cannot catch a break here.
    Before the editing leaves land, someone must confirm in-world: `.gm on`, `.wp show on`, click a
    marker, `.wp show info`. If markers cannot be clicked, the whole selected-marker mode is dead.

- **Status 2026-08-05: an upstream bug batch 14 must NOT transcribe — five of the six waypoint
  mutators cannot ever have worked on an entry-origin path.** Verified by reading all six.
  `WaypointManager::AddNode` (`WaypointManager.cpp:568`) computes its DB key as
  `uint32 key = wpDest == PATH_FROM_GUID ? dbGuid : entry;` — plain entry, correct. The other five —
  `DeleteNode` (:602), `SetNodePosition` (:643), `SetNodeWaittime`, `SetNodeOrientation`,
  `SetNodeScriptId` — all compute it as `key = ((entry << 8) + pathId)` and bind THAT to the `Entry`
  column. `(entry << 8) + pathId` is the in-memory `WaypointPathMap` key
  (`WaypointManager.cpp:543`), not a column value, so every one of those five statements matches
  zero rows for any entry above 0. The in-memory half still applies, so upstream's `.wp modify` on a
  template path appears to work and silently reverts on the next reload.
  **One quantity, two computations, and `AddNode` is the one that is right** — the same shape as
  batch 13's `flag`/`flags`, and it must be resolved the same way: port `AddNode`'s form to all six
  and label the divergence at the call site. Blast radius on this database: **620 entry-origin
  paths across 546 entries, 17,131 rows.** The guid arm (`creature_movement`, 53,469 rows) is
  unaffected — it keys on `dbGuid` in all six.
  A second, smaller inconsistency in the same routine, recorded so it is not "fixed" into a bug:
  `AddNode` builds the in-memory node as `WaypointNode(x, y, z, 100, 0, 0)` — orientation **100**,
  the no-facing sentinel — while the `INSERT` it issues writes the `orientation` **argument**. So a
  freshly added node holds no facing in memory and whatever the caller passed on disk, and the two
  disagree until the next reload.

- **Status 2026-08-05: `.wp export`'s filesystem write — DECIDED, not yet implemented.** Upstream
  (`Level2.cpp:3557`) does `std::ofstream outfile; outfile.open(export_str);` on a raw chat token: no
  root, no canonicalisation, no extension check, and no error handling — a failed `open` still prints
  "WP export successfull." A faithful transcription is an arbitrary-file-overwrite primitive driven
  by a chat message, running as the server user, with partly attacker-chosen bytes (a GM sets the
  node floats via `.wp modify` first).
  **The decision is: confine the write to a configured directory**, because the port has already
  answered this exact question twice and answered it the same way both times —
  `playerbot-host`'s `bot_data_path` (a *chat-supplied* name confined to a fixed `BOT_DATA_DIR`,
  rejecting separators, `..` and absolute paths) and `world-core`'s own `Plugins::component_path`
  (configured dir, allowlist charset, explicit `.`/`..` rejection). `world-core` has **zero**
  `std::fs` usage today; this leaf would be the first, and it will not be the one that breaks the
  pattern. A config-gated raw path was considered and rejected: a security control you can turn off
  is a security control that is off.
  Two knowing divergences to carry in the tag when it lands: the confinement itself, and **reporting
  write failures** — reproducing "silently claims success" would be reproducing a bug.

- **Status 2026-08-05: BATCH 14 LANDED. `.wp add`, `.wp modify` and `.wp export` all ship, and
  `#F3` closes.** All 78 absent leaves are now accounted for: 75 shipped, 3 refused with reasons
  (`.pool <id>`, `.loot stats`, `.loot fullstats`).
  - The store gained six mutators mirroring `WaypointManager`'s six (`insert_node`, `delete_node`,
    and `set_node` over the four field edits), plus `PathKey` and `NodeEdit`. They landed WITH their
    callers, not before — see the previous status for why they were written and reverted once.
  - **Two upstream defects are corrected rather than transcribed**, both now written up with
    reproductions and measurements in `docs/porting/UPSTREAM_BUGS.md` (U1, U3) for hand-off to the
    CMaNGOS maintainers:
    - **U1.** Five of upstream's six `WaypointManager` mutators bind `((entry << 8) + pathId)` — the
      in-memory `WaypointPathMap` key — to the `Entry` COLUMN. `AddNode` alone unpacks it to the
      bare `entry`. So `.wp modify` on an entry-origin path matches zero rows upstream, mutates
      memory anyway, and silently reverts on the next reload. 620 entry-origin paths, 546 entries,
      17,131 rows. `AddNode`'s form is ported to all six.
    - **U3.** `.wp export`'s entry-origin `DELETE` carries no `PathId` and its `INSERT` column list
      omits it, so applying an exported file deletes EVERY path of that entry and brings the
      exported one back as path 0. 38 entries carry more than one path — 112 paths, 1,222 rows.
      `PathId` is emitted in both statements here.
    - Two smaller ones are recorded but not reachable from this port: **U2**
      (`waypointOriginTables[4]` names a `movement_template` table that exists in no DDL; origins 0,
      3 and 4 are refused uniformly here, which is `AddNode`'s own rule) and **U4** (`AddNode`
      stores the no-facing sentinel in memory while its `INSERT` writes the caller's facing; one
      value is kept here). **U5** — export printing success over a failed `open` — is not
      reproduced either: write failures are reported.
  - **`.wp export` writes into a configured directory** (`Wp.ExportDir`, default `wp-export`),
    resolved through `Wp::export_path`, which is modelled verbatim on `Plugins::component_path`. A
    knowing security divergence, argued at the call site, and the third time this port has confined
    a caller-supplied name rather than trusting it.
  - The gap semantics are ported exactly: `insert_node` walks only the CONTIGUOUS run from the
    insertion point, as `AddNode`'s `do { swap } while (find->first == nextPoint)` does, and returns
    the bumped ids DESCENDING so no `point = point + 1` lands on an id a higher row still holds. The
    test fixture is gapped on purpose — only 8 live paths are, so a contiguous fixture passes
    against a naive tail-shift.
  - Sixteen SQL statement shapes were dry-run against the live database inside a transaction and
    rolled back. All are runtime `sqlx::query` — every one is an `execute` with no result columns,
    and the table is chosen at runtime from the origin, so a macro would buy an arity check for
    twelve hand-authored `.sqlx` files. `waittime` is `bigint` in both tables and is bound `i64`;
    `creature_movement.id` is `bigint` while `creature_movement_template.entry` is `integer`, so the
    two arms bind different widths.
  - Eight mutations were applied to the production code and each killed its own pin — including the
    tier one: folding `export` into the GAMEMASTER arm compiles and passes every functional assert
    while silently dropping the leaf a tier, and `rules/gm-tier-from-table.yml` does not catch it
    (it is scoped to `bin/**`).
  - **LIVE-VERIFIED 2026-08-05**, headless, via `AdminService::RunGmCommand` (drive) plus the
    read-only inspect service (observe) — no WoW client needed for the argument-addressed leaves:
    - `.wp add 134` on a live Ironforge Guard appended **node 12 at the issuing GM's exact position
      and facing** (`-4893.18, -899.76, 501.96`, ori `-2.8665`), path 11 → 12, row present in
      `creature_movement`. Append semantics correct: `max(point) + 1`, not `count + 1`.
    - `.wp export ifguard134 134` wrote `wp-export/ifguard134` — **the confined directory, so the
      `Wp::export_path` divergence works** — and all 12 emitted rows were diffed against the table:
      byte-identical. The guid arm correctly carries **no** `PathId` (U3's fix is origin-correct).
    - `.wp show`'s marker summon fired as `.wp add`'s tail: **12 `VISUAL_WAYPOINT` creatures**
      standing on the 12 nodes, observed through `entities_near`.
    - `.wp show info` parsed and dispatched, which is also what proved the running binary was the
      batch-14 build rather than a stale one.
    Test mutations were reverted (node 12 deleted, export artifact removed, `wp-export/` gitignored).
    **What is still unverified is only the marker-CLICK path** — `.wp modify` and `.wp show info`
    resolve their target from a selected marker, and selecting one needs a real client because
    marker creatures are `CREATURE_EXTRA_FLAG_INVISIBLE` and visible only under `.gm on`.
  - **The live run immediately paid for itself**: `.wp add` refused at first, and the reason was that
    **`load_waypoints` had been failing outright since `4c567334`** — `waittime` decoded as `i32`
    against a `bigint` column, so `paths.waypoint` was empty on every map and no creature in the
    world walked a `creature_movement` path. Fixed in `820e6b1e`; see
    `entities__Creature_movement#F2`'s follow-up. Nothing but a running server could have found it.
  - **Superseded — the risk statement below was written before the live run.** The selected-marker
    mode — which every one of the three leaves resolves through — depends on marker creatures being
    clickable, and they carry `CREATURE_EXTRA_FLAG_INVISIBLE`, so they are selectable only to a GM
    with `.gm on`. Every test writes `sim.selections` directly and therefore cannot catch a break.
    Confirm in-world: `.gm on`, `.wp show on`, click a marker, `.wp show info`, `.wp modify
    waittime 500`, `.wp add`, `.wp export test`.

- Resolution (2026-08-05): FIXED. All **78** absent leaves are accounted for across fifteen
  batches: **75 shipped, 3 refused with reasons** (`.pool <id>`, `.loot stats`, `.loot fullstats`,
  each with measured blockers at their batch). The tier table underneath them is per-leaf and
  transcribed row by row from `Chat.cpp`, and `docgen` regenerates the operator reference from it.
  The headline count stayed 78 throughout, including through the one attempt to re-derive it at 79 —
  which was a category error (`show`'s sub-verbs are not table rows) and is retracted above.
  The three batches that cost the most were the three needing a mutable content store and DB writes:
  `.npc additem`/`delitem` (5), `.link` (13) and `.wp` (14). Each surfaced upstream defects that had
  to be corrected rather than transcribed, and those are collected for the CMaNGOS maintainers in
  `docs/porting/UPSTREAM_BUGS.md` — the `.link` `flags`/`flag` pair and its stray paren (U6), and the
  `.wp` mutator key and export-`PathId` bugs (U1, U3).
  **The one thing this finding cannot close on its own is live verification of the `.wp` marker
  selection path**, which every editing leaf resolves through and which no test can reach; it is
  recorded in the batch-14 status above and in `HANDOFF.md`.

- **Superseded 2026-08-05 — kept for the reasoning.** What batch 14 needed before it landed, and the
  thing deliberately not left behind. The
  three editing leaves (`add`, `modify`, `export`) remain, fully specced at
  `scratchpad/spec-wp-b14.md` — sixteen SQL statements with their exact literal text and per-bind
  types (`creature_movement.id` is `bigint`/`i64` while `creature_movement_template.entry` is
  `integer`/`i32`, so a shared helper over both fails at runtime; `waittime` is `bigint` in both),
  the `PathKey`/`NodeEdit` mutator shapes, and eleven named dead-code hazards.
  The six store mutators were written and then **reverted unlanded**, deliberately: without their
  callers they are dead production code, which is precisely the mistake this registry already made
  once (see the first-draft note above, where the compiler proved three fields dead). They are
  cheaper to re-type from the spec than to review as dead weight. Land them WITH `.wp modify`.
  The gap semantics are the subtle part and the spec's hazard H6 is real: `AddNode`'s swap loop
  walks only the CONTIGUOUS run from the insertion point (`do { swap } while (find->first ==
  nextPoint)`), so inserting at 2 into a path numbered 1,2,3,7 moves 2 and 3 and leaves 7 alone.
  **Only 8 of the live `creature_movement` paths have a gap at all**, so a naive tail-shift passes
  against 2,948 of them — any test must use a gapped fixture.
  What remains for batch 14 is the three editing leaves themselves, and one open decision recorded
  rather than taken: `.wp export` writes a file at a GM-supplied path. That is upstream's behaviour,
  but arbitrary filesystem write from a chat command wants a deliberate call here, not a
  transcription.
  The rest of batch 14 is fully specced at `scratchpad/spec-gm-commands-b13-14.md` §4, including
  `AddNode`'s point-swap chain (it walks only the CONTIGUOUS run and stops at the first gap, issuing
  its `Point+1` updates in reverse), the `scriptid` write that happens even when the id is unknown,
  and `.wp export` writing a file at a GM-supplied path — which is upstream's behaviour but wants a
  deliberate decision here, since it is arbitrary filesystem write from a chat command. The spec is
  `scratchpad/spec-gm-commands-b13-14.md`, read-only and measured. Four things in it change the shape
  of the work and are recorded here so they are not re-derived:
  1. **"`.link` needs a mutable link store" overstates it.** `LinkingStore` is NOT an `Arc` — `MapState`
     owns it by value (`links: LinkingState`), as it does `paths.waypoint`. Both are already
     `&mut`-reachable; only mutation methods and the DB writes are missing. No `RwLock` surgery like
     batch 5's `NpcStore` needed.
  2. **The "three of five `.link` commands cannot have worked" headline is right but its membership is
     wrong.** `edit` and `toggle` are totally broken as described (a `flags` column that does not
     exist — it is `flag`, singular — plus a stray trailing paren in `edit`'s DELETE). But `add` is
     ALSO broken, for a reason nobody named: `creature_linking`'s PRIMARY KEY is `guid` **alone**, so
     re-mastering an already-linked spawn violates it, the write is rejected, and the handler prints
     "Created link" anyway. Reachable against all 1,183 rows. `remove` and `check` are sound.
  3. **A gap batch 14 cannot be written without confronting: `entities::Waypoint` has no orientation
     field at all**, and `load_waypoints` never selects one. Upstream's `WaypointNode` carries
     `std::optional<float> orientation`, where `100.0` is the "no orientation" sentinel
     (`WaypointManager.cpp:239`). Measured over 53,469 `creature_movement` rows: 22,020 carry the
     sentinel, 21,932 carry a real 0 (east-facing, NOT "none" — conflating the two is the trap), and
     9,517 carry another real value. **31,449 real facings are dropped by the loader today**, and
     `.wp modify orientation` has nowhere to land until that changes.
  4. **Security tiers are not uniform within batch 14**: `.wp add`/`.wp modify` are GAMEMASTER but
     **`.wp export` is ADMINISTRATOR**, so it must not get a blanket tier arm. All five `.link` leaves
     are ADMINISTRATOR, and the whole `.link` family has exactly ONE `mangos_string` id between them
     (id 1); every other line is a hardcoded C literal.
  Recommended order: 13 then 14, and consider splitting 14 into 14a (orientation on `Waypoint` + the
  loader) and 14b (the three leaves), because 14 also needs a `TemporarySpawnWaypoint` equivalent that
  does not exist and reaches into `entities/world_load.rs`, outside its nominal file list. Both
  batches need `commands.rs` and `world.rs`, so they stay sequential.
  **The `.link` decision the spec argues for, which a maintainer may want to overrule**: fix the
  column name and the stray paren rather than transcribe them, because the intent is written down
  three times in the same tree (the sibling `add`, the loader, and the DDL), because unlike `.pool <id>`
  the port HAS the data so a fixed handler invents nothing, and because a literal transcription ships
  two commands whose only behaviour is to print success after a rejected statement. Deliberately NOT
  fixed alongside it: no flag-validity check at the command, since upstream has none.
- **Batch 10's headline is not a command — it is that this port has NO group-level instance binding.**
  Upstream's `Group::BindToInstance` (`Group.cpp:1462`) writes a `group_instance` row for 5-mans AND
  raids; here `to_regclass('vanilla.group_instance') IS NULL` and `resolve_raid_instance`
  (`world/instance.rs`) binds each entering member INDIVIDUALLY over the member guid list. So a
  group's raid lock is not one shared object, and it surfaces under each member's own section in
  `.instance listbinds` rather than the group section. `.instance stats`'s `groups bound` counter was
  shipped rather than refused, and the distinction from `.pool <id>` is the point: `.pool` was refused
  because `PoolStore::summaries()` DOES NOT CARRY the fields, so the handler would have invented them;
  `groups bound` is an exact count of every group binding this port actually has. Suppressing it would
  have hidden the model gap instead of exposing it. **Worth its own finding** — the consequences reach
  past this readout.
- **A vacuous fixture was caught by the mutation check, not by review** — the handoff's failure mode #2,
  in the act. The `stats` fixture put the offline holder and the disbanded group on map 36, which the
  fixture `Map.dbc` did not carry, so the `IsDungeon()` filter dropped both rows and the two branches
  the comments claimed to cover (`players bound` excludes an offline holder, `groups bound` excludes a
  dead group) were never exercised. Both mutations passed against unfixed code. Adding map 36 made them
  live and moved `instance saves` 3 → 5, which is itself the correct upstream answer: an offline
  holder's copy is still a `DungeonPersistentState`. Thirteen mutations in all, each failing exactly one
  test; two were re-run independently afterwards.
- Reachability, measured not estimated: **all three DB-backed leaves have ZERO live reach today.**
  `vanilla.instance` and `vanilla.character_instance` are both 0 rows, and all 21,813 characters sit on
  maps 0 (10,928) and 1 (10,885) — not one is saved inside an instance. 33 `instance_template` rows, 8
  of them raids. That is precisely why every pin is a synthesized fixture and why all thirteen were
  mutation-checked: there is no live row to catch a wrong one.
- **Two divergences, both documented at the call site.** (a) `savedata` on a non-instanceable map writes
  nothing: `InstanceData::SaveToDB`'s non-instanceable branch writes `UPDATE world SET data = …` and
  this port has no `world` data table, but the two continent map scripts carry no persisted state, so
  upstream writes `data = ''` and this writes nothing — same observable state. (b) Bind ordering is
  `(map, instance)`; upstream walks an unordered `BoundInstancesMap` and has no order to preserve.
- **Three dispatch premises were wrong, all mine.** (1) `entities/instance_db.rs` cannot host the new
  accessors — `mod instance_db;` (`entities.rs:103`) is PRIVATE and every item is reachable only via the
  `pub use` list, which is in a file the batch did not own; they live in `world/instance.rs` instead,
  with a header naming the preferred home. (2) `secs_to_time_string` is the long form and was not
  reused — and while checking it, the port's long form turned out **not faithful either**: upstream
  emits `" Day(s) "`/`" Hour(s) "` with trailing spaces and ends seconds with `" Second(s)."`
  (`Util.cpp:225`), where the port joins with `" "` and drops the period. Pre-existing, in the shutdown
  notice path, untouched. (3) The `listbinds` player section is not one store: it is `character_instance`
  rows (permanent AND non-permanent) PLUS the `InstanceOwner::Player` soft bindings.
- Near-miss worth recording: `dbc.maps` is `pub`, so `MapEntry::name` (`m_MapName_lang`) is reachable
  without touching `crates/dbc`. `Dbc::map_internal_name` is `m_Directory` and would have printed
  `ShadowfangKeep` for `Shadowfang Keep`.
- **`.pool <id>` was refused rather than shipped.** `HandlePoolInfoCommand` needs the pool template's
  auto-spawn flag and max limit, the mother-pool link, and the explicitly-chanced / equal-chanced
  member split; `PoolStore::summaries()` exposes only id and limit. The parse arm was REMOVED rather
  than left pointing at a handler that would lie. `.pool` still parses `list` and `spawns <id>`.
- Divergence recorded while landing `.los`: upstream prints Normal (M2 blocking) and M2 (M2 ignored)
  separately. This port's navmesh is built with `doodads = 0`, so there is exactly one answer and both
  columns show it. Documented at the handler.
- **The dot-command entry gate now blocks the PLAYER-tier leaves.** `try_gm_chat_command`
  (`world.rs:47537`) requires `gm_level > 0`, so `.save`, `.start`, `.dismount`, `.combat list` and
  `.wr` are correctly tiered at PLAYER but still unreachable for a plain player. Pre-existing (`.wr`
  predates this work); opening it exposes the dot-command surface to all 21,813 characters and wants
  the rest of the SEC_PLAYER set (`.help`, `.commands`, `.server info`) first. Filed as `#F8`.
## F5: `required_level()` assigns security tiers per family, upstream assigns them per leaf [severity: major]
Filed 2026-08-03 from the full command-table walk. Not a missing command — wrong authorisation on
commands that exist.
- C++: every row of `Chat.cpp`'s tables carries its OWN `SEC_*` column, so sibling leaves under one
  parent routinely differ.
- Rust: `required_level()` (`crates/world-core/src/commands.rs:940-1032`) matches on the sub-enum
  wholesale — e.g. `Self::Modify(_) => security::MODERATOR` sweeps up all 21 `.modify` variants.
- Difference: **50 leaves have the wrong tier, and 21 of those are privilege escalations.** Verified
  by number, both sides: `.gm` (the bare `.gm on|off`) is `SEC_ADMINISTRATOR` at `Chat.cpp:305` and
  `security::MODERATOR` at `commands.rs:967` — **a moderator can `.gm on` and become invulnerable.**
  Also escalated: the twenty `.modify` stat/combat leaves (ADMINISTRATOR → MODERATOR),
  `.modify rep|standstate|gender` (GAMEMASTER → MODERATOR), `.damage` and `.explorecheat`
  (ADMINISTRATOR → GAMEMASTER), `.distance`/`.guid`, and `.npc info|threat|playemote|addweapon`
  (ADMINISTRATOR → GAMEMASTER). The remaining 29 are over-restrictions — `.combat list` and
  `.dismount` are `SEC_PLAYER` upstream but GAMEMASTER here.
- Suggested fix: a per-invocation tier table transcribed from `Chat.cpp`, replacing the family arms.
- Reachability: any account at MODERATOR or above. Fix BEFORE the absent-command batches — each one
  appends to `required_level()` and deepens the grouping bug.
- Owner slice: `crates/world-core/src/commands.rs`.
- Resolution: fixed. `required_level()` (`commands.rs:1064`) is now a per-leaf table transcribed row
  by row from `Chat.cpp`'s `getCommandTable()` and every sub-table, replacing the family arms.
  **53 invocations were wrong: 33 escalations closed and 20 over-restrictions relaxed.**
- The mechanism was verified before the transcription, not assumed: `ChatHandler::FindCommand`
  (`Chat.cpp:1377`) skips `isAvailable` for any entry carrying `ChildCommands` — *"not checked for
  subcommands case because parent command expected have most low access that all subcommands
  always"* — so **only the leaf row's `SEC_*` gates anything**, which is exactly what the port's
  family grouping got wrong. `Common.h:122` confirms `SEC_PLAYER=0 / MODERATOR=1 / GAMEMASTER=2 /
  ADMINISTRATOR=3`.
- The sharpest, verified by hand on both sides: the bare `.gm on|off` row is
  `{ "", SEC_ADMINISTRATOR, …, HandleGMCommand }` in `gmCommandTable`, against `security::MODERATOR`
  in the port — **a moderator could `.gm on` and become invulnerable.** Also raised: the 19
  implemented `.modify` stat/combat leaves and `.modify rep|standstate|gender`, `.distance`, `.guid`,
  `.damage`, `.kill`, `.explorecheat`, `.npc info|threat|playemote|addweapon`, and every
  `.scourge` row. Relaxed: `.combat list` and `.dismount` to PLAYER, `.taxicheat`/`.mount` and
  `.npc say|yell|textemote|whisper` to MODERATOR, `.learn all_lang|all_default` to MODERATOR,
  `.learn all_gm|all_crafts|all_recipes` and `.lookup event|pool` and the five `.guild` leaves to
  GAMEMASTER.
- **Three corrections to `#F3`'s inventory**, which was itself the third attempt to scope this: it
  said "twenty `.modify` stat/combat leaves" — there are **19** implemented, since
  `spellpower|spellcrit|meleehaste|rangehaste` are still refused at the parser (that is `#F6`); it
  missed `.scourge` and `.mount` entirely; and **`.morph` and `.mount` have no top-level upstream row
  at all** — `Chat.cpp` has only `demorph` and `dismount`, so both exist solely as
  `modifyCommandTable` rows and take those tiers.
- RED: `every_leaf_carries_its_own_table_tier` — *"`.gm on` must require tier 3"*, `left: 1, right: 3`.
  Re-verified independently by mutation: moving `GmMode` into the MODERATOR arm fails that test alone.
  A stronger property fell out of the rewrite — the match is exhaustive with **no wildcard arm**, so a
  new `GmCommand` variant without a tier is a compile error rather than a silent default.
- Deliberately NOT applied, and recorded rather than done: **`.bot *` stays GAMEMASTER.** Upstream is
  `{ "bot", SEC_PLAYER }` (`Chat.cpp:861`), but that is the player-facing alt controller; this port's
  `.bot` also carries the roster and AHbot operations upstream splits into `.rndbot`/`.ahbot`, both
  `SEC_GAMEMASTER`. Dropping the family to PLAYER on a live 21,813-character realm would let any
  player log bots in.

## F6: `.modify`'s stat family writes update fields; upstream casts QA spells — and four leaves are refused on a false premise [severity: major]
Filed 2026-08-03 from the full command-table walk.
- C++: every `.modify` stat/combat leaf routes through one helper,
  `ChatHandler::ModifyStatCommandHelper` (`Level3.cpp:7142`):
  `target->RemoveAurasDueToSpell(spellId); target->CastCustomSpell(target, spellId, &amount, &amount,
  nullptr, TRIGGERED_OLD_TRIGGERED);` with ids from `enum ModSpells` (`Level3.cpp:7072-7100`).
- Rust: 15 arms write `UNIT_FIELD_*` directly (divergence acknowledged at `commands.rs:540-549`), and
  four more are refused outright at `commands.rs:1333-1335` with
  *"That stat has no field on the 1.12 client and cannot be modified."*
- Difference: **the refusal's premise is false, and the comment above it refutes itself** — it already
  says "the reference only expresses them via custom server auras", which is a description of the fix,
  not a reason it is impossible. Measured against the live DB: **all 23 `ModSpells` rows exist in
  `vanilla.spell_template`**, with ordinary aura types — 15180 → 57 `MOD_SPELL_CRIT_CHANCE`,
  15181 → 138 `MOD_MELEE_HASTE`, 15182 → 140 `MOD_RANGED_HASTE`, 22747 → 13 `MOD_DAMAGE_DONE`. The
  port already has the `CastCustomSpell` base-points seam (`world.rs:3429`, `:18305`).
  A field write also cannot be undone by `.reset mods`, which removes the auras.
- Suggested fix: convert the family to `RemoveAurasDueToSpell` + `CastCustomSpell`, which adds the
  four refused leaves as a consequence rather than as separate work. Do NOT bolt four more field
  writes onto the pile.
- Owner slice: `crates/world-core/src/commands.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed. The `.modify` stat family now does what `ChatHandler::ModifyStatCommandHelper`
  (`Level3.cpp:7142`) does — `RemoveAurasDueToSpell` then `CastCustomSpell(target, spellId, &amount,
  &amount, nullptr, TRIGGERED_OLD_TRIGGERED)` — instead of writing `UNIT_FIELD_*` directly.
  `Modify::Stat`/`Combat`/`SpellHaste` and the `StatKind`/`CombatField` enums collapse into one
  `Modify::Stat { stat: ModStat, amount: i32 }` over a 23-variant `ModStat`. `amount == 0` strips the
  aura and returns, which is the family's own undo.
- **The false-premise refusal is gone.** Every premise held on inspection: all 23 `ModSpells` rows
  exist in `vanilla.spell_template` with ordinary aura types (15180→57, 15181→138, 15182→140,
  22747→13+135, 13372→29, 15170-15176→22, 15177→99, 15178→124, 15179→52, 15183→65, 15184→47,
  15185→49, 15186→51, each checked by number), and all 23 are `SEC_ADMINISTRATOR` in
  `modifyCommandTable`, so the four new leaves needed no new tier arm.
- `CastCustomSpell` became a real shared seam rather than a damage-only one:
  `pending_custom_base_points` went from `HashMap<(guid,spell), i32>` to `[Option<i32>; 3]` (a `None`
  slot is upstream's `nullptr`), read by both `land_spell`'s school-damage arm and
  `apply_spell_auras`. `rolled_aura_values_custom` implements `CalculateSpellEffectValue`'s
  `*effBasePoints - baseDice`, so a custom `bp` lands as exactly `bp` on these `EffectDieSides <= 1`
  templates.
- **A fourth defect found while re-reading the C++, not in the finding:** the old arm resolved through
  `gm_player_target`, silently retargeting a creature selection back onto the GM. Upstream is
  `Unit* target = getSelectedUnit()` and `target->CastCustomSpell(target, …)` — the CREATURE casts on
  itself. Pinned by `modify_stat_lands_on_a_selected_creature_not_the_gm` (RED `left: 0, right: 500`).
- RED: deleting the `cast_custom_spell` call fails
  `the_four_previously_refused_modify_leaves_land_their_auras` (*"SpellCrit must land aura 57 worth
  15"*, `left: 0, right: 15`) and `modify_stat_recasts_the_mod_spell_with_the_typed_amount`.
- Dead code woken: these 23 spells have never been cast on this server. They are `SPELL_ATTR_PASSIVE`,
  so they land through `apply_passive` rather than the visible-slot path, and **all 14 aura types they
  carry were checked for a live consumer before the conversion** — none is a no-op. Newly live: a
  creature caster casting a passive spell on itself.
- `.reset mods` is NOT ported (`ResetCommand` has no `mods` arm). Out of this finding's scope and
  belongs to `#F3`'s missing-command set; the family is self-undoing via `.modify <stat> 0`.

## F7: the GM chat tag cannot be turned off — it is derived from `gm_level`, not a togglable bit [severity: minor]
Filed 2026-08-03 from the full command-table walk.
- C++: `Player::GetChatTag` reads `isGMChat()`, a togglable `PLAYER_EXTRA_GM_CHAT` bit that
  `.gm chat [on|off]` (`Level1.cpp:1967`) flips.
- Rust: `player_chat_tag` (`crates/world-core/src/world/chat_state.rs:410`) computes
  `chat_tag(player.gm_level > 0, …)`, and `online_chat_tag` (`:422`) uses `player.is_gm()`.
- Difference: a GM on this server cannot suppress the `<GM>` tag, which is the entire purpose of the
  command — and the command is absent, so there is not even a way to ask.
- Suggested fix: a `gm_chat` bit in `GmState` that both call sites read; land with `.gm chat` in the
  batch-1 command set.
- Owner slice: `crates/world-core/src/world/chat_state.rs` + `crates/world-core/src/commands.rs`.
- Resolution: fixed. `Player.gm_chat` (`entities.rs:301`) is the `PLAYER_EXTRA_GM_CHAT` bit,
  mirrored onto `OnlinePlayer` via `WorldCommand::SetGmChat`; `player_chat_tag` and
  `online_chat_tag` (`chat_state.rs:410`, `:429`) now read it instead of deriving the badge from
  `gm_level`. `.gm chat [on|off]` is added at ADMINISTRATOR (`gmCommandTable` `chat`).
- RED: `the_gm_chat_badge_follows_the_toggleable_bit_not_the_security_tier` — `left: Gm, right: None`.
  The command's own parse test could only fail as a compile error (`no variant named GmChat`), which
  is stated rather than dressed up as a runtime RED.
- **Two visible behaviour changes, both verified faithful against the oracle rather than assumed:**
  (1) **The badge now defaults OFF.** `World.cpp:601` sets `GM.Chat` to `2`, and `Player.cpp:14739`'s
  case 2 is "save state" — `if (extraflags & PLAYER_EXTRA_GM_CHAT) SetGMChat(true)`. This port
  persists no `extra_flags`, so the bit is never restored: off is the correct resolution, and the same
  one `gm_mode` already gives for `GM.LoginState = 2`. `[gm] chat = 1` restores always-on.
  (2) **Universal language now keys off GM MODE, not the badge.** `ChatHandler.cpp:125` is
  `if (_player->IsGameMaster()) lang = LANG_UNIVERSAL;` — its own comment says ".gmon mode". The port
  keyed it off `matches!(tag, PlayerChatTag::Gm)`, so a GM *tier* alone forced Universal.
- Dead code woken: `config.gm.chat` / `config.gm.chat_level` were dead fields and are now read at
  login (`server.rs:528`).

## F8: the dot-command gate requires `gm_level > 0`, so the SEC_PLAYER commands are unreachable [severity: minor]
Filed 2026-08-03 while landing `#F5`. Exposed by that fix rather than caused by it: before the
per-leaf tier table there was no PLAYER tier in the port at all, so nothing was mis-gated.
- C++: `Chat.cpp`'s tables carry `SEC_PLAYER` rows — `.save` (`Level0.cpp:135`), `.start` (`:65`),
  `.dismount`, `.combat list`, `.help`, `.commands`, `.server info` — and `ChatHandler::ParseCommands`
  runs them for any account, gating each leaf on its own `SEC_*`.
- Rust: `try_gm_chat_command` (`crates/world-core/src/world.rs:47537`) refuses the whole dot-command
  surface unless `gm_level > 0`, so a leaf correctly tiered at PLAYER is still unreachable for a plain
  player.
- Difference: `.save`, `.start`, `.dismount`, `.combat list` and `.wr` are typed by ordinary players
  upstream and answer nothing here. `.start` in particular is the stuck-character self-unstick (spell
  7355), so its absence has a support cost.
- Note: `.wr` was already tiered below GAMEMASTER before this work, so the gate has been masking that
  one for longer.
- Suggested fix: gate `try_gm_chat_command` on the parsed command's `required_level()` rather than on
  `gm_level > 0` — but land it WITH the rest of the SEC_PLAYER set (`.help`, `.commands`,
  `.server info`), because opening the surface with a partial set means players discover a dot-command
  prompt that mostly answers "no such command".
- Reachability: all 21,813 characters once opened; zero today.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/commands.rs`.
- Resolution: fixed. `try_gm_chat_command` now admits any player and `gm_command` applies the parsed
  leaf's `required_level()`, so the SEC_PLAYER commands the per-leaf tier table landed in `2abd13ad`
  are finally reachable. `.help` and `.commands` landed with them, so the surface is not opened onto a
  prompt that mostly answers "no such command".
- The full `SEC_PLAYER` set was transcribed from `Chat.cpp` rather than guessed — 14 rows. Ported:
  `.combat list`, `.dismount`, `.save`, `.start`, `.wr`, plus the two new. `.bot` is at GAMEMASTER by
  the recorded `#F5` divergence. **Not ported, named rather than skipped silently:** `.server info`,
  `.server motd`, bare `.account` (prints your access level), and `.swapspec` (a dual-spec CMaNGOS
  extension). Parent rows carrying `SEC_PLAYER` (`account`, `gm`, `server`, `movement`, `combat`) gate
  nothing — `FindCommand` skips `isAvailable` for any entry with `ChildCommands`.
- **The refusal shape changed, deliberately, and it is named in the code.** `FindCommand` `continue`s
  over an unavailable leaf, the walk falls off the end, and `ExecuteCommand` answers `LANG_NO_CMD` — so
  a tier-refused command is indistinguishable from a typo, and the port now says "There is no such
  command." where it used to say "You do not have permission to do that." That matches upstream for a
  top-level leaf; upstream's SUB-table case answers `LANG_NO_SUBCMD` plus the parent's filtered child
  list, which this port's flat parser cannot produce. Pinned by
  `a_command_above_your_tier_is_refused_as_unknown_not_as_forbidden`.
- The new 77-row `COMMAND_TABLE` backing `.help`/`.commands` is load-bearing and audited mechanically —
  parse heads ∆ table = ∅ in both directions — so the listing cannot drift from what the parser
  accepts.
- Dead code woken: the dot-command surface is now reachable by all 21,813 characters, so every
  `ParseError::Usage` string, every `gm_reply` and the whole tier table are on a player-reachable path
  for the first time.
- Deliberately NOT modelled: `CONFIG_BOOL_PLAYER_COMMANDS` (`World.cpp:727`, default `true`) — the
  port behaves as the default. And `.help <parent>` does not list children, because the parser is flat.
- **Needs a human:** the report's "Out of scope: `.server*`" contradicts this finding's own suggested
  fix, since `.server info`/`.server motd` are genuinely player-facing `SEC_PLAYER` rows. Filed as
  `#F9`.

## F9: `gm_player_target` falls back to the issuer on a non-player selection; upstream refuses [severity: minor]
Filed 2026-08-03 while verifying `#F1`'s fix. `#F1` itself is correct and closed — this is the one arm of
`getSelectedPlayer` it does not reproduce.
- C++: `ChatHandler::getSelectedPlayer` (`classic/src/game/Chat/Chat.cpp:2158-2169`) returns
  `GetPlayer()` ONLY when no guid is selected; with a guid selected it returns
  `sObjectMgr.GetPlayer(guid)`, which is `nullptr` for a creature/gameobject. Every `.modify` leaf then
  refuses: `Player* chr = getSelectedPlayer(); if (chr == nullptr) { SendSysMessage(LANG_NO_CHAR_SELECTED);
  SetSentErrorMessage(true); return false; }` (`classic/src/game/Chat/Level1.cpp:687-693`,
  `HandleModifyHPCommand`; the money/mana/speed leaves are identical).
- Rust: `gm_state::gm_player_target` (`crates/world-core/src/world/gm_state.rs:75-83`) does
  `sim.selections.get(&player_guid).copied().filter(|&t| matches!(map.get(t), Some(Entity::Player(_)))).unwrap_or(player_guid)`
  — the `.filter` collapses a non-player selection into the self-fallback instead of into a refusal. Its
  doc comment justifies this with "the handlers' `if (!target) target = GetPlayer()` self-fallback",
  which no `.modify` leaf in `Level1.cpp` actually has.
- Difference: a GM who has a creature (the usual state while working on an NPC) targeted and types
  `.modify hp 5000` / `.modify money 100000` silently applies it to HIMSELF, where upstream answers
  "No character selected" and does nothing. GM-only, but it is a silent wrong-target write on
  money and health rather than an error.
- Reachability: any GM session with a non-player selection; `gm_player_target` is the shared helper for
  `.modify money/hp/speed` and `gm_set_power`'s `.modify mana/rage/energy`.
- Suggested fix: return `Option<ObjectGuid>` (self only when `selections` holds nothing) and have the
  four arms reply `LANG_NO_CHAR_SELECTED` on `None`, the way `gm_creature_target`
  (`gm_state.rs:88-99`) already refuses-with-a-reply for `.npc`.
- Owner slice: `crates/world-core/src/world/gm_state.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed — **and this finding's scope was wrong.** It says "have the four arms reply".
  There are **38** call sites, and they do not all refuse the same way. All 50 `getSelectedPlayer()`
  uses across `Level0/1/2/3.cpp` + `debugcmds.cpp` were classified against their own handler bodies:
  some refuse with `LANG_NO_CHAR_SELECTED` (116), some with `LANG_PLAYER_NOT_FOUND` (499), and four
  have a **genuine** self-fallback that must be kept — `.additem`, `.additemset`, `.taxicheat` and
  `.honor show`.
- **A second divergence found while checking the premise:** `.modify drunk`. Upstream
  `HandleModifyDrunkCommand` (`Level1.cpp:1951`) is `m_session->GetPlayer()->SetDrunkValue(drunkMod)`
  — it never reads the selection, so a GM can only ever make *himself* drunk. The port routed it
  through the selection. Now uses `player_guid` unconditionally.
- RED: *"`.modify money` must not pay the GM instead"*, `left: 101000, right: 1000`, with
  `taxicheat_still_falls_back_to_the_gm_on_a_creature_selection` passing in the same run so the change
  is discriminating rather than blanket.

## F10: `.server info` / `.server motd` are SEC_PLAYER rows the report calls out of scope [severity: minor]
Filed 2026-08-03 while landing `#F8`. **Needs a human decision, not a fixer** — the report contradicts
itself.
- C++: `serverCommandTable` has `{ "info", SEC_PLAYER }` (`Chat.cpp:797`) and
  `{ "motd", SEC_PLAYER }` (`:799`). Both are player-facing: the uptime/version banner and the message
  of the day.
- Rust: absent. `#F8`'s fix opened the dot-command surface to all 21,813 characters, so these are now
  the only SEC_PLAYER rows a player can type and get nothing for (alongside bare `.account`, which
  prints your own access level, and `.swapspec`, a dual-spec CMaNGOS extension this port has no
  counterpart for).
- The contradiction: this report's `# Out of scope` section lists `.server*` as "admin/server,
  correctly not ported", but `#F8`'s own suggested fix asks for the whole SEC_PLAYER set. Both cannot
  hold. `.server info`/`.server motd` are not administration — `.server shutdown`/`.server restart`
  are, and those are `SEC_ADMINISTRATOR`.
- Decide which, then either land the two leaves or narrow the out-of-scope note to the admin rows.
- Owner slice: `crates/world-core/src/commands.rs` + `crates/world-core/src/world.rs`.
- Resolution: **both leaves landed, and the out-of-scope note was narrowed to the admin rows.** The
  judgement call, made explicitly: the report's contradiction resolves at the oracle. `commandTable`'s
  head row is `{ "server", SEC_PLAYER, true, nullptr, "", serverCommandTable }` (`Chat.cpp:946`) — the
  family is player-facing — and inside it `{ "info", SEC_PLAYER }` and `{ "motd", SEC_PLAYER }` sit
  beside `{ "shutdown", SEC_ADMINISTRATOR }`, `{ "restart", SEC_ADMINISTRATOR }`,
  `{ "plimit", SEC_ADMINISTRATOR }`, `{ "exit", SEC_CONSOLE }`. **The tier column IS the scope boundary
  the note was reaching for; the note was applied at family granularity instead of leaf.**
  Neither leaf mutates anything — one prints a read-only banner, the other a string the client already
  sees at login — and after `#F8` opened the dot-command surface they were the only `SEC_PLAYER` rows a
  player could type and get silence for.
- Implemented registry-scoped because the facts are: the world loop owns the online roster, the
  concurrency peak, the process start instant, and the **live** motd — the one admin gRPC `SetMotd` can
  replace. `config.server.motd` is only its seed, so answering from the map task would have printed a
  stale value after any admin change.
- All five reference lines are emitted. One self-correction worth recording: `LANG_USING_EVENT_AI` was
  first dropped on the belief the schema lacked it — wrong. `vanilla.db_version.creature_ai_version`
  exists and reads *"ACID 1.12.x (Classic) for CMaNGOS-CLASSIC"*. Queue counts are hardcoded
  `0 (max: 0)`, which is what upstream reports below its player limit; this port has no login queue.
- `.server shutdown|restart|plimit|set` deliberately still fail to parse, and the test asserts that.

## F11: the world-router dot-command intercept hardcodes tiers instead of consulting `required_level()` [severity: minor]
Filed 2026-08-04 by the batch-11 (`.worldstate`) work, which had to reach this intercept to keep
`.scourge` alive and found it grading its own tiers.
- C++: every leaf's tier lives in one place — the `ChatCommand` table's security column — and
  `ChatHandler::ExecuteCommand` consults exactly that. There is no second gate.
- Rust: `bin/vanilla-world/src/server.rs:2779+` intercepts the world-wide dot-commands (the ones needing
  the `WorldHandle` rather than a map task) and gates each with a **hardcoded literal**:
  `security_level >= world_core::commands::security::GAMEMASTER` and `.. ::MODERATOR`, four of each
  across 8 sites. `required_level()` — the per-leaf tier table `#F5` built precisely so the tiers live
  in one place — is **never called in this file** (`grep -c required_level` → 0).
- Difference, concretely: `.scourge` is gated at `GAMEMASTER` while `scourgeInvasionTable` is
  `SEC_ADMINISTRATOR` throughout (`Chat.cpp:851-858`), so **a gamemaster can currently toggle the
  Scourge Invasion one tier below what upstream requires**. The other seven sites need the same
  leaf-by-leaf check; this one was found because batch 11 had reason to read it.
- Reachability: any account at exactly the GAMEMASTER tier. Not measured against the live account
  table — the accounts DB is outside the world schema this campaign measures against.
- Suggested fix: replace all 8 literals with `cmd.required_level()`, so the tier table is the single
  source of truth for these commands as it already is for the map-task ones. Cheap, but it is a
  behaviour change at 8 sites and wants its own pass rather than being smuggled into a feature batch.
- Owner slice: `bin/vanilla-world/src/server.rs`.
- **My own filing was wrong on the count, and the miscount hid a SECOND divergence pointing the
  opposite way.** There are not 8 tier-gated sites — there are **11 guards across 12 arms**, including
  an entire `ADMINISTRATOR` tier the filing did not know existed. `git blame` puts every arm before
  the filing date, so this was not staleness; I simply undercounted. Batch 12's `.auction` did not add
  a site (it is map-side).
- **The second divergence: `.guild` was gated one tier ABOVE upstream.** All five `guildCommandTable`
  rows and its head are `SEC_GAMEMASTER` (`Chat.cpp:343-347`, `:932`), and the intercept demanded
  `ADMINISTRATOR`. Worse than `.scourge` in one respect: it failed **silently into a misleading
  message** rather than a refusal, because the fall-through reaches a placeholder arm reading
  "Guild commands are handled by the world router" — so a GAMEMASTER saw a confusing reply and
  nothing happened, where upstream creates the guild.
- **A correct second gate already existed**, which is why only 2 of the 12 changed behaviour:
  `gm_state::gm_command` applies `required_level()` on the map side. The router's literals were an
  earlier, redundant and sometimes-wrong gate rather than the only one — so this was far cheaper than
  the filing's "behaviour change at 8 sites" framing implied.
- Resolution: FIXED — the eleven literals are gone. The intercept now takes ONE tier check,
  `Ok(cmd) if security_level >= cmd.required_level()`, hoisted in front of the whole match, so there
  is no per-arm guard left to drift. `.announce`, which carried no literal at all and rode the outer
  `security_level > 0` (correct only because MODERATOR happens to be 1), is now stated like the rest.
  An under-tier command still falls through to `map.chat`, where the map-side gate answers
  `LANG_NO_CMD` — upstream's `FindCommand` likewise skips a row the caller may not use and then
  reports the command as unknown, rather than announcing its existence.
  **Pinned by an ast-grep rule, not only a unit test**, because a unit test can only pin the table and
  would stay green if someone reintroduced a literal. `rules/gm-tier-from-table.yml` bans a tier
  comparison against a `security::` constant under `bin/**`. Mutation-checked: putting one literal
  back makes `ast-grep scan` fail with exactly one hit.
  The rule is scoped to the ADMITTING form (`>=`/`>`) deliberately. An OPCODE handler has no
  `ChatCommand` row to read and legitimately tests the session tier and refuses — upstream's
  `HandleWhoisOpcode` is `if (GetSecurity() < SEC_ADMINISTRATOR)` (`MiscHandler.cpp:1043`), which
  `handle_whois` mirrors. That site is correctly excluded, and `rule-tests/` pins both directions.
  Reachability, measured and honest: **zero accounts sit at MODERATOR or GAMEMASTER today** — all 28
  privileged accounts are ADMINISTRATOR, owning 3 characters — so both divergences were unreachable.
  That set the priority, and it does not close them: the escalation goes live the moment one account
  is provisioned at tier 2, which is exactly the tier "trusted GM, not an admin" lands on, and
  `.scourge` toggles a world event visible to all 21,813 characters.
  4121 tests, clippy clean, `ast-grep scan` clean.

# Acknowledged divergences
- Idiom translations are clean: manager singleton → owned `World` map task; `getSelectedUnit`
  → `gm_target`/`selections`; `LANG_NO_CMD`/`LANG_NO_PERM` → `gm_reply` strings; tier check
  via `required_level()` mirrors the table's `SEC_*` columns (verified MODERATOR=1,
  GAMEMASTER=2, ADMINISTRATOR=3 vs Common.h ordering — correct).
- `.die` deliberately refuses without a selection rather than self-killing — matches
  `HandleDieCommand` (no self fallback). `world.rs:30193`.
- `.quest start` is a test-only affordance with no C++ counterpart, documented as such; not a
  divergence.
- `.scourge on|off` maps a server worldstate command to a GM command — documented; behavior
  (arm/stop Scourge Invasion) preserved.
- account/server/**admin** commands (`.account`, `.ban`, `.reload`, `.ticket`, `.send`
  mass, `.kick`, `.mute`) correctly absent per do-not-port scope — NOT flagged.

# Deferred (tracked)
None — KNOWN lists no "Missing — owners" entries for GM commands; the absences in F3 are
therefore untracked, not deferred.

# Ledger & tag discrepancies
- MEMORY note [[m4gm-commands]] / "M4.gm GM commands": claims "full in-world command set
  (spawning/.tele/.lookup incl.)". Reality: a curated subset (~33 leaf commands) is
  implemented; the bulk of `.modify`, `.npc`, `.go`, `.gobject`, `.learn` sub-tables and many
  top-level utility commands are absent (F3). The claim should be narrowed to the supported
  list, with the remainder tracked.
- `commands.rs` module doc says "Names, argument shapes, and security tiers match the
  reference's command table" — true for what exists, but the implied completeness is not.
- Provenance tags checked: each `GmCommand` variant's `upstream:` tag points at a real
  `Handle*Command`/table; the `security::*` constants correctly cite `Common.h AccountTypes`.
  No mis-tagged constants found in this slice (no wire/movement constants here beyond
  `SMSG_CLEAR_COOLDOWN = 0x01DE` and field offsets UNIT_HEALTH=22/MAXHEALTH=28/POWER1=23/
  MAXPOWER1=29/OBJECT_SCALE_X=4, which match the 1.12 UpdateFields).

# Out of scope
`.account*`, `.ban/.unban/.baninfo/.banlist`, `.server*`, `.reload*`, `.ticket*`, `.send mass`,
`.kick`, `.mute/.unmute`, `.gmannounce`, `.pdump`, `.loadscripts`, `.quit` — admin/server,
correctly not ported.

# Coverage
- C++ in-world leaf commands in slice: ~140 (modify×41, npc×30, go×11, gobject×9, learn×10,
  lookup×15, quest×3, plus ~20 top-level utilities). Mapped to a Rust `GmCommand` variant: 33.
  Faithful where present; one behavioral divergence (F1) + speed-scope note (F2); the large
  remainder absent and untracked (F3).
- Delegated (wow_srp/gtker): none — these are gameplay handlers, no wire crate delegation
  beyond raw `broadcast_raw_near` field writes (verified against UpdateFields offsets).
- Tests run: none executed (read-only audit). The parser's own unit tests
  (`commands.rs:571-662`) cover additem/modify/scourge/tiers and pass per repo state.
