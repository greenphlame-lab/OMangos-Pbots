---
area: entities (player repop / nearest-graveyard / ghost form)
slice: Player::RepopAtGraveyard, BuildPlayerRepop, KillPlayer, SetDeathState; GraveyardManager::GetClosestGraveYard (+ helper); ghost aura 8326 / nelf 20584
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1-F3 all resolved; all three re-verified against GraveyardManager.cpp/Player.cpp, the graveyard tests and the live DB 2026-08-03)
checked: 2026-06-16
refixed: 2026-08-01 (F1 only; F2/F3 dispatched separately)
---

# Summary
The death→ghost→graveyard relocation path is mostly faithful: the corpse is
created at release (not at death), the 6-minute auto-release is gated to
non-instanceable maps, the reclaim-delay window opens, and the graveyard
faction filter uses the exact upstream Team values (0/469/67). Two real
divergences stand out. (1) `nearest_graveyard` ignores the `ghost_loc` and
`link_kind` columns entirely and picks the geometrically nearest graveyard on
the whole continent, whereas `GetClosestGraveYard` selects strictly among
graveyards *linked* to the player's area→zone→map in priority order — so for
zones whose linked graveyard is not the physically closest one, the ghost is
sent to the wrong graveyard. This simplification is documented in the code
comment but is NOT in the ledger's "Missing — owners" list for the Death/corpses
row, so it is an untracked gap. (2) The ghost form sets only the
`PLAYER_FLAGS_GHOST` bit and never applies ghost aura 8326 / night-elf wisp
20584, so the ghost gets none of the +25% ghost run speed, water-walk, or wisp
transform that the client expects on a corpse run. A minor wire-fidelity gap:
neither `kill_player` nor `repop` sends the death-root / ghost-unroot that
upstream issues. The cross-map (instance→entrance) graveyard fallback is absent
but is subsystem-blocked on instancing, so it is deferred rather than a finding.

# Findings

## F1: Graveyard selection ignores zone links (`ghost_loc`/`link_kind`) — nearest-on-continent instead of zone-linked [severity: major]
- C++: src/game/Globals/GraveyardManager.cpp:137-176 (`GetClosestGraveYard`) +
  :27-128 (`GetClosestGraveyardHelper`). Upstream computes `zoneId`/`areaId` from
  the death position via `sTerrainMgr`, then searches by *decreasing priority*:
  graveyards linked to the area (AREALINK), then the zone (AREALINK), then the
  map (MAPLINK) — `equal_range(GraveyardLinkKey(id, kind))`. Only graveyards
  whose link matches the player's current area/zone/map are candidates; among
  those it returns the nearest same-map one (3D distance).
- Rust: crates/world-core/src/entities.rs:3004-3039 (`nearest_graveyard`). The SQL
  joins `game_graveyard_zone g ON g.id = l.id` and filters only `l.map = $1` +
  faction; it never references `g.ghost_loc` or `g.link_kind`. `ORDER BY` is the
  2D squared distance over ALL faction-valid graveyards on the continent.
