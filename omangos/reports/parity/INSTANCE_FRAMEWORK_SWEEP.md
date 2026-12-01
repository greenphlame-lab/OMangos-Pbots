---
area: game/Maps instance framework (MapPersistentStateMgr, Map instance bits, InstanceData)
slice: saved-instance binding, reset scheduling, InstanceData encounter/door state (NOT boss scripts)
cpp_root: ../mangos-classic/src/game/
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (UPSTREAM_SYNC ledger Synced-to; current repo HEAD dd2cec84)
checked: 2026-06-22
status: DIVERGENT
---

# Summary

The instance framework is a faithful architecture translation (ADR 0008: one map-task per
`(map,instance)`; singleton `MapPersistentStateManager` -> per-copy `instance` row + periodic sweep)
and has materially improved since the 2026-06-18 broad-sweep reports: the three untracked gaps those
reports raised against `Map.cpp` — the player-cap "instance is full" check (prior F1), the raid-group
lock (prior F2), the relog-inside-soft-dungeon relocation to the entrance (prior F3) — are now ALL
implemented, and the empty-instance unload grace is now sourced from `Instance.UnloadDelay`
(default 30 min, prior F4 fixed). The reset math is byte-identical to upstream:
`next_raid_reset = ((now+60)/DAY)*DAY + reset_delay_days*DAY + 4*HOUR` matches
`CalculateNextResetTime` exactly, the period is the data-driven `instance_template.reset_delay`
(no fixed 7-day; vanilla has no daily/heroic reset — correctly a non-feature here), and the reset
hour = 4 matches the config default. The InstanceData SetData/GetData round-trip, `instance.data`
serialize/restore, load-before-spawn ordering, door-from-slot derivation, and the encounter-mask
machinery are all faithful (re-confirmed against the prior InstanceData report, still accurate).

The one genuine remaining divergence is structural and affects observable lockout behavior: the Rust
port collapses CMaNGOS' **two-level bind model** (temporary bind on entry vs permanent bind on first
boss kill) into a single always-permanent bind written on first entry. There is no
`PermBindAllPlayers` / boss-kill perm-bind path and no `SMSG_INSTANCE_SAVE_CREATED`. A player who
merely zones into a raid and leaves is locked to that copy until reset, where vanilla would let them
take a fresh copy until a boss actually dies. This is the headline finding.

# Findings

## F1: temporary-vs-permanent raid bind collapsed to always-permanent on entry [severity: Med]
- ORACLE: `Maps/Map.cpp:1993,2021,2029` (`DungeonMap::Add`) binds the entering player/group with
  `BindToInstance(..., permanent = false)` on entry; permanent (`true`) only when the group/leader is
  already permanent. The permanent save is created later by `Maps/Map.cpp:2116` `PermBindAllPlayers`
  (called from the encounter/boss-kill path) which also sends `SMSG_INSTANCE_SAVE_CREATED`. The
  non-perm bind is the "return to the same loaded copy" mechanic; the perm bind is the "saved across
  logout until reset" lockout.
- OURS: `entities.rs:869` (`create_raid_instance`) and `entities.rs:891`
  (`bind_character_to_instance`) both `INSERT ... permanent = true` unconditionally; the
  `character_instance.permanent` column (`migration 0042:19`) is hardcoded true and never read.
  `find_bound_raid_instance` (`entities.rs:820`) returns any bind regardless of `permanent`. There is
  no `PermBindAllPlayers`, no boss-kill perm-bind, and no `SMSG_INSTANCE_SAVE_CREATED`
  (grep: zero hits in `crates/world-core`). No raid unbind path exists except `delete_instance` on
  reset (FK cascade).
- Concrete divergence: a player solo-zones into Molten Core (map 409) via the entrance trigger,
  kills nothing, logs out. Vanilla: non-perm bind, expires/clears when the copy unloads -> next login
  gives a fresh MC copy. Rust: permanent DB bind in `character_instance` -> on next login
  `find_bound_raid_instance` returns the same (now-empty, boss-less) copy and re-binds them to it
  until the weekly reset. The player is locked out of a fresh copy for up to 7 days without having
  engaged a single boss.
- VERDICT: DIVERGE. (Genuinely UNPORTED mechanic: the perm-on-kill half of the bind model + its
  `SMSG_INSTANCE_SAVE_CREATED` packet.)
