# Maps + Chat + BattleGround — upstream triage

counted: 24 of 24

(24 todo lines = 23 distinct SHAs; `4fec0191b` appears once in Maps and once in Chat and was read
for both areas. Every diff below was read with `git show <sha> -- <area>`; nothing was classified
from a subject line.)

Oracle: `../mangos-classic` @ `ead2f062b` (HEAD not moved).
Port read-only at `.` main @ `5b05f5d8`.

---

## PORT (highest risk first)

| SHA | Area | Subject | Rust counterpart | Risk | Why |
|---|---|---|---|---|---|
| `aa09222a2` | BattleGround | AV: Fix honor reward post refactor | `crates/world-core/src/world/battlegrounds.rs:2209-2221` (map-complete payout), `:974-981` (`av_map_complete_honor`), `:3713-3721` (the constant + its doc) | **medium** | **The port replicated this exact bug, knowingly.** Upstream now confirms it is a bug and routes `m_honorMapComplete` through `GetBonusHonorFromKill`. See "Port may share the bug" #1. |
| `2d55ee392` | BattleGround | BG/WSG: Fix flag carrier HUD worldstate using wrong team index | `crates/world-core/src/world/battlegrounds.rs:602-611`, `:2417`, `:2493-2497` | **medium** | **The port has the pre-fix indexing, inverted for every path**, plus a second gap: the drop edge pushes no world state at all. See "Port may share the bug" #2. |
| `227f80670` | Chat | Add combat condition to spell list readout | `crates/world-core/src/world.rs:58007-58017` (`.npc spelllist` handler); field already exists at `crates/world-core/src/spell_list.rs:109` (`SpellListSpell::combat_condition`) | low | Purely additive GM readout. The port's readout is already a reduced form of upstream's — it prints spell id / position / initial / repeat / probability but omits `Availability`, `Flags`, `TargetId`, `TargetComment` **and** the newly added `CombatCondition`. The data is loaded and gating casts (`crates/world-core/src/conditions.rs:1489`), it is just invisible to a GM. Fix is one `format!` arm. |

---

## Port may share the bug

### 1. `aa09222a2` — AV map-completion honor is paid as raw honor, not kill-equivalents

Upstream:

```cpp
-        RewardHonorToTeam(m_honorMapComplete, ALLIANCE);
-        RewardHonorToTeam(m_honorMapComplete, HORDE);
+        RewardHonorToTeam(GetBonusHonorFromKill(m_honorMapComplete), ALLIANCE);
+        RewardHonorToTeam(GetBonusHonorFromKill(m_honorMapComplete), HORDE);
```

**Port, `crates/world-core/src/world/battlegrounds.rs:2212-2221`:**

```rust
let map_complete = av_map_complete_honor(weekend);
if map_complete > 0 {
    for team in [bg_wsg::Team::Alliance, bg_wsg::Team::Horde] {
        shared.av_reward_honor_amount(world, team, map_complete as f32);
    }
}
```

`av_reward_honor_amount` is the raw-honor sink; `av_reward_honor` (`:3729`) is the one that goes
through `honor::hk_honor_at_level`, i.e. `GetBonusHonorFromKill`. Every other AV award in the file
uses `av_reward_honor`. The port even documented the divergence as deliberate at `:3716-3719`:

> Suspected upstream bug (replicated): the constants are named `KILL` and documented as bonus-honor
> *kills*, but `m_honorMapComplete` is passed straight to `RewardHonorToTeam` …

and `reports/parity/bg__BattleGroundAV.md:308-310` records the same suspicion. **Upstream has now
resolved that suspicion: it was a bug.** The fix is to swap `av_reward_honor_amount(.., map_complete
as f32)` for `av_reward_honor(.., map_complete)` and delete/invert the three doc paragraphs at
`:2209-2211`, `:974-976` and `:3713-3719` so they do not keep asserting a bug that no longer exists.

Reachability: `AV_HONOR_MAP_COMPLETE = 0` outside the Call to Arms weekend, so this only pays out
during an AV holiday. Real but gated — hence medium, not high.