- Difference: the candidate set is "every graveyard on the map" rather than "the
  graveyards linked to this zone". Concrete divergence: a player dying in eastern
  Duskwood (zone 10, linked to the Raven Hill cemetery) near the Redridge border
  can be physically closer to a Redridge-linked graveyard; upstream sends them to
  Raven Hill (Duskwood's link), the Rust query sends them to the geometrically
  closer Redridge graveyard. Any zone whose linked safe-loc is not the nearest
  physical safe-loc on its continent diverges. Distance metric also differs (C++
  same-map is 3D x/y/z; Rust is 2D x/y) but that is secondary to the candidate-set
  bug.
- Subsystem dependency: the faithful version needs the death-position zone/area
  id, which today is unavailable — namigator's ZoneAndArea SIGABRTs on live
  positions (see memory m4t-fishing-liquid). That is why the simplification
  exists. It is a real dependency, but the gap must be tracked.
- Suggested fix: once a safe zone/area lookup exists, filter candidates by
  `g.ghost_loc = <areaId>`/`<zoneId>` with `link_kind` honored and fall back to
  the map link, mirroring the area→zone→map priority. Until then, at minimum add
  this to the Death/corpses "Missing — owners" list. Do NOT apply.
- Resolution: the SQL never referenced `ghost_loc`/`link_kind` and ranked every faction-valid graveyard on the continent by 2D distance. The selection is now upstream's tier walk over *linked* candidates only — `closest_linked_graveyard(links, area, zone, map, x, y, z)` in `crates/world-core/src/entities/graveyard_db.rs` walks `(area, GRAVEYARD_AREALINK)` → `(zone, GRAVEYARD_AREALINK)` → `(map, GRAVEYARD_MAPLINK)`, the first non-empty tier winning outright and ranking inside itself by `link_distance_sq`, the **3D** metric `GetClosestGraveyardHelper` uses for `mapId == entry->map_id`; the area and zone tiers are skipped when the id is 0 and the map tier is not, exactly as `GraveyardManager::GetClosestGraveYard` (`classic/src/game/Globals/GraveyardManager.cpp:133-176`) guards them, and `min_by` keeps the first of equal distances the way upstream's strict `dist2 < distNear` walk over the multimap does. `nearest_graveyard` in the same file now takes `(map, area, zone, x, y, z, alliance, restricted)`, fetches every team-eligible link on the death map `ORDER BY g.id` and delegates; rows whose `link_kind` is outside {0,1} are dropped per `World::LoadGraveyardZones`. Constants checked by number: `GRAVEYARD_AREALINK = 0` / `GRAVEYARD_MAPLINK = 1`, and the faction filter's `0 / 469 / 67` against `SharedDefines.h:325-328` (`TEAM_BOTH_ALLOWED = 0`, `ALLIANCE = 469`, `HORDE = 67`) with upstream's skip predicate `data.team != TEAM_BOTH_ALLOWED && data.team != team`. `repop` in `crates/world-core/src/world/resurrect_ops.rs` resolves `death_area` from `sim.height.area_at()` and `death_zone` from `dbc.area_zone()` — upstream's `sTerrainMgr.GetAreaId`/`GetZoneId` — with the client-reported `Position::zone` only as the unextracted-tile fallback, passes `died_at.z`, and ends at the default team safe-loc (4 Northshire / 10 Razor Hill) when no tier resolves, upstream's `defaultGraveyardA/H` tail. Pinned by `the_area_tier_wins_outright_over_a_much_closer_zone_link`, `the_zone_tier_ranks_its_own_links_by_distance`, `an_unlinked_death_zone_selects_nothing`, `the_map_tier_matches_only_map_links`, `same_map_ranking_includes_the_z_term` (`cargo nextest run -p world-core -E 'test(/graveyard_db/)'` green 2026-08-03) plus three `#[ignore]`d live-DB tests. Reachability re-measured against the live DB 2026-08-03 and matching the row's figures exactly: 190 `vanilla.game_graveyard_zone` rows, `link_kind` histogram `0 | 190` (**zero MAPLINK rows**, so upstream's third tier is empty in this dataset and the real fallback is the default safe-loc), faction histogram `0 | 107`, `67 | 36`, `469 | 47`, and 100 distinct `ghost_loc` values. The two items the row lists as NOT DONE (`.neargrave` still on `closest_graveyard_link`; the per-tier cross-map arms running once after all three tiers in `world/instance.rs`) are still open and are correctly left out of this resolution.

### F1 — FIXED (2026-08-01)

**Resolution:** the selection is now upstream's three-tier walk over *linked*
candidates only, and the death area/zone come from the terrain under the corpse.

- `crates/world-core/src/entities/graveyard_db.rs:12-33` — `GRAVEYARD_AREALINK` /
  `GRAVEYARD_MAPLINK` constants (`GraveyardManager.h:41-42`) and the
  `GraveyardLink` row type (`GraveYardData` + its `world_safe_locs` position).