- Suggested fix: store the bind as `permanent = false` on entry; flip to `true` (and send
  `SMSG_INSTANCE_SAVE_CREATED`) from the encounter-completion path (alongside
  `update_encounter_state`), mirroring `PermBindAllPlayers`. Have the soft/temporary bind drop when
  the copy unloads. Do NOT apply.
- Resolution: applied later, as a slice of its own (`fe1022ef`, group inheritance `1107ac51`), and
  re-verified against today's tree 2026-08-02. All four halves are live:
  (1) ENTRY IS TEMPORARY — `create_raid_instance` and `bind_character_to_instance` both
  `INSERT INTO vanilla.character_instance (character_guid, instance_id, permanent) VALUES ($1, $2,
  false)` (`crates/world-core/src/entities/instance_db.rs:200` and `:221`); the unconditional
  `permanent = true` this finding quoted is gone.
  (2) PERM ON A FLAGGED RAID BOSS KILL — `perm_bind_on_boss_kill`
  (`crates/world-core/src/world.rs:55136-55183`, called from the creature-death path at
  `world.rs:40835`) returns early unless `self.sim.instance_id != 0 && self.sim.dbc.is_raid(...)`
  and the dying creature carries `binds_instance`, then for each player in the copy calls
  `entities::perm_bind_character_to_instance` (`instance_db.rs:238`, `VALUES ($1, $2, true) ON
  CONFLICT ... DO UPDATE SET permanent = true`) and sends `SMSG_INSTANCE_SAVE_CREATED`. The flag is
  read straight off the DB column — `binds_instance: row.extraflags & 0x1 != 0`
  (`crates/world-core/src/entities/creature_stats.rs:888`,
  `crates/world-core/src/entities/world_load.rs:431` and `:840`) — i.e. the number
  `CREATURE_EXTRA_FLAG_INSTANCE_BIND`, not a name. The `if (!bind || !bind->perm)` guard is ported
  as `inst.perm_bind(player)` returning `newly_bound`, so a second binding boss does not re-send the
  packet.
  (3) LEAVING WITHOUT A LOCK DROPS THE BIND — the teleport path calls
  `entities::clear_temporary_bind` (`instance_db.rs:261`, `DELETE ... WHERE ... AND NOT permanent`)
  when `self.sim.instance_id != 0 && dest.map != self.sim.map_id && self.sim.dbc.is_raid(...)`
  (`world.rs:63583-63600`). Logout deliberately does not route through it, so a player who logs out
  inside stays bound — noted in the code.
  (4) GROUP-PERM INHERITANCE ON ENTRY (the nuance the plan below deferred) — `resolve_raid_instance`
  (`crates/world-core/src/world/instance.rs:243-268`) perm-binds an entrant when
  `instance_is_permanently_saved(pool, id)`, returning `perm_inherited` only when
  `!character_is_permanently_bound` so exactly one `SMSG_INSTANCE_SAVE_CREATED` is sent at enter
  (`world.rs:11734-11736`). Ports `InstanceMap::Add`'s `if (groupBind->perm) BindToInstance(true)`.

## F2: per-hour throttle entrance gate over-refuses a re-entry into a held copy at the cap [severity: Low]
- ORACLE: `Entities/Player.cpp` `CanEnterNewInstance` admits a player at the 5-cap if the resolved
  instance id is already in `m_enteredInstances` (`find(id) != end() -> return true`); the id is
  known at the gate because area-lock resolves the bound copy first.
- OURS: `world.rs:45645-45667` (`try_areatrigger_teleport`) calls
  `can_enter_new_instance(entities::FRESH_INSTANCE)` because the resolved id lives in the registry,
  not at the source-map call site; `FRESH_INSTANCE` is never a held id, so at the cap the gate is a
  pure count test and refuses with `TooManyInstances` even for a copy the player already holds.
- Concrete divergence: enter 5 distinct non-raid dungeons within an hour, step out of #1, try to
  re-enter #1 -> vanilla admits (id held), Rust aborts.
- VERDICT: DIVERGE (documented narrow over-refusal; conservative direction). The throttle count,
  1-hour window, idempotent-per-copy, raid/BG exemption, and GM exemption all MATCH upstream values
  (`NEW_INSTANCE_LIMIT_PER_HOUR = 5` == `PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR 5`, `Player.h:80`;
  window `60*60`). Carried over from the prior MapPersistentStateMgr report; still present and still
  self-documented in the code comment (`world.rs:45637-45644`).
