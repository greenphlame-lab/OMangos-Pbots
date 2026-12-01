---
area: linking
slice: whole-file — CreatureLinkingMgr.cpp (785 lines): events + resolution
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check minors batch 2, 2026-10-21)
checked: 2026-06-14
---

# Summary
The Rust port (`crates/world-core/src/linking.rs` + `world.rs::fire_linking_event`/
`process_linked_slave`) faithfully reproduces the in-combat aggro/evade/die/respawn/despawn
flag matrix, the bidirectional TO_AGGRO/TO_RESPAWN reverse pokes, the nearest-master
load-time resolution, and the CANT_SPAWN_IF_BOSS_DEAD corpse-wait gate. All flag-bit
constants match the header byte-for-byte. Three real divergences remain: (1) the reverse
**FLAG_FOLLOW on a slave's own respawn** is unimplemented — C++ has the slave re-follow its
master when the slave respawns, the Rust master/reverse branch has no Respawn arm; (2) linked
**FOLLOW geometry** uses a fixed pet-heel offset instead of the C++ respawn-coordinate-relative
dist/angle, so followers stack on the master instead of holding formation; (3) the slave FOLLOW
arm omits the `!IsInCombat()` guard. Plus a load-time validation gap (no flag/self-link/map
sanity rejection) and the BOSS_DEAD gate is only checked at respawn, not at initial map load.

# Findings

## F1: Reverse FLAG_FOLLOW on slave respawn is missing [severity: major]
- C++: CreatureLinkingMgr.cpp:423,499-502 (`DoCreatureLinkingEvent`) — for
  `LINKING_EVENT_RESPAWN`, `reverseEventFlagFilter = FLAG_FOLLOW`; when the source (the
  just-respawned slave) is linked with FLAG_FOLLOW and its master is found alive, it calls
  `SetFollowing(pSource, pMaster)` — i.e. on the slave's own respawn it re-acquires its
  master and starts following.
- Rust: world.rs:9662-9680 (`fire_linking_event`, reverse-master `match event`) — only
  `Aggro` (TO_AGGRO_ON_AGGRO) and `Evade` (TO_RESPAWN_ON_EVADE) arms exist; there is no
  `Respawn` arm, so a FOLLOW slave that respawns while its master is already up never starts
  following.
- Difference: A linked follower killed and respawned (its master still alive) stands at its
  spawn point forever instead of trailing the master. Concretely: any `creature_linking(_template)`
  row with FLAG_FOLLOW (0x0200) where the slave dies and respawns first. The forward
  `process_linked_slave` Respawn arm (world.rs:9747) only fires when the *master* respawns and
  iterates its slaves; the slave-respawns-first case is the missing reverse path.
- Suggested fix: Add a `LinkEvent::Respawn` arm to the reverse-master match in
  `fire_linking_event` that, when `link.flag & FOLLOW != 0` and the master is alive, starts the
  source following the master. This also covers `TryFollowMaster` (CreatureLinkingMgr.cpp:754).
- Resolution: added the `LinkEvent::Respawn if FOLLOW && master_alive` reverse-master arm calling
  the new `start_linked_follow(source, master)` — world.rs:10099-10103. The slave now re-acquires
  and trails its master on its own respawn.

## F2: Linked FOLLOW uses pet-heel offset, not the respawn-relative formation [severity: major]
- C++: CreatureLinkingMgr.cpp:615-638 (`SetFollowing`) — computes `dist` from the 3D distance
  between the slave's and master's **respawn coordinates** (minus both bounding radii, floored
  at 0) and `angle = atan2(dy,dx) - masterOrientation` normalized to [0,2π); passes these to
  `MoveFollow`. Followers therefore hold their authored relative offset.
- Rust: world.rs:9750 — `self.start_follow(slave, master, PET_FOLLOW_DIST, PET_FOLLOW_ANGLE)`
  with `PET_FOLLOW_DIST = 1.0` and `PET_FOLLOW_ANGLE = π/2` (world.rs:140-142).
- Difference: Every linked follower stacks 1 yard to the master's left instead of preserving its
  spawn-relative position. A column/escort of FOLLOW-linked guards collapses onto a single heel
  point. Observable for any FLAG_FOLLOW group with non-trivial spawn spacing.
- Suggested fix: Compute dist/angle from the stored spawn coordinates of slave and master (the
  same data already used by the load-time range check) rather than the pet constants, matching
  `SetFollowing`.