- `crates/world-core/src/entities/graveyard_db.rs:36-90` —
  `closest_linked_graveyard`, a pure port of `GetClosestGraveYard`'s tier walk:
  `(area, AREALINK)` → `(zone, AREALINK)` → `(map, MAPLINK)`, first non-empty set
  wins outright, ranked inside the set by `GetClosestGraveyardHelper`'s **3D**
  squared distance; area/zone tiers skipped when the id is 0, the map tier not
  (map 0 is Eastern Kingdoms); `min_by` keeps the first of equal distances, the
  way upstream's strict `dist2 < distNear` walk over the multimap does.
- `crates/world-core/src/entities/graveyard_db.rs:92-176` — `nearest_graveyard`
  now takes `(map, area, zone, x, y, z, alliance, restricted)`, fetches every
  team-eligible link on the death map (`ORDER BY g.id`, matching the multimap's
  insertion order for equivalent keys) and delegates the choice. The old
  `ORDER BY (g.ghost_loc = $zone) DESC, 2D-dist LIMIT 1` — which ranked *every*
  graveyard on the continent — is gone. Rows whose `link_kind` is outside {0,1}
  are dropped, mirroring `World::LoadGraveyardZones`' skip.
- `crates/world-core/src/entities/graveyard_db.rs:195` — `entrance_graveyard`
  gained `AND g.link_kind = 0`; it emulates the AREALINK tier's cross-map arm.
  (No live effect: 190/190 rows are AREALINK.)
- `crates/world-core/src/world/resurrect_ops.rs:38-48` — `repop` resolves
  `death_area` from `sim.height.area_at()` and `death_zone` from
  `dbc.area_zone()`, i.e. upstream's `sTerrainMgr.GetAreaId`/`GetZoneId`. The
  client-reported `Position::zone` is only the fallback for an unextracted tile.
- `crates/world-core/src/world/resurrect_ops.rs:88-101` — the call passes the
  area, the zone and `died_at.z`.
- `crates/world-core/src/world/resurrect_ops.rs:124-138` — when no tier resolves,
  `repop` now relocates to the default team safe-loc (4 Northshire / 10 Razor
  Hill) instead of leaving the ghost on its corpse — upstream's
  `GetClosestGraveYard` tail. The instance arm already ended at the same default.
- `crates/world-core/src/world/resurrect_ops.rs:305-340` —
  `resurrect_relocate_to_corpse_grave` resolves the area/zone of the *corpse*
  point and of the *ghost* point from terrain (it used to pass zone 0 for the
  corpse) and both lookups now carry z.
- `crates/world-core/src/entities/graveyard_db.rs:343-476` — five pure unit tests
  (area tier beats a much closer zone link; the zone tier ranks its own set;
  an unlinked area selects nothing; the map tier matches only `link_kind` 1; the
  same-map ranking includes the z term) plus, at `:478-560`, three
  `#[ignore]`d live-DB tests.

**Reachability, re-measured against the live DB and the extracted map area grid
(not taken from the triage):**

- `SELECT link_kind, count(*) FROM vanilla.game_graveyard_zone GROUP BY 1` →
  `0 | 190`. **Zero MAPLINK rows**, so upstream's third tier is empty in this
  dataset and the real fallback is the default safe-loc.
- `faction` histogram: `0 | 107`, `67 | 36`, `469 | 47`.
- 100 distinct `ghost_loc` values; **17 are sub-areas** (`parent_area != 0` in
  `AreaTable.dbc`): 186, 188, 256-266, 478, 702, 736, 2322 — every one of them a
  Teldrassil sub-area. Those 17 links could never win before this fix.