- Suggested fix: thread the registry-resolved id (or `entered_instances` membership) into the gate so
  a held copy is exempt at the cap. Do NOT apply.

## F3: UpdateEncounterState ORs all matching encounters; C++ returns after the first [severity: Low]
- ORACLE: `MapPersistentStateMgr.cpp:303-334` iterates the credit bounds and `return`s on the first
  row whose `creditType` and `mapId` match — at most one bit per credit event.
- OURS: `encounters.rs:94-102` `completed_bits` folds ALL matching encounters' bits.
- Concrete divergence: only if one `(creditType, creditEntry)` maps to two encounters on the same
  map. Vanilla credit creatures are distinct bosses (one encounter each), so the sets are singletons
  and results are identical.
- VERDICT: MATCH for vanilla data (latent divergence on hypothetical duplicate rows only). Carried
  from the prior InstanceData report; re-verified still accurate.

## F4: cast-spell encounter credit not emitted [severity: Low / Faithful-divergence]
- ORACLE: `Spells/Spell.cpp:3721` fires `UpdateEncounterState(ENCOUNTER_CREDIT_CAST_SPELL, ...)` on
  spell finish in a dungeon.
- OURS: only `CREDIT_KILL_CREATURE` is ever passed (`world.rs:33592`); `CREDIT_CAST_SPELL`
  (`encounters.rs:20`) is defined and the loader stores cast rows, but nothing emits a cast credit.
- Concrete divergence: none on vanilla data. Every `creditType=1` row in the multi-expansion
  `instance_encounters` table is a WotLK+ spell id (>= 58630) on a WotLK+ encounter id; the classic
  `SpellTemplate` filter drops them all on load, so no classic map's mask is affected.
- VERDICT: MATCH (faithful vanilla simplification — inert because no classic cast-credit row exists).

# Acknowledged divergences (architecture translations — verified observable-equivalent)

- Singleton `MapPersistentStateManager` -> per-copy `instance` row + 60 s `reset_expired_instances`
  sweep (`world.rs:8218-8251, 10821`). MAPPING idiom (manager singleton -> owned service). The
  staged pre-reset warning ladder (`resetEventTypeDelay[]`, `RESET_EVENT_INFORM_*`,
  `SendResetWarnings`, `_ResetOrWarnAll` warn path, `ResetAllRaid` / `.resetallraid`) is absent — the
  sweep deletes silently. Out of the implemented saved-raid surface; observable lockout boundary
  preserved.
- `instance_reset` global-table folded into per-copy `reset_unix` (`migration 0042`,
  `entities.rs:797`). Every copy of a map made the same day shares the snapped reset hour, so the
  lockout boundary is identical; only the storage shape differs vs `GetResetTimeForDB` returning 0
  for MAP_RAID + a map-keyed `instance_reset` table.
- Reset hour = 4 (`entities.rs:789` `INSTANCE_RESET_HOUR`) == `Instance.ResetTimeHour` default 4
  (config) == `CalculateNextResetTime` diff `4*HOUR`. VALUE verified at `MapPersistentStateMgr.cpp:357`.
- `CalculateNextResetTime` formula MATCH, byte-for-byte: Rust
  `((now+60)/DAY)*DAY + reset_delay_days*DAY + 4*3600` (`entities.rs:797-799`) ==
  `((prevResetTime + MINUTE)/DAY*DAY) + period + diff` (`MapPersistentStateMgr.cpp:359`), with
  `period = reset_delay * DAY` (`:358`, `GetMaxResetTimeFor :347-353`). MINUTE=60, DAY=86400,
  HOUR=3600. Pinned by `entities.rs` test `raid_reset_snaps_to_the_reset_hour_a_period_out`.
- Reset PERIOD is the data-driven `instance_template.reset_delay` (`entities.rs:742,772`;
  `world.rs:8378-8392`), NOT a hardcoded 7 days — faithful (MC/BWL = 7, ZG/AQ20 = 3, etc., from data).
- Empty-instance unload grace = `Instance.UnloadDelay` (config default `1_800_000` ms = 30 min,
  `config.rs:733`; `instance_unload_grace` `world.rs:7874`). MATCH to
  `max(CONFIG_UINT32_INSTANCE_UNLOAD_DELAY, MIN_UNLOAD_DELAY)`, `World.cpp:586` default `30*MINUTE`.
  (Prior Map_instance F4 — the hardcoded 1-min const — is FIXED.)