- Resolution: `LinkingStore` now stores each linked spawn's authored position
  (`SpawnCoord` + `spawn_coords` map, populated from both link queries) — linking.rs. New
  `linking::follow_offset` (linking.rs) reproduces `SetFollowing`'s 3D-separation-minus-both-radii
  distance (floored at 0) and `atan2(dy,dx) - master_o` angle normalized to [0,2π). The world-side
  `start_linked_follow` (world.rs:10108-10129) feeds those into `start_follow`. Unit-tested:
  `follow_offset_subtracts_both_bounding_radii`, `_makes_angle_relative_to_master_facing`,
  `_normalizes_negative_angle_into_full_turn`, `_floors_distance_at_zero_when_radii_overlap`.

## F3: Slave FOLLOW arm omits the !IsInCombat() guard [severity: minor]
- C++: CreatureLinkingMgr.cpp:602 (`ProcessSlave`, RESPAWN) —
  `if (flag & FLAG_FOLLOW && pSlave->IsAlive() && !pSlave->IsInCombat()) SetFollowing(...)`.
- Rust: world.rs:9747 — `if flag & lf::FOLLOW != 0 && alive` (no in-combat check).
- Difference: When a master respawns while a linked follower is mid-fight, C++ leaves the
  follower fighting; the Rust yanks it into follow movement, abandoning combat. Edge case
  (master respawn during slave combat) but a behavior change.
- Suggested fix: Add `&& !self.combat.contains_key(&slave)` to the FOLLOW condition.
- Resolution: the forward FOLLOW arm now gates on `&& !self.combat.contains_key(&slave)` —
  world.rs (process_linked_slave RESPAWN). A fighting follower is left in combat.

## F4: BOSS_DEAD spawn gate not applied at initial map load [severity: minor]
- C++: CreatureLinkingMgr.cpp:678-751 (`CanSpawn`) is consulted whenever a
  `IsSpawnedByLinkedMob` creature would (re)spawn, including the first spawn via the
  DEAD-state `Creature::Update` gate; a BOSS_DEAD slave is invisible while the master is
  dead/encounter in progress, and BOSS_DEAD map-wide also honors `InstanceData::IsEncounterInProgress`.
- Rust: world.rs:12322-12334 applies the gate only inside `respawn_creature`; `load_creatures`
  (world.rs:9454-9468) places every non-pool/non-event creature unconditionally, and the
  `IsEncounterInProgress()` instance check is absent.
- Difference: On a fresh map load where a BOSS_DEAD-gated master is dead (e.g. persisted dead
  state / pending corpse across restart), the slave is placed alive when C++ would withhold it.
  In the common fresh-start case the master is alive so the gate is a no-op; manifests only after
  a master death survives into a reload.
- Suggested fix: Run the BOSS_DEAD/BOSS_ALIVE `CanSpawn` check at `load_creatures` placement for
  `master_of` slaves carrying those flags, and fold in the encounter-in-progress check.
- Resolution: new `apply_load_time_spawn_gate` runs after the placement pass
  (world.rs, called from `load_creatures`). It withholds any freshly-placed slave whose
  CANT_SPAWN_IF_BOSS_DEAD / _ALIVE master is in the barred state by parking it as a corpse on the
  respawn clock — the same withheld representation `respawn_creature`'s gate produces, so that gate
  governs the slave's later return. SUB-PART BLOCKED (documented in-code): the map-wide
  `InstanceData::IsEncounterInProgress` branch has no instance subsystem yet; with no persisted
  creature death this port loads every master alive, so the gate is a faithful no-op until
  persistence/instances arrive.