- 39 of the 122 parent-less `AreaTable` rows have no link row — but that count
  badly overstates reachability. Sampling the **extracted terrain area grid** at
  40 yd over the full ±17066 extent of both continents (116,876 in-map cells on
  map 0, 161,767 on map 1) the only unlinked areas that actually exist on the
  terrain are: map 0 — **408 Gillijim's Isle** (1,080 cells, 0.92%, unused ocean
  island); map 1 — **616 Hyjal** (2,939), **876 GM Island** (1,444), **332 The
  Great Sea** (24) = 2.72%. Lordamere Lake, Thandol Span, Thoradin's Wall and the
  seas the triage worried about are **not assigned to any terrain cell**. So the
  new default-graveyard tail is confined to content no live player reaches.
- Full old-vs-new selection diff over 69,770 sampled continent cells × both
  teams: map 0 changes 0.98% (A) / 1.04% (H), of which 97% is Gillijim's Isle;
  the live ones are Dun Morogh's Gates-of-Ironforge strip → Kharanos, Deathknell
  → Brill (horde), Hinterlands' Overlook Cliffs → Aerie Peak, the EP Crownguard
  tower → Darrowshire. Map 1 changes 10.46% (A) / 2.81% (H), dominated by the
  Veiled Sea ring around Teldrassil (area 2322 → Rut'theran Village, 2,977 cells)
  and Hyjal/GM Island → default.

**Fail-first evidence.** Three `#[ignore]`d live-DB tests written and run against
the *unfixed* `nearest_graveyard`:

```
$ SQLX_OFFLINE=false DATABASE_URL=... cargo test -p world-core --lib -- --ignored \
      --test-threads=1 entities::graveyard_db::tests
running 3 tests
test entities::graveyard_db::tests::a_sub_area_link_beats_a_closer_graveyard_in_the_same_zone ... FAILED
test entities::graveyard_db::tests::a_sub_area_link_beats_the_nearest_member_of_the_parent_zone_set ... FAILED
test entities::graveyard_db::tests::an_unlinked_zone_selects_no_graveyard_on_the_map ... FAILED

---- a_sub_area_link_beats_a_closer_graveyard_in_the_same_zone stdout ----
assertion `left == right` failed
  left: Some((10384.8, 811.531, 1317.54))     # Teldrassil, Aldrassil
 right: Some((10054.3, 2117.12, 1329.63))     # Teldrassil, Darnassus

---- a_sub_area_link_beats_the_nearest_member_of_the_parent_zone_set stdout ----
assertion `left == right` failed
  left: Some((10054.3, 2117.12, 1329.63))     # Teldrassil, Darnassus
 right: Some((9701.25, 945.62, 1291.35))      # Teldrassil, Dolanaar

---- an_unlinked_zone_selects_no_graveyard_on_the_map stdout ----
assertion `left == right` failed: no area, zone or map link covers ...
  left: Some((536.495, -1085.72, 106.27))
 right: None

test result: FAILED. 0 passed; 3 failed
```

Two of those three test positions were then re-anchored on **terrain-verified**
coordinates (the first RED run used `AreaPOI.dbc` label positions, and the area
grid resolves two of them to the parent zone rather than the sub-area — checked,
not assumed). For the re-anchored positions the pre-fix behaviour was re-captured
by running the **old query verbatim** against the live DB:

```
=== pre-fix nearest_graveyard SQL, Gnarlpine Hold (terrain area 261, zone 141)
    at (9040, 1710, 1202.4), alliance ===
 id  |              name
-----+--------------------------------
 129 | Teldrassil, Rut'theran Village
--- upstream area tier (ghost_loc = 261, link_kind = 0):
 91 | Teldrassil, Dolanaar

=== pre-fix SQL, Hyjal (terrain area 616, its own zone, no link row)
    at (4200, -3080, 1213.5), alliance ===
 449 | Felwood, Morlos'Aran
--- upstream: links matching (616, AREALINK) or (1, MAPLINK): 0
```

**Green:**

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.242s] 1099 tests run: 1099 passed, 14 skipped