Resolution: no longer replicated. The map-completion payout goes through `av_reward_honor` (bonus
honor from kills), as upstream `aa09222a2` does; ported in d5a4eec1. No UPSTREAM_BUGS entry is
needed, since upstream fixed it itself.

### 2. `2d55ee392` — WSG flag-carrier HUD world-state is indexed by the wrong team

Upstream's `wsFlagHUDPickedUp[] = { BG_WS_STATE_FLAG_ALLIANCE (2339), BG_WS_STATE_FLAG_HORDE (2338) }`,
and `BattleGroundWS.h:73` comments it "shows who **captured** the current flag". After the fix,
every pickup/drop/capture site indexes it by `teamIdx` — **the carrying player's team** — not
`otherTeamIdx` (the flag's owning team).

The port derives the same two world states from the **flag's owner**, which is the pre-fix
(inverted) mapping, and does it in three places:

- `crates/world-core/src/world/battlegrounds.rs:602-611` — the on-join snapshot:
  `WS_WSG_FLAG_ALLIANCE ← wsg_flag_icon(game.flag(Team::Alliance))`. Should be lit when an
  *Alliance player* carries a flag, i.e. keyed off `game.flag(Horde)`.
- `:2417` — `WsgEvent::FlagTaken { team }` (where `team` is the **flag's** team) broadcasts
  `wsg_flag_world_state(team)` VISIBLE. Upstream post-fix uses the taker's team (`team.opposite()`).
- `:2493-2497` — `WsgEvent::Captured { team }` (where `team` is the **captor**) broadcasts
  `wsg_flag_world_state(enemy)` INVISIBLE. Upstream post-fix uses `teamIdx` = the captor, i.e.
  `wsg_flag_world_state(team)`.

`WsgEvent::FlagReturned` (`:2429-2432`) happens to agree with upstream — a player only ever returns
his own team's flag, so flag-owner == returner's team there.

**Second, separate gap found while checking this:** `WsgEvent::FlagDropped`
(`crates/world-core/src/world/battlegrounds.rs:2471-2483`) removes the flag aura and sends a chat
line but **broadcasts no world state at all**. Upstream `BattleGroundWS.cpp:246` sets
`wsFlagHUDPickedUp[teamIdx] = BG_WS_FLAG_ICON_INVISIBLE` on the drop edge. In the port the carrier
HUD icon stays lit from pickup until the flag is returned or captured.

Not covered by the existing sweep: `reports/parity/bg__BattleGroundWS.md` F1 was about the
world-state *values* (`ICON_NONE/TAKEN` → `INVISIBLE=1 / VISIBLE=2`) and is FIXED
(`reports/parity/BURNDOWN.tsv:454`). The *index* and the missing drop edge are new.
`bg__BattleGroundHandler#F5` (`BURNDOWN.tsv:436`) correctly notes `SetFlagCarrier` keys by the
flag's owning team — that is `m_flagCarrier[]`, a different array, and is not affected.

Severity: cosmetic HUD only (no score, honor or gameplay effect), but it is player-visible in every
WSG match, and upstream judged it worth fixing.

---

## DEFERRED-LAND

| SHA | Area | Subject | Why it cannot land yet | Risk |
|---|---|---|---|---|
| `86811e7ba` | Maps | SpawnGroup: only mark eligible guids in dungeon for non-squad on first pick | **LANDED 2026-08-06** — the prerequisite and this rider went in together: `GroupSpawnCandidates::chosen_entries` (keyed by group id, never cleared) plus `spawn_groups::dungeon_entry_freeze` / the two-pass dungeon pick in `plan_spawns`. NOTE the original note overstated the effect: `m_chosenEntries[dbGuid]` is re-assigned unconditionally on every pass, so what freezes is WHICH spawn points come back, not which entry each one stands as. Historical note: **Prerequisite missing.** The fix keys off `m_chosenEntries` (`SpawnGroup.h:70`, "dungeon saving for entry per dynguid"). The port has only the *other* map, `m_chosenSpawns`, as `GroupSpawnCandidates::chosen_spawns` (`crates/world-core/src/world/group_spawn_state.rs:30`), and `plan_spawns` (`crates/world-core/src/spawn_groups.rs:390-470`) has no per-dbGuid entry memory at all — so a dungeon group re-rolls which dbGuids and which entries come back on every partial respawn. Landing `m_chosenEntries` first is the real work; this commit is the small rider on top. | medium |
| `62a4459ac` | Maps | SpawnGroup: mark spawn-group linking aggro as no-call-assistance | **NOT PORTABLE — re-triaged 2026-08-06, and the reason is the opposite of "prerequisite missing".** The engage-time assistance call has since landed (`crates/world-core/src/world/assistance_state.rs`), so the *call* this commit modifies now exists. The latch still does not, deliberately: upstream's `SetNoCallAssistance(true)` on each group member exists to make `MarkCallAssistanceOnPull` return `stored == true` on the FIRST of the two `TriggerAggroLinkingEvent`s a pull raises there (`ThreatManager.cpp:483`, then `Unit.cpp:8013`). This port raises exactly one, from `begin_attack`, and fires the assistance call on it unconditionally — so an aggro-together group member already calls for assistance, which is precisely the outcome this commit is arranging. Porting the latch would give it one reachable value (`false`) at its only read and would silence every call. Revisit only if the `ThreatManager::addThreatDirectly` half of `TriggerAggroLinkingEvent` is ever ported, which would restore the two-trigger shape the latch disambiguates. | low-medium |
| `075438014` | Maps | Implement silithus areatrigger with fetchable spawn group by string id | Two missing primitives: `SpawnManager::GetSpawnGroup(std::string const&)` (the port loads `spawn_group.stringid` into `SpawnGroup::string_id`, `crates/world-core/src/spawn_groups.rs:94-96,301`, but has no by-string index) and `Map::GetCreatures(stringId)`. Also **already covered by an older mechanism**: areatrigger 3146 is ported as `HiveTower` at `crates/content/src/world_scripts/areatrigger_scripts.rs:396-432`, which summons the three drones directly with a `TYPE_HIVE` 5-minute gate. Upstream kept `at_hive_tower` in `areatrigger_scripts.cpp` too and added `at_southwind_tower` alongside it, so which one runs is DB-selected. Re-porting is a behaviour swap (quest 1126 gate + broadcast text 8676 + spawn-group-driven spawns), not a bug fix. | low |
| `f8ce5c311` | Maps | [z2835] Refactor PetAI (Maps slice) | The Maps hunk is two accessors on `MapDataContainer` (`GetCreatureSpellTargeting`, `GetPetAutocastSpellList`) that exist only to serve the PetAI refactor in AI/Entities. `GetCreatureSpellTargeting` has no analogue by construction — the port carries targeting inline as `SpellListSpell::target` (`crates/world-core/src/spell_list.rs:111`) rather than a side map. `GetPetAutocastSpellList` needs a pet-autocast table that does not exist in this deployment (`to_regclass('vanilla.pet_spell_list')` and `('vanilla.pet_autocast')` both NULL). Belongs with whoever takes the AI slice. | low |

---

## OUT-OF-SCOPE

Honest no-ops, with the reason each cannot affect this port.

| SHA | Area | Subject | Why it cannot affect the port |
|---|---|---|---|
| `101a87e2a` | Maps | [z2836] Rework CLS formulae (`Map::Initialize(std::mutex* mmapMutex, …)`) | Despite the subject, the Maps diff is purely a mutex threaded through `Map::Initialize` so the two continents' parallel `std::async` init cannot race inside the global `MMapManager`. The port has no global mmap manager; its nav caches are each `parking_lot::Mutex`-guarded — `MESH_CACHE` (`crates/nav/src/backend_rust.rs:174`), `BVH_CACHE` (`:38`), `GO_MODEL_CACHE` (`:88`). The race being fixed cannot exist here. |
| `b080fb69b` | Maps | [z2831] Implement wmogroupid generation alongside zone/area | Adds an `int32* wmoGroupId` out-param to `TerrainInfo::GetAreaFlag` / `GetZoneAndAreaId`, filled from `WMOAreaTableEntry::groupId`. **The port has no WMOAreaTable at all** — `rg -i 'WMOAreaTable\|wmo_area'` over `crates/dbc/src` and `crates/nav/src` is empty — and derives zone/area from ADT chunk area ids (`crates/nav/src/backend_rust.rs:1353`, whose own doc says "`zone_and_area` has no server caller yet"). Pure plumbing with no consumer on either side. |
| `58691a9c2` | Maps | SpawnGroup: fix no reaction on hellfire channelers | The port never had the pre-fix spelling. `MapState::group_aggro` (`crates/world-core/src/world.rs:35627-35658`) already calls `begin_attack(other, target, now)` for every non-fighting member — the shape of the new `EngageInCombatWith` — rather than the old bare `AddThreat`/`SetInCombatWith` quartet. Residual delta is cosmetic: the port keeps a 0-threat `add_threat` for members already in melee where upstream now calls `EngageInCombatWith` unconditionally; that path is a no-op for an already-engaged creature. |
| `978993034` | Maps | Tweak conditional compilation for MinGW | `#ifdef _MSC_VER` → `#ifdef _WIN32` around `localtime_s`. Build-system only. |
| `4fec0191b` | Maps + Chat | Revert some changes of previous commit. Remove spaces between parenthesis | Whitespace-only revert of `77c7d7db2`'s cosmetic half, in a `#ifdef`-guarded `sLog.outBasic` (Map.cpp) and the `Level2.cpp` lookup helpers. |
| `77c7d7db2` | Maps | Remove compilation warnings. Type mismatch | `%u` → `%lu` on a `size_t` in an `sLog.outBasic` debug line. A C `printf` format/type mismatch; Rust's `format!` is type-checked, the class of bug does not exist. |
| `2c1eee653` | BattleGround | Fix compiler warnings about enums and arithmetics (#634) | `static_cast<uint16/uint8>` sprinkled over `ABNodeStatus(teamIndex + BG_AB_NODE_TYPE_*)`, `SpawnEvent(BG_AV_MINE_EVENT + mineId, …)`, `BG_AV_MAX_STATES` products and `m_queuedGroups[…][BG_QUEUE_NORMAL_ALLIANCE + teamIdx]`. Every value is unchanged; C++ enum-arithmetic warnings only. The port models these as enums matched exhaustively, not as integers added together. No overlap with the open `bg__BattleGroundQueue` findings — the queue hunk here is three index expressions, not logic. |
| `2872ec958` | BattleGround | Code quality : overrides (#632) | Deletes three empty `virtual ~BattleGround{AB,AV,WG}Score() {}` destructors. C++ inheritance hygiene. |
| `b4d553c82` | BattleGround | Fix compilation warnings … arithmetic on dif enums | One-line cast inside `BattleGroundAV::GetWorldStateType`; superseded three commits later by `2c1eee653`. Same value. The port's AV world-state helper is a match, not `teamIdx * MAX_STATES + state`. |
| `6494f8927` | Chat | Fix commands lookup.account and lookup.player | `.lookup account {email,ip,name,all}` / `.lookup player *` are **not ported**: `LookupKind` (`crates/world-core/src/commands.rs:1925-1952`) has arms for item/creature/object/quest/spell/tele/skill/area/faction/taxinode/itemset/event/pool and no account or player arm. The commands also query the login DB's `account_logons`, which does not exist here (`to_regclass('vanilla.account_logons')` → NULL). |
| `ebdb5ec0f` | Chat | Follow comments to PR. ORDER BY come back, limit renamed | Same command family as `6494f8927`; not ported. |
| `8b02461a1` | Chat | Remove email field from lookup player email command result | Same command family; not ported. Note `mangos_string` 328 (`LANG_LOOKUP_PLAYER_ACCOUNT`) is declared in `crates/world-core/src/lang.rs:538-539` but nothing consumes it. |
| `12723531c` | Chat | Move ChatHandler functions from CliRunnable to Chat | 496 lines moved verbatim so the game library links without `CliRunnable.cpp`. Pure C++ TU layout. |
| `cfadfaf3a` | Chat | Refactor: Make function for generating Bitmasks | `(1 << (RACE_HUMAN - 1))` → `convertEnumToFlag(RACE_HUMAN)` in `raceMaskNames`. Identical values, no behaviour. |
| `fd48bcae0` | Chat | Fix crash in changed `LANG_GO_MIXED_LIST_CHAT` + `HandleGameObjectNearSpawnedCommand` | The port's `.gobject near` / `nearspawned` handler (`crates/world-core/src/world.rs:58210-58252`) builds its own plain lines — `"  guid {guid}, entry {entry}, {dist:.1} yd"` — and never touches `mangos_string` 517 or the `\|Hgameobject:` chat link. It structurally cannot have the format-arg-count crash. |
| `ebe93d6b9` | Chat | Chat: Fix gobject near for dyngo link | Same handler, same reason. Upstream's substance (report the *dynguid* of the loaded object, not the spawn dbGuid, so the link is clickable) has no counterpart because the port's readout carries no link at all. |

### Note for the freshly landed locale layer

Neither `fd48bcae0` nor `ebe93d6b9` touches `GetSessionDbLocaleIndex` or `LocalizedPacketDo`, so
nothing in this slice lands on the new locale code. **None of the 24 commits do** — I grepped the
nine Chat diffs for both symbols and got no hits. The only locale-adjacent detail is the DATA
coupling below.

---

## DATA

Two SQL couplings, neither of which is a commit in this slice — both are consequences of commits in
it, and both would have to be checked before the corresponding C++ change could ever be carried.

- **`mangos_string` 517 (`LANG_GO_MIXED_LIST_CHAT`)** — `fd48bcae0` adds an eleventh `printf`
  argument (a second `entry`, for a `\|Hgameobject:dynguid:entry\|h` link), which means the upstream
  SQL repo changed row 517's format string. This deployment still has the **ten**-argument form:
  `%d%s, Entry %d - \|cffffffff\|Hgameobject:%d\|h[%s X:%f Y:%f Z:%f MapId:%d]SpawnGroup:%u\|h\|r`.
  Only relevant if the `.gobject near` readout is ever rewritten to use the localized string.
- **`spawn_group.stringid`** — `075438014` needs a row tagged `SILITHUS_HIVE_ASHI_TRAP_AREATRIGGER`
  plus the matching `string_id` entry. `vanilla.spawn_group` does carry a populated `stringid`
  column (13 non-zero rows here: Badlands/STV quest waves and the eight Ruins of Ahn'Qiraj Rajaxx
  waves), so the column exists but the Silithus row does not.

No commit in this slice is itself a DATA-only change.

---

## Not read

None. All 24 todo lines were read as diffs.

### Caveats on what I did *not* do

- I did not run any build, test, `cargo`, `just`, or `git worktree` command, and did not move the
  oracle's HEAD. Nothing outside this file was written.
- The two "port may share the bug" findings were established by reading the Rust and the C++ side by
  side, **not** by running the server. Neither has been observed live.
- The `86811e7ba` prerequisite claim ("the port has no `m_chosenEntries`") rests on reading
  `plan_spawns` and `GroupSpawnCandidates` in full plus a repo-wide grep; if per-dbGuid entry memory
  lives somewhere I did not look, that classification would move from DEFERRED-LAND to PORT.
- I did not audit `BattleGroundQueue` beyond confirming `2c1eee653`'s hunk there is three cast-only
  index expressions, so I cannot say whether the open `bg__BattleGroundQueue` findings are affected
  by anything else in this range.