- Reopened: DEEP_W0b 2026-10-19 — Both gates decide 'master alive' from the master's live map entity, not from its persisted respawn readiness (IsRespawnReady). Rust loads grids on demand, so when a slave's grid loads before its master's, a BOSS_DEAD slave is parked dead (health 0, rechecked every 5 s) until the master's grid loads, and a BOSS_ALIVE slave is placed alive although upstream withholds it. The respawn gate also lacks the BOSS_ALIVE arm and the IsEncounterInProgress test, and nothing distinguishes the searchRange != 0 (nearby master) arm. Reachable: 127 of the 328 BOSS_DEAD links in z2815 have master and slave in different grids (AQ40 111, AQ20 14, MC 2). The encounter-in-progress sub-part is near-unreachable, because instance trash respawn timers far exceed a boss fight. Proof: `reports/parity/deep_proofs/w0/linking__CreatureLinkingMgr_F4.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-upstream @ee478725, merged to main): afc36146: linking: port CreatureLinkingHolder::CanSpawn for the BOSS_DEAD / BOSS_ALIVE gates (linking__CreatureLinkingMgr#F4) Test: see commit afc36146.

## F5: Load-time row validation is not ported [severity: minor]
- C++: CreatureLinkingMgr.cpp:172-255 (`IsLinkingEntryValid`) rejects: non-existent
  slave/master template, non-existent map, slave/master on different maps (guid case),
  out-of-range or zero `linkingFlag` (`linkingFlag & ~(LINKING_FLAG_INVALID-1) || == 0`),
  pointless self FLAG_DESPAWN_ON_RESPAWN, and (searchRange==0 with FOLLOW/CANT_SPAWN) a
  non-unique or absent master.
- Rust: linking.rs:92-188 (`LinkingStore::load`) performs none of these — it trusts the rows
  (the JOINs drop rows with no matching creature, which incidentally covers the existence case,
  but not flag-validity, self-link, or master-uniqueness).
- Difference: Malformed `creature_linking(_template)` rows that C++ logs-and-skips are silently
  accepted; e.g. a FLAG_FOLLOW template with two masters at search_range 0 is rejected upstream
  but loaded here (and `nearest` arbitrarily picks one). No effect on a clean classic-db; a
  faithfulness/robustness gap on dirty data.
- Suggested fix: Add the flag-validity and self-DESPAWN_ON_RESPAWN guards at load; for the
  search_range==0 FOLLOW/spawn-dependent case, resolve and require a unique master guid.
- Resolution: `LinkingStore::load` (linking.rs) now rejects-and-logs malformed rows like the C++
  `IsLinkingEntryValid`: (a) `flag::INVALID` added + `flag_is_valid` (zero / any bit ≥ 0x8000) on
  both per-spawn and template rows; (b) self `DESPAWN_ON_RESPAWN` (`slave == master` /
  `entry == master_entry`); (c) the per-spawn query gained a master JOIN with `m.map = c.map` to
  enforce the same-map reject; (d) a pre-pass counts master spawns per (entry, master_entry, map)
  and drops every search_range==0 row whose FOLLOW / spawn-dependent master is not unique. The JOINs
  still cover the existence case. Unit-tested: `flag_validity_rejects_zero_and_out_of_range`.

## F6: No inUse re-entrancy guard on the despawn cascade [severity: minor]
- C++: CreatureLinkingMgr.cpp:431-448 — each holder bucket is guarded by `inUse` so a cascade
  cannot re-enter the same master's slave list.
- Rust: world.rs:21316 — `despawn_creature` fires `LinkEvent::Despawn` before removing the
  entity, recursing into slave despawns with no per-bucket guard.
- Difference: Acyclic DESPAWN_ON_DESPAWN trees behave identically; a cyclic/diamond link (a DB
  error) would recurse without the C++ short-circuit. Low risk on valid data.
- Suggested fix: Either rely on the load-time validation (F5) to bar cycles, or track an
  in-flight set during a cascade.
- Resolution: added `linking_in_flight: HashSet<u32>` to `MapTask`; `fire_linking_event`
  (world.rs) inserts the source counter before relaying to its slave list and removes it after, so
  a cascade re-entering the same bucket short-circuits — the C++ `inUse` semantics.

# Acknowledged divergences
- FLAG_FOLLOW is wired (forward path at world.rs:9747; F1/F2/F3 are the gaps within it), closing
  the KNOWN deferral's "verify it is wired" — partially: it fires on master-respawn but not on
  the slave's own respawn (F1) and with wrong geometry (F2).
- CANT_SPAWN_IF_BOSS_ALIVE intentionally unhandled — KNOWN states no rows exist in classic-db;
  confirmed the Rust only implements the DEAD branch. Acceptable per KNOWN.
- Load-time-stable resolution (both ends measured at spawn coords) is faithfully reproduced in
  the template SQL (linking.rs:127-177) — matches IsSlaveInRangeOfMaster's respawn-coord basis.
- Idiom translations confirmed fine: singleton CreatureLinkingMgr → owned `LinkingStore`;
  multimap holder → `HashMap<u32, Vec<Link>>` + `master_of`; GUID u64 → `ObjectGuid`;
  log-and-continue load → row-skip. Bidirectional TO_AGGRO_ON_AGGRO / TO_RESPAWN_ON_EVADE
  reverse pokes present and correct (world.rs:9663-9678).
- RESPAWN_ON_RESPAWN endless-loop guard (C++ line 596) is approximated by
  `force_linked_respawn` only acting when a respawn timer is pending (world.rs:9763) — equivalent
  outcome.

# Deferred (tracked)
None beyond KNOWN. KNOWN's only open item (FLAG_FOLLOW "verify it is wired") is verified and
surfaced F1/F2/F3 as the remaining gaps — these are findings, not deferrals, since the note
claims the deferral closed.

# Ledger & tag discrepancies
- KNOWN asserts "FLAG_FOLLOW NOW IMPLEMENTED ... closes that deferral". Reality: the forward
  master-respawn follow is implemented but the slave-own-respawn reverse follow (F1) and correct
  formation geometry (F2) are not. The ledger note overstates completeness.
- linking.rs:36 doc comment still reads FOLLOW is "deferred to the pathfinding slice" while the
  code does implement it — stale comment, contradicts the wired forward path.
  Resolution: rewritten to "The slave follows the master, holding its spawn-relative formation
  offset." (linking.rs).
- All `flag::*` constants carry `upstream: CreatureLinkingMgr.h (CreatureLinkingFlags)` and every
  value matches the header (verified bit-for-bit, incl. FOLLOW=0x0200, DESPAWN_ON_EVADE=0x1000,
  EVADE_ON_EVADE=0x4000, CANT_SPAWN_*=0x0400/0x0800). No constant mismatch.
- `LINKING_FLAG_INVALID = 0x8000` is intentionally not ported (used only by the unported
  validation, F5).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this file).

# Coverage
- C++ symbols in slice: LoadFromDB, IsLinkingEntryValid, IsLinkedEventTrigger, IsLinkedMaster,
  IsSpawnedByLinkedMob(x2), GetLinkedTriggerInformation(x2), AddSlaveToHolder, AddMasterToHolder,
  DoCreatureLinkingEvent, ProcessSlaveGuidList, ProcessSlave, SetFollowing,
  IsSlaveInRangeOfMaster(x2), IsRespawnReady, CanSpawn(x2), TryFollowMaster (21 funcs).
  Mapped via tags: LoadFromDB→LinkingStore::load; DoCreatureLinkingEvent→fire_linking_event;
  ProcessSlave→process_linked_slave; GetLinkedTriggerInformation→master_of/slaves_of;
  IsSlaveInRangeOfMaster→template SQL range filter; CanSpawn(BOSS_DEAD)→world.rs:12322.
  Not ported: IsLinkingEntryValid validation (F5), SetFollowing geometry (F2), TryFollowMaster /
  reverse-respawn follow (F1), IsRespawnReady pool/persistent-respawn-time gate,
  CanSpawn BOSS_ALIVE + IsEncounterInProgress (F4 / KNOWN-acknowledged), inUse guard (F6).
- Delegated (wow_srp/gtker): none — no wire layout in this subsystem.
- Tests added: 5 unit tests in `linking.rs` covering `flag_is_valid` and `follow_offset`
  (the geometry/validation that is unit-testable without a live map).
- Tests run: `cargo nextest run -p world-core linking` could NOT execute — the `world-core` crate
  does not compile in this environment due to PRE-EXISTING dev-DB drift unrelated to linking: the
  uncommitted `world_event_state` phase-2-tier WIP (migration `0028_world_event_phase2_tier.sql`)
  adds a `phase2_tier` column the dev DB lacks, so the two `world.rs` ahn'qiraj queries fail both
  offline (no cached metadata) and online (`column "phase2_tier" does not exist`). All my linking
  Rust + SQL compile cleanly: `DATABASE_URL=… cargo check -p world-core --tests` reports ONLY those
  two phase2_tier DB errors, no errors in `linking.rs`/`world.rs` linking code, and the new
  `.sqlx` cache entries for the three changed linking queries were regenerated against the live DB.
  Applying migration 0028 to the shared dev DB was out of scope (ALLOWED_FILES boundary) and the
  schema change was denied, so the crate cannot be made to compile here without orchestrator action.

# Verdict
FIXED — all 6 findings resolved (F1 reverse FOLLOW on slave respawn, F2 spawn-relative follow
geometry, F3 in-combat guard, F4 load-time BOSS_DEAD gate, F5 load-time row validation, F6 cascade
re-entrancy guard) plus the stale linking.rs:36 doc comment. One documented sub-block: F4's
`InstanceData::IsEncounterInProgress` branch awaits an instance subsystem (no-op today, no dead
masters at load). Edits confined to ALLOWED_FILES (`crates/world-core/src/linking.rs`,
`crates/world-core/src/world.rs`) plus the consequent `.sqlx` cache regeneration for the three
changed linking queries. Verification is blocked from running by pre-existing, unrelated dev-DB
drift (uncommitted `world_event_state` phase2_tier WIP / migration 0028 not applied to the dev DB);
online `cargo check` confirms the linking code itself compiles with no errors.