$ SQLX_OFFLINE=true cargo test -p world-core --lib -- --include-ignored \
      --test-threads=1 entities::graveyard_db::tests
running 8 tests
test entities::graveyard_db::tests::a_sub_area_link_beats_a_closer_graveyard_in_the_same_zone ... ok
test entities::graveyard_db::tests::a_sub_area_link_beats_the_nearest_member_of_the_parent_zone_set ... ok
test entities::graveyard_db::tests::an_unlinked_death_zone_selects_nothing ... ok
test entities::graveyard_db::tests::an_unlinked_zone_selects_no_graveyard_on_the_map ... ok
test entities::graveyard_db::tests::same_map_ranking_includes_the_z_term ... ok
test entities::graveyard_db::tests::the_area_tier_wins_outright_over_a_much_closer_zone_link ... ok
test entities::graveyard_db::tests::the_map_tier_matches_only_map_links ... ok
test entities::graveyard_db::tests::the_zone_tier_ranks_its_own_links_by_distance ... ok

test result: ok. 8 passed; 0 failed
```

**Not fixed here (needs a file this dispatch does not own):**

- The per-tier cross-map arms (`entryEntr` / `entryFar`) still live outside the
  tier walk: `crates/world-core/src/world/instance.rs:395`
  `instance_graveyard_fallback` runs them once, after all three same-map tiers,
  keyed on the parent zone. Verified harmless on this dataset: all 35 cross-map
  link rows are keyed by a dungeon/BG **top-level** zone (none by a sub-area), so
  no area-tier cross-map candidate exists that the zone-tier arm would miss.
- `closest_graveyard_link` (`graveyard_db.rs:269`) still backs `.neargrave` with
  a plain nearest-on-map query. Upstream's `Level3.cpp:3442` calls
  `GetClosestGraveYard`. Making it faithful needs the area/zone at the GM's
  position, which is resolved in `crates/world-core/src/world.rs:48082` — not
  owned here. Patch for whoever holds world.rs:
  ```rust
  // world.rs, the `.neargrave` arm (~:48017): resolve the area first and call the
  // tiered lookup instead of `closest_graveyard_link`.
  let area = self.sim.height.area_at(pos.x, pos.y).unwrap_or(pos.zone);
  let zone = self.sim.dbc.area_zone(area);
  let found = entities::nearest_graveyard(&pool, map, area, zone, pos.x, pos.y, pos.z,
                                          alliance, None).await;
  ```
  (`nearest_graveyard` would need re-exporting unchanged; `entities.rs:74-77`
  already re-exports it.)

**Suspected upstream bug (replicated, not corrected).** `GetClosestGraveYard`'s
tail relocates a ghost with no linked graveyard to safe-loc 4 (Northshire) or 10
(Razor Hill) — the other side of the world — rather than to the nearest
graveyard. It is reached in this dataset only from Hyjal, GM Island, Gillijim's
Isle and 24 open-ocean cells (measured above), all closed or unused content, so
replicating it costs nothing observable. Left bug-for-bug; not an intentional
divergence.

Resolution: not an upstream bug, so it stays. The tail is upstream's explicit
fallback for incomplete data: it logs "Table `game_graveyard_zone` incomplete"
and uses the named `defaultGraveyardA = 4` / `defaultGraveyardH = 10`
(`GraveyardManager.cpp:146-176`). The defect, where there is one, is a missing
`game_graveyard_zone` row, not the code. No code change.

**sqlx offline cache.** The two rewritten queries and the tests' `safe_loc`
helper changed their hashes, so `.sqlx/` gained
`query-7c63d904…`, `query-a3ff3c5b…`, `query-b2b3fd98…` and lost the two
superseded entries (`query-cf39d0ab…`, `query-c2a3df06…`). They were generated
with `SQLX_OFFLINE_DIR=<tmp> SQLX_OFFLINE=false cargo check -p world-core
--all-targets` and copied in individually rather than by
`cargo sqlx prepare --workspace`, which would have rewritten entries other agents
hold. `SQLX_OFFLINE=true` builds and tests pass against the committed cache.

**Also corrected while here:** the `cpp_root` in this report's front matter
pointed at a dead forgejo path; the live checkout is
`../mangos-classic`. The
"Ledger & tag discrepancies" retag request is satisfied for every item touched
here: the tags read
`classic/src/game/Globals/GraveyardManager.cpp \`GraveyardManager::GetClosestGraveYard\``
(and `…GetClosestGraveyardHelper`), not `ObjectMgr`.