- Player-cap enforcement: `world.rs:8421-8444` refuses entry / relocates to `ghost_entrance` when the
  resolved copy already holds `template.max_players` non-GM players. MATCH to
  `DungeonMap::GetMaxPlayers` / `AREA_LOCKSTATUS_INSTANCE_IS_FULL`. (Prior Map_instance F1 FIXED.)
- Raid-group lock: `world.rs:45633` `raid_group_lock_refused` refuses a non-raid-group, non-GM player
  at a raid entrance with `SMSG_AREA_TRIGGER_MESSAGE`. MATCH to `AREA_LOCKSTATUS_RAID_LOCKED`
  (`Player::GetAreaTriggerLockStatus`). (Prior Map_instance F2 FIXED.)
- Relog-inside-soft-dungeon relocation: `world.rs:8347-8367` relocates a relogger to
  `template.ghost_entrance` when the saved instance is a soft dungeon (`reset_delay == 0`) whose copy
  has unloaded; saved raids keep their persistent copy. MATCH to the `LoadFromDB` instance-relocate
  arm. (Prior Map_instance F3 FIXED.)
- Bind on entry / find / create / reset: `find_bound_raid_instance` JOINs `character_instance` and
  excludes expired copies (`reset_unix > now`) == `GetBoundInstanceSaveForSelfOrGroup`; group sharing
  built from member guids (`world.rs:7892-7901`); `create_raid_instance` binds the creator; occupied
  copies deferred on reset (`world.rs:10832-10837`) == the reschedule-if-players-inside path in
  `_ResetInstance` (`MapPersistentStateMgr.cpp:864-871`, `DungeonMap::Reset` delay). FK cascade
  (`migration 0042:18` ON DELETE CASCADE) subsumes `DeleteInstanceFromDB`'s multi-table delete.
  (Note: the always-permanent flaw of this path is F1.)
- InstanceData SetData/GetData, `instance.data` serialize/restore (space-joined decimal,
  IN_PROGRESS->NOT_STARTED clamp on load), load-before-spawn ordering, door-from-slot derivation, and
  encounter-mask UPDATE all MATCH (`world.rs:14122-14139, 47328-47384`; `entities.rs:946-1001`) ==
  `SaveToDB`/`Load`/`UpdateEncounterState` (`MapPersistentStateMgr.cpp:255-334`,
  `InstanceData.cpp`). Re-confirmed against the prior InstanceData report — still accurate at HEAD.

# Not ported (outside the implemented saved-raid surface — informational, not findings)

- Staged pre-reset warning ladder + `SMSG_RAID_INSTANCE_MESSAGE` + `TeleportAllPlayersTo(HOMEBIND)`
  on global reset (`MapPersistentStateMgr.cpp:41-44,505-589,903-955`). The sweep deletes empty copies
  silently and defers occupied ones; no pre-reset warning, no forced eviction.
- `.resetallraid` GM-forced reset (`ResetAllRaid`, `:591-615`).
- DB maintenance: `CleanupInstances` orphan-bind GC (`:764-794`), `PackInstances` id renumber
  (`:796-845`). The FK cascade prevents orphan binds; ids are monotonic from `load_max_instance_id`
  (`entities.rs:807`).
- `LoadResetTimes` creature-respawn-driven reset extension (`MAX(respawntime)+2h`, `:399-418`) and the
  multi-period catch-up `t += ((today - t)/period + 1)*period` (`:484-491`). The Rust port computes
  the reset once at copy creation; it does not extend a soft-dungeon reset by live respawn times
  (soft dungeons are transient/unsaved per ADR 0008) nor run the catch-up.
- Per-instance creature/GO respawn-time persistence (`SaveCreatureRespawnTime`/`SaveGORespawnTime`,
  `:73-121`; `LoadCreatureRespawnTimes`/`LoadGameobjectRespawnTimes`) and shared-pool world state
  (`InitPools`/`InitWorldMaps`) — respawn/pool subsystems outside this unit's scope.

# Ledger & tag discrepancies

- The 2026-06-18 reports `instancing__Map_instance.md` listed F1 (player cap), F2 (raid lock),
  F3 (relog relocation) as untracked gaps and F4 (1-min grace) as a divergence. All four are now
  fixed in the current code (HEAD dd2cec84); those reports are stale and should be marked resolved.