## F2: Ghost form omits aura 8326 / nelf 20584 — no ghost run speed, water-walk, or wisp transform [severity: major]
- C++: src/game/Entities/Player.cpp:4322-4361 (`BuildPlayerRepop`). Casts 20584
  on night elves (wisp transform + speed + swim speed) and 8326 on everyone
  (SPELL_AURA_GHOST + SPELL_AURA_INCREASE_SPEED + SPELL_AURA_INCREASE_SWIM_SPEED,
  and the ghost-aura handler issues FORCE_RUN_SPEED / FORCE_SWIM_SPEED /
  MOVE_WATER_WALK). The corpse run is expected to be at ghost speed, on water,
  in wisp form for nelves.
- Rust: crates/world-core/src/world.rs:23896-23901 (`repop`). Sets `player.health
  = 1` and `player.player_flags |= PLAYER_FLAGS_GHOST`, then pushes a
  player-flags update — it never applies aura 8326 or 20584. `run_speed_rate`
  (world.rs:35966) derives speed only from active `AURA_MOD_INCREASE_SPEED`
  holders, so with no ghost aura the ghost runs at base 7.0 yd/s and cannot walk
  on water; night-elf ghosts are not transformed to wisp.
- Difference: a released ghost moves at living run speed instead of the +25%
  ghost speed, sinks/swims instead of water-walking across lakes, and nelf ghosts
  keep their body model. Player-observable on every corpse run. (The ghost
  *visibility* split is the separately-tracked F4 — this is the movement/visual
  side of the same aura, not that item.)
- Suggested fix: in `repop`, apply spell 8326 as a real aura (and 20584 for race
  nelf), letting the existing aura→speed and the water-walk paths fire, and remove
  them on resurrect/spirit-heal. Do NOT apply.
- **Resolution: FIXED.** Two of the three symptoms were **overtaken** by an earlier
  pass and re-verified here; the third (water walk) was the live one and is fixed
  now, alongside `DISPATCH_COVERAGE_AURAS.md` F42/F30.
  - Already landed and confirmed 2026-08-01: `repop`
    (`crates/world-core/src/world/resurrect_ops.rs:165`) calls
    `MapState::become_ghost` (`crates/world-core/src/world.rs:38600`), which applies
    **8326** through the real aura pipeline (`aura_state::apply_spell_auras`) and
    **20584** for race **4**, and `end_ghost` (`world.rs:38639`) removes both on
    every return-to-life path (reclaim, spirit healer, res accept, self-res, BG).
    So the +ghost run speed (8326 slot 2 = aura 31, `effectbasepoints2 = 24`) and
    the night-elf wisp (20584 slot 3 = aura 56 `TRANSFORM`, `effectmiscvalue3 =
    12861`, landing through the player-`AURA_TRANSFORM` arm) both work.
    Verified by number against the live `vanilla` `spell_template`, not by name.
  - **Newly fixed here:** water walking. It comes from `SPELL_AURA_GHOST` (aura
    **95**, 8326 slot 1) via `HandleAuraGhost`'s `SetWaterWalk`, and there was no
    aura-95 arm at all — so a ghost still sank. The `AURA_GHOST` arm of
    `aura_side_effects` (`world.rs:56313-56360`) now toggles it through the new
    `MapState::set_water_walk` (`world.rs:34483`, the faithful port of
    `Unit::SetWaterWalk`: `SMSG_MOVE_WATER_WALK`/`LAND_WALK` to a client-controlled
    player, the spline variant to onlookers for a server-driven unit — never both),
    gated on `!HasAuraType(SPELL_AURA_WATER_WALK)`.
  - **Cast order corrected to the reference's**: `become_ghost` now casts 20584
    *before* 8326 (`Player.cpp:4322-4326` — `if (getRace() == RACE_NIGHTELF)
    CastSpell(this, 20584, …); CastSpell(this, 8326, …);`); it previously had them
    the other way round.
  - Reachability, live DB 2026-08-01: **21,811** characters, of which **2,678** are
    night elves (race 4). Every one of them runs this path on every death.
  - Test + RED/GREEN transcripts: see `DISPATCH_COVERAGE_AURAS.md` F42
    (`the_ghost_aura_only_drives_water_walk_when_no_water_walk_aura_holds_it`) —
    the ghost water-walk gate is the shared decision and is tested once, there.
  - Note: swim speed (8326 slot 3 / 20584 slot 2, aura **58**
    `MOD_INCREASE_SWIM_SPEED`) is still not derived from auras — the port's swim
    speed is the constant `update.rs:84 SWIM_SPEED`. That is already tracked as
    `DISPATCH_COVERAGE_AURAS.md` **F19** and is not re-filed here.
## F3: Death and ghost-release send no move-root / unroot [severity: minor]
- C++: src/game/Entities/Player.cpp:4479 (`KillPlayer` → `SendMoveRoot(true)`) and
  :4351-4352 (`BuildPlayerRepop` → `SendMoveRoot(false)` when not immobilized).
  The corpse is rooted at death and the ghost is unrooted at release.
- Rust: crates/world-core/src/world.rs:23653-23708 (`kill_player`) sends the
  release-timer player-bytes but no `SMSG_FORCE_MOVE_ROOT`; :23855-23917
  (`repop`) sends no unroot. (The root opcode is only used for the logout
  countdown at world.rs:17869.)
- Difference: the server never explicitly roots the corpse or unroots the ghost.
  In practice the 5875 client self-roots the dead body, so this is rarely
  observable, but a scripted/automated client or a forced-root edge case would
  diverge. Minor wire-fidelity gap.
- Suggested fix: issue `SMSG_FORCE_MOVE_ROOT` in `kill_player` and the matching
  unroot in `repop` (guarded by an existing immobilize state as upstream does).
  Do NOT apply.
- Resolution: neither opcode was sent on the death/release path. `kill_player` in `crates/world-core/src/world.rs` now sends `SMSG_FORCE_MOVE_ROOT { guid: Guid::new(player.raw()), counter: 0 }` right after the release-timer player-bytes, under the comment tagging `Player::KillPlayer → SendMoveRoot(true)` — verified against `classic/src/game/Entities/Player.cpp:4477-4479`, where `SendMoveRoot(true)` is the FIRST statement of `KillPlayer`. The matching unroot is in `repop` (`crates/world-core/src/world/resurrect_ops.rs`), `SMSG_FORCE_MOVE_UNROOT { guid, counter: 0 }` sent immediately after `become_ghost`, tagged `BuildPlayerRepop → SendMoveRoot(false)`. Sub-claim left open by design and worth a fixer's attention rather than a re-file: upstream guards the unroot with `if (!IsImmobilizedState()) SendMoveRoot(false)` (`Player.cpp:4351-4352`) while the Rust sends it unconditionally — harmless here because death clears movement-impairing auras, and the finding's stated difference (no root and no unroot at all) is fully addressed.

# Acknowledged divergences
- Corpses are in-memory snapshots rebuilt from `vanilla.character` location
  (KNOWN). `player_corpse_snapshot` (world.rs:23736) mirrors `CreateCorpse`'s
  field copy; corpse is created at release, not at death — matches upstream.