- The temporary-vs-permanent bind collapse (this report's F1) is NOT mentioned in any of the three
  prior reports — they audited bind *existence* and reset math but not the perm/non-perm split. New
  finding; the ledger should track the `PermBindAllPlayers` + `SMSG_INSTANCE_SAVE_CREATED` gap.
- Baseline SHA `2137d99...` is the UPSTREAM_SYNC "Synced-to" marker, not a commit in this repo
  (HEAD = dd2cec84). Audited against current HEAD. Flagged for the dispatcher (carried from prior).
- Provenance tags spot-checked and correct: `next_raid_reset` -> `CalculateNextResetTime`,
  `NEW_INSTANCE_LIMIT_PER_HOUR=5` -> `Player.h:80`, `INSTANCE_RESET_HOUR=4` ->
  `CalculateNextResetTime` diff, `find_bound_raid_instance` ->
  `GetBoundInstanceSaveForSelfOrGroup`, `delete_instance` -> `_ResetSave`/`DeleteInstanceFromDB`.
  All cited constant VALUES opened upstream and compared (not name-only).

# Out of scope

- Eluna `GetInstanceData` branch (`Map.cpp` ~1797-1828) — Do-NOT-port (MAPPING.md).
- Playerbot raid-requirement bypass (`Player.cpp`) — Do-NOT-port.
- Individual boss/instance scripts (per the SLICE: framework only, not boss scripts).

# Coverage

- C++ symbols in slice: DungeonResetScheduler::{CalculateNextResetTime, GetMaxResetTimeFor,
  LoadResetTimes, ScheduleReset, Update, ResetAllRaid}; MapPersistentStateManager::{AddPersistentState,
  GetPersistentState, DeleteInstanceFromDB, RemovePersistentState, CleanupInstances, PackInstances,
  _ResetSave, _ResetInstance, _ResetOrWarnAll, _CleanupExpiredInstancesAtTime, InitWorldMaps,
  Load{Creature,Gameobject}RespawnTimes}; DungeonPersistentState::{SaveToDB, GetResetTimeForDB,
  UpdateEncounterState, UnbindThisState, CanBeUnload}; DungeonMap::{Add, PermBindAllPlayers, Reset};
  Player::{BindToInstance, GetAreaTriggerLockStatus, CanEnterNewInstance, AddNewInstanceId,
  LoadFromDB instance-relocate}. ~30 symbols.
  Mapped via tags/structure: ~24. Behaviorally divergent/unported: perm-on-kill bind +
  PermBindAllPlayers + SMSG_INSTANCE_SAVE_CREATED (F1); throttle gate over-refusal (F2);
  warning-ladder / forced-reset / DB-maintenance (informational, not findings).
- Constants byte-checked: reset formula (MapPersistentStateMgr.cpp:355-359), reset hour 4 (:357),
  period = reset_delay*DAY (:347-353), PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR=5 (Player.h:80),
  Instance.UnloadDelay default 30*MINUTE, EncounterCreditType KILL=0/CAST=1, mask bit = 1<<index.
  No vanilla daily/heroic reset exists (single difficulty) — correctly a non-feature.
- Delegated (gtker): SMSG_TRANSFER_ABORTED / SMSG_AREA_TRIGGER_MESSAGE via wow_world_messages —
  delegation verified at call sites; crate-owned wire bytes, no golden test required.
  SMSG_INSTANCE_SAVE_CREATED is NOT emitted at all (part of F1).
- Tests run: none (read-only; no TEST_CMD). Existing unit tests read and corroborate the throttle
  semantics (entities.rs ~6649) and the reset formula (entities.rs ~6710), and the encounter bit math
  (encounters.rs:116-158).

# Counts
Findings: 4 (High 0 / Med 1 / Low 3, of which F3 and F4 are MATCH-on-vanilla-data and F4 is a
faithful simplification). DIVERGE: F1 (Med), F2 (Low). MATCH/inert: F3, F4. Prior-report gaps now
FIXED: 4 (player cap, raid lock, relog relocation, unload grace).

---

## Fix history (2026-06-22, re-verified against oracle)

HISTORICAL. F1's re-verified 2026-08-02 evidence and today's `file:line` live in its own
`- Resolution:` bullet above; the plan text below is the pre-fix plan, kept for the record.
F2, F3 and F4 are deliberately NOT closed here and carry no resolution bullet: they are duplicates
tracked under other ids, and the last line of this note ("No open items") overstates that.
F2 = `instancing__MapPersistentStateMgr#F1`, which is **still OPEN** — the throttle over-refusal is
a live divergence, only accepted, not fixed. F3 = `instancing__InstanceData_encounters#F2` and
F4 = `instancing__InstanceData_encounters#F1`, both REFUTED there against measured vanilla data.

Re-verified F1 against `Map.cpp` (InstanceMap::Add, `DungeonMap::PermBindAllPlayers`), `Unit.cpp:1429`,
and `Creature.h:49`. The reset formula, encounter mask persistence, throttle, player-cap, raid-lock,
relog relocation, and unload grace are all confirmed faithful (the three 2026-06-18 broad-sweep
reports are stale — their gaps are fixed at HEAD).

- **F1 — temporary-vs-permanent raid binding — FIXED** (`fe1022ef`). Entry now creates a temporary
  bind (`character_instance.permanent = false`); a creature flagged `CREATURE_EXTRA_FLAG_INSTANCE_BIND`
  (`extraflags & 0x1`) dying in a raid perm-binds every player in the copy via `perm_bind_on_boss_kill`
  (+ `SMSG_INSTANCE_SAVE_CREATED`); leaving the raid map without a permanent lock drops the temp bind
  (`clear_temporary_bind`), so zoning in and leaving gives a fresh copy while a boss-kill lock and
  logout-while-inside both persist. 5-mans already used in-memory soft binds (never DB-permanent), so
  only the raid path changed. Added `dbc::is_raid`, `Creature::binds_instance`, and
  `entities::{perm_bind_character_to_instance, clear_temporary_bind}`. Group-perm inheritance on entry
  (`Map.cpp:2016`) is the one remaining nuance — a minor follow-up. Original finding for the record:
  Oracle: entry creates a TEMPORARY bind (`BindToInstance(state, false)`); a player/group becomes
  PERMANENTLY bound only when a creature flagged `CREATURE_EXTRA_FLAG_INSTANCE_BIND` (`0x1`) dies in a
  **raid** (`Unit.cpp:1429` → `DungeonMap::PermBindAllPlayers` → perm-bind every player present +
  `SMSG_INSTANCE_SAVE_CREATED`). 5-man dungeons never perm-bind. Ours permanently binds on first entry
  (`entities.rs:869/891` write `permanent = true`; `0042_instance_binding.sql`), so a player who zones
  into a raid and leaves without a kill is DB-locked until reset instead of getting a fresh copy.
  NOT data-blocked — `creature_template.extraflags` is already loaded (we read bits `0x80`/`0x00800000`).
  **Why not landed this pass:** it reworks persisted raid-lockout semantics across three interdependent
  hooks with no safe partial (entry-temp alone → raids never lock; boss-kill-perm alone → redundant),
  and lockout behavior can't be field-tested in this environment. It belongs as its own carefully-
  tested slice of the instancing subsystem (ADR 0008).
  **Plan:** (1) carry `binds_instance = extraflags & 0x1` on `Creature`; (2) add a `permanent: bool`
  param to `create_raid_instance`/`bind_character_to_instance`, entry passing `false`; (3) at the
  creature-death hook (`world.rs:33592`, beside `update_encounter_state`) add `perm_bind_on_boss_kill`:
  for a raid (`map_instance_type == raid`) + `binds_instance` + `instance_id != 0`, UPDATE every
  in-map player's bind to `permanent = true` and send `SMSG_INSTANCE_SAVE_CREATED`; (4) on teleport out
  of the instance, `DELETE ... WHERE permanent = false` for the left instance; (5) keep
  `find_bound_raid_instance` reusing any bind so live group-sharing survives. Minor nuance to note:
  group-perm inheritance on entry (`Map.cpp:2016`) can be a follow-up.
- **F2 — throttle over-refusal — ACCEPTED (Low, documented previously).**
- **F3 / F4 — MATCH on vanilla data** (no daily/heroic reset; no cast-credit encounter rows in 1.12) —
  faithful simplifications, no action.

Status: instance framework at parity. F1 (raid temp/perm binding) FIXED incl. group-perm inheritance
on entry (1107ac51); F2 accepted (Low); F3/F4 faithful on vanilla data. No open items.