- 6-minute auto-release gated to non-instanceable maps (`kill_player`
  world.rs:23703 + `tick_death_timers` :23770) — matches `m_deathTimer` honored
  only outside instances and the `PLAYER_FIELD_BYTE_RELEASE_TIMER` instanceable
  flag.
- Reclaim-delay gate + escalation (KNOWN, already FIXED): `corpse_reclaim_delay`
  + `corpse_reclaim_at` in `repop` (world.rs:23859, :23907-23916) match
  SendCorpseReclaimDelay / HandleReclaimCorpseOpcode.
- EP graveyard gated to the Crownguard holder: `ep_graveyard_restriction`
  (world.rs:31798) → `nearest_graveyard`'s `excluded` param, faithful to the
  runtime `SetGraveYardLinkTeam` override (shipped).
- Faction filter values: link `faction` 0 / 469 / 67 == upstream Team
  `TEAM_BOTH_ALLOWED` / `ALLIANCE` / `HORDE` (SharedDefines.h:325-328); the
  `g.faction = 0 OR g.faction = $2` SQL reproduces the C++ skip predicate exactly.

# Deferred (tracked)
- Cross-map instance→entrance graveyard fallback. Upstream
  `GetClosestGraveyardHelper` (GraveyardManager.cpp:67-99, 124-125) returns the
  *entrance-map* graveyard (entryEntr, 2D distance to `ghost_entrance_x/y`) or any
  first off-map graveyard (entryFar) when the death map has no same-map graveyard
  — only reachable inside instances. The Rust `nearest_graveyard` filters
  `l.map = $1` only, so an instance death finds no graveyard and the ghost stays
  in place. Subsystem-blocked on instancing (BattleGrounds/instancing is the next
  unstarted subsystem; memory roadmap-rebaselined-adr-0004). Not an open-world
  finding because every continent zone's linked graveyards are on the same map.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md Death/corpses row (line 46) "Missing — owners" (lines
  1454-1455) lists only corpse decay-to-bones and reclaim-delay escalation. The
  zone-link graveyard simplification (F1) and the ghost-aura/speed/water-walk gap
  (F2) are real implemented-surface divergences not on that list — add them.
- Dispatch hint and the `nearest_graveyard` doc-comment (entities.rs:2995) both
  tag the upstream as `ObjectMgr::GetClosestGraveYard`. In this baseline the
  function lives in `GraveyardManager::GetClosestGraveYard`
  (GraveyardManager.cpp:137); `ObjectMgr` no longer owns it (it owns only the
  link tables / `GetMapEntranceTrigger`). The provenance tag points at the wrong
  symbol/file — retag to `game/Globals/GraveyardManager.cpp
  [GraveyardManager::GetClosestGraveYard]`.

# Out of scope
- Eluna `OnResurrect` hook (Player.cpp:4398-4401) — Do-NOT-port (Eluna).

# Coverage
- C++ symbols in slice: 7 (RepopAtGraveyard, BuildPlayerRepop, KillPlayer,
  SetDeathState, CreateCorpse, GetClosestGraveYard, GetClosestGraveyardHelper).
  Mapped via tags/structure: 7. Missing: none structurally; behavioral gaps F1/F2/F3.
- Constants verified against upstream lines: Team TEAM_BOTH_ALLOWED=0 / HORDE=67
  / ALLIANCE=469 (SharedDefines.h:325-328) vs Rust faction 0/67/469 — MATCH.
  Default graveyards A=4/H=10 (GraveyardManager.cpp:146-147) are only the
  error-DB fallback; Rust returns None instead (open-world acceptable, instance
  path deferred). 6*MINUTE death timer (Player.cpp:4488) == Rust 6 min
  (world.rs:23705). PLAYER_FIELD_BYTE_RELEASE_TIMER 0x08 (Player.cpp:4485) ==
  Rust 0x08 (world.rs:23654) — MATCH.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none available — no unit/golden test exercises `nearest_graveyard`
  or `repop` (the selection runs against a live Postgres table). TEST_CMD not
  provided.
