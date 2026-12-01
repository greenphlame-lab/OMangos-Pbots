---
area: entities
slice: WorldObject creature/gameobject summon + spawn pipeline (Object.cpp 2051-2263; TempSpawnSettings/TempSpawnType; TemporarySpawn::Update despawn matrix)
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED (F1-F6 all resolved; F1/F2/F6 re-verified against TemporarySpawn.cpp and the ten-variant tests 2026-08-03)
---

# Summary
The temp-summon pipeline is an architecture-faithful translation: the synchronous
`SummonCreature` is split into a guid-at-allocation handle (`temp_summon_creature`) plus an
off-task template load that lands via `TempSummonArrived`, and the DB-guid `SpawnCreature`/
`SpawnGameObject` helpers become the map-local respawn/pool machinery (ADR 0001). The
override surface that classic actually exercises (level via `SummonScaling`, faction/model for
guardians, active-object, totem health) is present. The notable gap is the **despawn-semantics
matrix**: upstream's 10 `TempSpawnType` variants are collapsed into two booleans
(`expires_at` + `ooc_only`), and that collapse loses two observable behaviors — the
**in-combat timer reset** of the OOC-timed types (F1, major) and the
**despawn-on-leaving-combat for a lifetime-0 OOC summon** (F2, major). Death-corpse linger is
flattened to a flat 60s, which is correct for normal creatures but not for elite/rare/boss
summons or the instant-corpse-despawn types (F3, minor — none exercised by classic data today).

Status 2026-08-01: **F3, F4, F5 fixed** — the corpse-decay delay is now resolved by upstream's three
`Creature::InitEntry` arms (template `corpsedecay`, encounter hour, rank config), and a picked-clean
summon corpse is pulled forward to `MINIMUM_LOOTING_TIME`. **F1, F2, F6 remain open**: F1/F2 are the
major `TempSpawnType` semantics gaps and F6 the model gap underneath them, so the slice stays
DIVERGENT.

# Findings

## F1: OOC-timed summons do not reset their timer while in combat [severity: major]
- C++: `src/game/Entities/TemporarySpawn.cpp:45-65, 107-149` (`TemporarySpawn::Update`,
  `TEMPSPAWN_TIMED_OOC_DESPAWN` / `..._OOC_OR_CORPSE` / `..._OOC_OR_DEAD`). While the summon
  is in combat the branch does `m_expirationTimestamp = now + m_lifetime` every tick, so the
  countdown only runs while out of combat; the creature lives `lifetime` ms *after* combat ends.
- Rust: `crates/world-core/src/world.rs:22379` (`tick_temp_summons`) — `expires_at` is fixed at
  summon time (21875) and never rewritten on combat entry (the only `temp_summons.get_mut`
  sites are the totem pulse at 22408 and the death-corpse handler at 25011). The gate is
  `timer_up && !in_combat`, where `timer_up = now >= expires_at`.
- Difference: summon a combat add with a 30s OOC timer (EventAI `ACTION_T_SPAWN` /
  `summon_near_source`, both map to `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN`). Fight for 5 minutes.
  Upstream: the add survives 30s past the end of combat. Rust: `timer_up` is already true, so
  the instant `!in_combat` flips true the add despawns — typically mid-room while players are
  still looting/regrouping. Concrete: `EventCtx::summon_near_source(entry, range, 30000)` then a
  >30s fight.
- Suggested fix: on combat entry (or each tick while `in_combat` for an `ooc_only` summon),
  push `expires_at` forward to `now + lifetime`; store the original lifetime on `TempSummon`.
- Resolution: `expires_at` was fixed at summon time and never rewritten, so an OOC-timed add whose fight outlasted its timer vanished the instant combat ended. The countdown restart now exists as the pure `temp_summon_tick(kind, expires_at, now, alive, in_combat, charmed) -> SummonTick` in `crates/world-core/src/world/summon_state.rs`, which returns `SummonTick::RestartLifetime` for the three OOC regimes while `alive && in_combat` (`TimedOocDespawn | TimedOocOrCorpseDespawn`, and `TimedOocOrDeadDespawn` also while charmed) — upstream's `else m_expirationTimestamp = now + m_lifetime` arms of `TemporarySpawn::Update` (`classic/src/game/Entities/TemporarySpawn.cpp:44-63`, `:100-119`, `:121-140`). `tick_temp_summons` in `crates/world-core/src/world.rs` drives it and applies the restart with `state.expires_at = Some(now + state.lifetime)`, the original lifetime being stored on the summon at `temp_summon_creature` time. `in_combat` is `Unit::IsInCombat()` — the `UNIT_FLAG_IN_COMBAT` bit (`Unit.h:1631`) OR'd with the live melee table because this port publishes that bit from an event-driven refresh; `alive` is `health() > 0` (upstream's `CORPSE`, so a dead OOC summon stops restarting and waits out the deadline the death path armed), and `charmed` reads the `pets::Aspect::Charmed` control. The same tick also gained the `TEMPSPAWN_LINKED_AURA_OWNER_CHECK` despawn (`CheckAuraOnOwner`). Pinned by `the_ooc_regimes_restart_their_countdown_only_while_alive_and_fighting` and `a_charmed_summon_does_not_run_out_its_lifetime` in `crates/world-core/src/world/summon_state.rs`, each iterating all ten `TempSpawnType` variants (`cargo nextest run -p world-core -E 'test(/the_ooc_regimes_restart_their_countdown_only_while_alive_and_fighting/) + test(/a_charmed_summon_does_not_run_out_its_lifetime/)'` green 2026-08-03).

## F2: lifetime-0 OOC summon never despawns instead of despawning on leaving combat [severity: major]
- C++: `src/game/AI/EventAI/CreatureEventAI.cpp:820` summons with
  `TEMPSPAWN_TIMED_OOC_DESPAWN, 0`; with `lifetime == 0`,
  `SetSummonProperties` sets `m_expirationTimestamp = now` (`TemporarySpawn.cpp:217-225`) so
  `IsExpired()` (`286-292`) is immediately true. The Update branch (`45-65`) then despawns the
  creature the first tick it is out of combat.
- Rust: `crates/world-core/src/world.rs:26526` (`ai::action::SPAWN`) passes `ooc_only = true`
  unconditionally with `duration = action.params[2]`. When duration is 0, `temp_summon_creature`
  (21875) sets `expires_at = None`, so in `tick_temp_summons` `timer_up` is always `false` and
  `timer_up && !in_combat` is always `false`. The summon never despawns (only death removes it).
  The code comment at 26528 even claims "duration 0 lingers until out of combat", which is the
  upstream intent — but the implementation does the opposite.
- Difference: an EventAI `ACTION_T_SPAWN` (or any OOC summon) with duration 0 should vanish the
  moment its summoner leaves combat; in Rust it persists on the map indefinitely. This leaks
  combat-phase adds permanently. (Note: duration-0 with `ooc_only = false` is the intended
  MANUAL_DESPAWN path the KNOWN note describes for patients/guardians and is correct — the bug
  is specifically duration-0 *plus* `ooc_only`.)
- Suggested fix: treat `ooc_only && duration == 0` as "expire as soon as out of combat" — e.g.
  set `expires_at = Some(now)` (or a dedicated `despawn_when_ooc` flag) rather than `None`.
- Resolution: a duration-0 OOC summon got `expires_at = None`, so `timer_up` was permanently false and the add leaked onto the map forever. `temp_summon_expiry(now, spawn) -> Option<Instant>` in `crates/world-core/src/world/summon_state.rs` is now `spawn.kind.timed_while_alive().then(|| now + spawn.lifetime())` — for the OOC regimes `timed_while_alive()` is true, so a zero lifetime yields `Some(now)`, already due, and `temp_summon_tick` despawns on the first beat out of combat exactly as upstream's `SetSummonProperties` (`TemporarySpawn.cpp:217-225`) + `IsExpired()` (`:286-292`) do. Only the four death-driven regimes (`ManualDespawn`, `DeadDespawn`, `CorpseDespawn`, `CorpseTimedDespawn`) still yield `None` while alive. The EventAI call site picks the type instead of passing an unconditional `ooc_only`: the `ai::action::SPAWN` arm in `crates/world-core/src/world.rs` is `let spawn = if duration == 0 { TempSpawn::timed_ooc(0) } else { TempSpawn::timed_ooc_or_dead(duration) }`, a literal transcription of `CreatureEventAI.cpp:817-820` (`action.summon.duration ? SummonCreature(..., TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, duration) : SummonCreature(..., TEMPSPAWN_TIMED_OOC_DESPAWN, 0)`), and the dbscript step got its own resolver `dbscript_spawn(despawn_delay_ms)` = `despawnDelay ? TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN : TEMPSPAWN_DEAD_DESPAWN` (`ScriptMgr.cpp:2041`). The doc comment on the helper now states the split, resolving the comment/behaviour contradiction the finding flagged. Pinned by `only_the_regimes_that_expire_while_alive_arm_a_deadline` (all ten variants) in the same file, green 2026-08-03.

## F3: death-corpse linger is a flat 60s, ignoring TempSpawnType corpse semantics [severity: minor] — FIXED 2026-08-01 (3 residuals filed below)
- C++: the corpse/dead branches differ by type — `TEMPSPAWN_CORPSE_DESPAWN` and the
  `*_OR_CORPSE` types despawn *instantly* on death (`TemporarySpawn.cpp:85-95, 107-127,
  151-165`), while `*_DEAD` / `*_OR_DEAD` wait for the corpse to decay; the decay length is the
  creature's own `m_corpseDelay`, which is 60s for normal mobs but config-driven for
  rare/elite/rare-elite/worldboss (`Creature.cpp:487-506`) and shortened to 0 once the corpse is
  looted (`Creature.cpp:1726`, `AllLootRemovedFromCorpse`).
- Rust: `crates/world-core/src/world.rs:25009-25016` — every dead temp summon gets a fixed
  `expires_at = now + 1 minute`, regardless of type or template corpse delay.
- Difference: matches upstream for an unlooted normal creature (60s), but an elite/boss temp
  summon's corpse, or a looted-then-decayed corpse, differs; and an instant-corpse-despawn type
  would linger 60s instead of vanishing. No classic EventAI / guardian / totem caller uses an
  instant-corpse type today, so this is latent. Listed for completeness.
- Suggested fix: linger for the creature's resolved corpse delay (and clear it to ~0 on full
  loot) rather than a constant; treat the instant-corpse types as immediate removal if/when a
  caller needs them.
- RE-DERIVED 2026-08-01 against cpp_root `../mangos-classic`
  @2137d9922 (the `forgejo` path above is dead). **Two of this finding's own claims are wrong:**
  1. "`TEMPSPAWN_CORPSE_DESPAWN` and the `*_OR_CORPSE` types despawn *instantly* on death" — no.
     `TemporarySpawn::Update` (`src/game/Entities/TemporarySpawn.cpp:79-95, 100-121, 141-155`)
     tests `IsDead()`, which is `m_deathState == DEAD`, **not** `CORPSE`. `Creature::Update`
     (`src/game/Entities/Creature.cpp:766-776`) only leaves `CORPSE` when `IsCorpseExpired()`
     runs `RemoveCorpse()`, and `Creature::SetDeathState` sets
     `m_corpseExpirationTime = now + m_corpseDelay` (`Creature.cpp:1910-1914`). So *every* corpse
     and dead arm waits out the full corpse-decay delay; nothing is instant.
  2. "60s for normal mobs" / "matches upstream for an unlooted normal creature" — no.
     `Creature::InitEntry` (`Creature.cpp:482-508`) overwrites the `m_corpseDelay(0)` member
     default with `CorpseDelay` if non-zero, else 3600 for an `IsEncounter` boss, else the
     per-rank config; `World.cpp:695-699` sets NORMAL **300** / RARE 900 / ELITE 600 /
     RAREELITE 1200 / WORLDBOSS 3600. The flat 60 s diverged in the *common* case.
- Reachability (measured against the live DB, `vanilla` @127.0.0.1): creature templates reachable
  as spell-driven temp summons (`effect{1,2,3}` in 28/41/42/56/90/104/112/113, miscvalue joined to
  `creature_template`) = **516 templates** — rank 0: 392, elite: 106, rare-elite: 2, world boss:
  11, rare: 5. So 392 summons went from 60 s to the correct 300 s and 124 to 600-3600 s.
  **106 of the 516 carry a `lootid`** and **10 carry a non-zero `corpsedecay`** (see the residual
  below).
- Resolution: **FIXED (the filed scope)** — both `Duration::from_mins(1)` sites in `creature_died`
  now use the body's own rank-derived corpse-decay delay. New pure helper
  `summon_corpse_linger(&config::Corpse, rank) -> Duration` (since superseded by F4's
  `corpse_linger`, `crates/world-core/src/world.rs:520`), computed once per death at
  `crates/world-core/src/world.rs:39983-39989` and consumed at
  `crates/world-core/src/world.rs:40006` (the dead non-hunter pet arm, = `Pet::Update`'s CORPSE
  arm unsummoning on `IsCorpseExpired()`) and `crates/world-core/src/world.rs:40031` (the dead
  temp-summon arm). Regression test:
  `a_dead_summons_corpse_lingers_for_its_ranks_decay_not_a_flat_minute` (world.rs tests), which
  pins all five ranks and asserts `!= Duration::from_mins(1)`.
  - Fail-first transcript:
    ```
    $ cargo nextest run -p world-core a_dead_summons_corpse
    error[E0425]: cannot find function `summon_corpse_linger` in this scope
         --> crates/world-core/src/world.rs:65351:20   (and 65352, 65353, 65354, 65355, 65356)
    error: could not compile `world-core` (lib test) due to 6 previous errors
    ```
  - Green transcript:
    ```
    $ cargo nextest run -p world-core a_dead_summons_corpse
        PASS [   0.002s] (1/1) world-core
          world::tests::a_dead_summons_corpse_lingers_for_its_ranks_decay_not_a_flat_minute
         Summary [   0.003s] 1 test run: 1 passed, 1103 skipped
    ```

### Residuals opened by this fix — filed as F4/F5/F6 below

## F4: `creature_template.CorpseDelay` is not loaded — a REGRESSION opened by F3 [severity: major] — FIXED 2026-08-01

Filed 2026-08-01. **Required before deploy.** F3 replaced a flat 60 s summon-corpse linger with
the rank decay, which is upstream's *second* preference; upstream's first is a non-zero
`CorpseDelay` on the template (`Creature::InitEntry`). That column is loaded nowhere in this port,
so the 10 summonable templates that set it — all rank 0 — now get 300 s where upstream gives them
1-10 s. They were already wrong at 60 s; they are now wrong by more, which is the part that makes
this a regression rather than a pre-existing gap: Explosive Sheep (5 s), Goblin Land Mine (1 s),
Dark Iron Land Mine (10 s), the four Target Dummies (10 s), Compact Harvest Reaper (5 s), Infernal
Servant (10 s), Onyxian Whelp (5 s), Vekniss Drone (5 s). The plain-corpse path
(`world.rs` `decay_for_rank(corpse.rank)`) ignores the column too, so this is one fix for both.
The exact patch — a `corpse_delay` field on `Creature`, the `ct.corpsedecay` column in the
template SELECT, and the precedence at both corpse sites — is written out under "Residuals" below.
Upstream's third arm (`IsEncounter(entry, map)` → 3600 s) needs the encounter store, which
`MapState` already carries as `sim.encounter_store`.

- Re-derived against cpp_root @2137d9922: `Creature::InitEntry`
  (`src/game/Entities/Creature.cpp:481-509`) is three *ordered* arms —
  `if (cinfo->CorpseDelay) SetCorpseDelay(cinfo->CorpseDelay);` /
  `else if (sObjectMgr.IsEncounter(GetEntry(), GetMapId())) m_corpseDelay = 3600;` /
  `else switch (cinfo->Rank)` over the five `CONFIG_UINT32_CORPSE_DECAY_*`. All three ported.
- Measured against the live DB (`vanilla` @127.0.0.1), confirming the filed table exactly:
  - `creature_template`: **16 of 10384** templates carry a non-zero `corpsedecay`.
  - Spell-summonable templates (`effect{1,2,3}` in 28/41/42/56/90/104/112/113, miscvalue joined to
    `creature_template`) = **516**; **10** of them carry the override, and they are precisely the
    ten filed: 2673/10 s, 2674/10, 2675/5, 2676/5, 7527/1, 8035/10, 8616/10, 11262/5, 12426/10,
    15300/5 — all rank 0, i.e. all were getting 300 s.
  - The other six are plain-corpse only: 11288/10 s, 11289/30, 15316/5, 15317/5, and two **rank-1
    elites whose override *shortens* their rank**, 15449/300 and 15620/300 (vs `Corpse.Decay.ELITE`
    600). So the column cuts both ways; the fix is not simply "make some corpses shorter".
  - Encounter arm (`ObjectMgr::IsEncounter`): **225** distinct kill-credit templates — 155 elite
    (600 s → 3600), 8 rare-elite (1200 → 3600), 62 world bosses (3600 → 3600, unchanged). So 163
    boss corpses now linger an hour, which is upstream. Checked for the interaction this could open
    (rule 4): upstream cannot respawn a creature until `RemoveCorpse()` has run, while this port
    runs the corpse and respawn timers independently — but the **minimum `spawntimesecsmin` over
    every encounter-credit spawn is 7200 s**, twice the new corpse delay, so no encounter corpse
    can now outlive its own respawn. No new interaction.
- **Deviation from the filed patch, deliberate.** The filed patch put a `corpse_delay` field on
  `Creature` and `ct.corpsedecay` in "the creature-template SELECT in
  `crates/world-core/src/entities/creature_load.rs`". That file holds only the addon/equipment
  loaders; the two creature-template SELECTs that build a `Creature` live in
  `crates/world-core/src/entities/world_load.rs:375` (`build_spawn_creature`) and
  `crates/world-core/src/entities/creature_stats.rs:818` (`load_summon_template`), **neither of
  which this dispatch owns**. Rather than stop, the delay is loaded as an entry-keyed table
  (`load_creature_corpse_delays`, 16 rows, non-zero only) shared like `equipment_templates` and
  consulted at death. That is the same observable behaviour and is arguably the closer analogue of
  `InitEntry`: keying on `Creature::entry` means a live `UpdateEntry` morph (`finish_morph`, which
  replaces the whole struct including `entry`) picks up the new template's delay for free, exactly
  as re-running `InitEntry` does upstream, whereas a snapshotted field would have to be refreshed
  at the morph site. If a later dispatch owns those two files, moving it onto `Creature` is a
  mechanical change; nothing else needs to move.
- Resolution: **FIXED.** New pure resolver `corpse_linger(&config::Corpse, template_delay,
  is_encounter, rank) -> Duration` (`crates/world-core/src/world.rs:520`, replacing
  `summon_corpse_linger`) + `ENCOUNTER_CORPSE_DELAY_SECS` (`world.rs:517`); the map-side lookup
  `MapState::corpse_linger_for(entry, rank)` (`crates/world-core/src/world.rs:39840`), whose
  `IsEncounter` is `EncounterStore::completed_bits(CREDIT_KILL_CREATURE, entry, map_id) != 0` (a
  credit always occupies a real bit, so non-zero ⟺ "this entry credits an encounter on this map");
  the loader `entities::load_creature_corpse_delays`
  (`crates/world-core/src/entities/creature_load.rs:76`, re-exported at
  `crates/world-core/src/entities.rs:51`), loaded once at startup
  (`crates/world-core/src/world.rs:10841`) and threaded to every map task as
  `MapData::corpse_delays` (`crates/world-core/src/world.rs:17225`). Consumed at both corpse sites:
  the summon/pet death arm (`crates/world-core/src/world.rs:40050`) and the plain-corpse decay
  (`crates/world-core/src/world.rs:40136`). Offline sqlx cache entry added:
  `.sqlx/query-7bf51f9380d226830897a78ed694a616a93ddf15b50acf5a0df14c97d9347b16.json` (generated
  against the live local DB into a scratch `.sqlx`, diffed — 0 differences on the 328 pre-existing
  world-core entries — and copied in as the single new file).
  Regression test: `a_templates_own_corpse_delay_outranks_its_ranks_decay` (world.rs tests), which
  pins the override arm (5 s sheep, 1 s land mine), the elite-shortening 300 s override, the
  encounter hour, the override-beats-encounter ordering, and the unchanged rank fallback.
  - Fail-first transcript (the resolver did not exist; the red is a compile error, as for F3):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core a_templates_own_corpse_delay
    error[E0425]: cannot find function `corpse_linger` in this scope
         --> crates/world-core/src/world.rs:65515:13  (and 65521, 65527, 65533, +3 more)
    error: could not compile `world-core` (lib test) due to 7 previous errors
    ```
  - Green transcript:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core a_templates_own_corpse_delay
        PASS [   0.002s] (1/1) world-core
          world::tests::a_templates_own_corpse_delay_outranks_its_ranks_decay
         Summary [   0.004s] 1 test run: 1 passed, 1114 skipped
    ```

## F5: a looted summon corpse is not accelerated to the minimum looting time [severity: minor] — FIXED 2026-08-01

Filed 2026-08-01, latent before F3 and live after it. Upstream has ONE timer
(`m_corpseExpirationTime`), so `Creature::ReduceCorpseDecayTimer` (`Creature.cpp:2842-2852`,
`MINIMUM_LOOTING_TIME` = 2 min) shortens a summon's despawn as well. The port keeps the summon's
deadline in `sim.summons.temp[..].expires_at` while `accelerate_corpse_decay` only touches
`sim.corpse.decay`, so a picked-clean summon corpse lingers its full 300 s instead of 120 s. It was
latent while the linger was 60 s (already under the 120 s floor); F3 made it observable. 106 of the
516 spell-summonable templates carry a `lootid`. Patch under "Residuals" below.

- Re-derived against cpp_root @2137d9922: `Creature::ReduceCorpseDecayTimer`
  (`src/game/Entities/Creature.cpp:2841-2852`) is
  `if (m_corpseExpirationTime > now + m_corpseAccelerationDecayDelay) m_corpseExpirationTime = now +
  m_corpseAccelerationDecayDelay;`, with `m_corpseAccelerationDecayDelay` initialised to
  `MINIMUM_LOOTING_TIME` (`Creature.cpp:142`, `Creature.h:85` = `2 * MINUTE * IN_MILLISECONDS`). It
  only ever pulls the deadline *forward*, and it is the *same* field the
  `TEMPSPAWN_*_CORPSE_DESPAWN` arms wait on.
- Re-measured against the live DB: **106 of the 516** spell-summonable templates carry a `lootid`
  (unchanged from the filed count). One template is in both sets — 2674 Advanced Target Dummy
  (`lootid` 2674, `corpsedecay` 10) — and the clamp correctly leaves its 10 s alone rather than
  extending it to 120 s, which is why the helper is a `min` and not an assignment.
- Resolution: **FIXED.** New pure helper `reduced_summon_despawn(expires_at, now) -> Instant` +
  `MINIMUM_LOOTING_TIME` (`crates/world-core/src/world/loot_state.rs:1405`), applied beside the
  existing `accelerate_corpse_decay` in the fully-looted / non-skinnable arm of `release_loot`
  (`crates/world-core/src/world/loot_state.rs:1503`). Only an existing deadline is reduced — every
  dead temp summon has one (`creature_died` sets it unconditionally), so this is the whole reachable
  surface, and it cannot invent a despawn for a body that has none.
  Regression test: `looting_a_summon_corpse_clean_pulls_its_despawn_to_the_looting_floor`
  (loot_state.rs tests), pinning 300 s → 120 s, 3600 s → 120 s, and the two no-op directions (60 s
  and 5 s untouched — the 60 s case is exactly why this was latent before F3).
  - Fail-first transcript (compile error; the helper did not exist):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core looting_a_summon_corpse
    error[E0425]: cannot find function `reduced_summon_despawn` in this scope
        --> crates/world-core/src/world/loot_state.rs:1562:13  (and 1567, 1572, 1577)
    error: could not compile `world-core` (lib test) due to 4 previous errors
    ```
  - Green transcript:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core looting_a_summon_corpse
        PASS [   0.003s] (1/1) world-core
          world::loot_state::tests::looting_a_summon_corpse_clean_pulls_its_despawn_to_the_looting_floor
         Summary [   0.004s] 1 test run: 1 passed, 1114 skipped
    ```
  - Full crate gate after both fixes:
    ```
    $ SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings
        Finished `dev` profile [unoptimized + debuginfo] target(s) in 19.46s
    $ SQLX_OFFLINE=true cargo nextest run -p world-core
         Summary [   0.309s] 1101 tests run: 1101 passed, 14 skipped
    $ SQLX_OFFLINE=true cargo check -p world-core
        Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.16s
    ```

## F6: the `TempSpawnType` matrix is collapsed onto `(expires_at, ooc_only)` [severity: minor]

Filed 2026-08-01. `TempSummon` (`world/summon_state.rs`) models upstream's nine `TempSpawnType`
values as two fields, so the death path cannot tell `TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` — whose
lifetime keeps counting down while dead — from `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN`, whose OOC
lifetime stops mattering once dead. Both now take the corpse delay outright, which is right for the
second and can over-extend the first. Needs a `kind: TempSpawnType` field threaded from every
summon site.

Verdict (W5, 2026-08-02): **STILL OPEN, deliberately not attempted — and the premise F3's 2026-08-01
re-derivation rests on is WRONG, which changes what this fix has to do.** Do not implement F6 on the
current write-up.

`Unit::IsDead()` is **`(m_deathState == DEAD || m_deathState == CORPSE)`**
(`classic/src/game/Entities/Unit.h:1836`), NOT "`DEAD`, not `CORPSE`" as F3's re-derivation above
claims. `Creature::SetDeathState(JUST_DIED)` falls through to `Unit::SetDeathState(CORPSE)` in the
same call (`Creature.cpp:1942`), so `IsDead()` is true from the instant a creature dies. Therefore:

- `TEMPSPAWN_CORPSE_DESPAWN` (2), `TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` (7) and
  `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN` (9) — the last being `TemporarySpawn`'s **constructor
  default** — `UnSummon()` the moment the summon dies. **No corpse at all, no loot window.**
- Only the `*_DEAD_DESPAWN` family (1/6/8) waits for `IsDespawned()`, i.e. `GetDeathState() == DEAD`
  (`Creature.h:631`), which is reached only after `IsCorpseExpired()` has run `RemoveCorpse()` — that
  is where the corpse-decay delay belongs.
- `TEMPSPAWN_CORPSE_TIMED_DESPAWN` (3) is its own thing: `SetDeathState` restarts
  `m_expirationTimestamp = now + m_lifetime` at `JUST_DIED` (`TemporarySpawn.cpp:279-284`), so its
  corpse lingers `lifetime` ms and ignores the template/rank corpse delay entirely.

So the port's current unconditional `expires_at = now + corpse_linger_for(entry, rank)` for every
dead temp summon (`world.rs`, the dead-temp-summon arm of `creature_died`) is not merely "unable to
tell 7 from 9" — it is wrong for the whole CORPSE family, and the CORPSE family is the default. F3's
statement "nothing is instant" and F4's rank/`corpsedecay`/encounter resolver are correct for the
DEAD family and over-apply to the CORPSE family. Landing F6 correctly therefore **changes loot
behaviour** for summons that today leave a lootable body.

Why it was not attempted here: the fix needs a defensible `TempSpawnType` for each of the **22**
`temp_summon_creature` call sites, and upstream picks the type per call site, not per API. Some are
already documented and unambiguous (`summon_near_source` = 8; `summon_attacker_at` = 6; the dbscripts
`TEMP_SPAWN_CREATURE` step is `despawnDelay ? TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN : TEMPSPAWN_DEAD_DESPAWN`
per `ScriptMgr.cpp:2041` — note the port passes `ooc_only = true` unconditionally there, a second
divergence; possessed units are `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 5000` per `Unit.cpp:11486`; the
generic spell summon is `(m_duration == 0) ? TEMPSPAWN_DEAD_DESPAWN : TEMPSPAWN_TIMED_OR_DEAD_DESPAWN`
per `SpellEffects.cpp:2768`). Others — `ScriptCtx::summon_at`, `summon_on_path`,
`summon_delayed_attacker_at`, `GameObjectCtx::summon_creature`, the totem and companion paths, the
world-creature spawner — have no single upstream counterpart and each needs its own derivation. That
is a whole dispatch, not a tail-end item, and half of it would leave `world.rs` in a worse state than
the collapsed pair.

Also worth recording for whoever picks it up: **the maintainer's authorisation to widen the public
`ScriptCtx` / `GameObjectCtx` summon signatures is probably not needed.** Every public entry point
already implies its type from `despawn_ms` and its own doc comment; the smallest faithful diff is to
replace `temp_summon_creature`'s `ooc_only: bool` parameter with `kind: TempSpawnType` and map each
call site internally, leaving `crates/content` and the plugin/wasm host surface untouched.

- Resolution: the collapse is gone. `TempSpawnType` (ten variants, 0..=9, documented one-per-variant against `classic/src/game/Entities/Object.h`) plus `TempSpawn { kind, lifetime_ms }` — upstream's adjacent `(spwtype, despwtime)` pair as one value — now live in `crates/world-core/src/world/summon_state.rs`, with three pure functions replacing `(expires_at, ooc_only)`: `temp_summon_expiry`, `temp_summon_tick -> SummonTick::{Hold,RestartLifetime,Despawn}` and `temp_summon_death_expiry`, each a per-variant transcription of `TemporarySpawn::Update` / `SetSummonProperties` / `SetDeathState`. `temp_summon_creature` in `crates/world-core/src/world.rs` takes `spawn: TempSpawn`; the `ooc_only` parameter no longer exists anywhere in `crates/` (verified by grep — the only surviving hits are an unrelated local in a power-regen test). The premise this section warns about is now handled rather than defaulted: the CORPSE family (2/7/9) unsummons on the beat after the kill (`temp_summon_death_expiry` returns `now`), the DEAD family (1/6/8) waits out the corpse-decay deadline, and `CorpseTimedDespawn` (3) takes `decayed.min(now + lifetime)` per `TemporarySpawn.cpp:279-284` — the `Unit::IsDead() == (DEAD || CORPSE)` reading in the verdict above is what the code implements, and the doc comments record it. The per-site mapping was carried through: 176 `TempSpawn::` constructor calls across `crates/content` today, distributed `dead` 43 · `timed_ooc_or_dead` 41 · `timed_ooc` 34 · `corpse_timed` 19 · `timed` 13 · `timed_or_dead` 8 · `timed_ooc_or_corpse` 8 · `corpse` 6 · `manual` 4 (re-counted 2026-08-03, matching the figures the ledger row cites). Pinned by four tests in `crates/world-core/src/world/summon_state.rs` that each iterate `const ALL: [TempSpawnType; 10]` so a new variant cannot silently skip a case — `only_the_regimes_that_expire_while_alive_arm_a_deadline`, `the_corpse_regimes_unsummon_on_death_and_the_rest_wait_out_the_body`, `the_ooc_regimes_restart_their_countdown_only_while_alive_and_fighting`, `a_charmed_summon_does_not_run_out_its_lifetime` (all green 2026-08-03). The deliberate deviation at `summon_possessed` and the `MapEffect::SummonCreatureAtObject` zero-guard (`if despawn_ms == 0 { TempSpawn::dead() }`) are as written below.

### Residuals opened by this fix (the exact patches for F4/F5/F6)

**R1 — APPLIED 2026-08-01 (see F4 above; the file the patch names does not hold the SELECT, so the
delay is loaded as an entry-keyed table instead — rationale under F4).**
**`creature_template.CorpseDelay` is not loaded, and the fix makes that visible.**
`Creature::InitEntry` prefers a non-zero `CorpseDelay` over the rank. The Rust `Creature` has no
such field (`rg corpsedecay` over `crates/` finds only the migration,
`crates/db/migrations/vanilla/0001_initial_schema.sql:524`), so the *pre-existing* plain-corpse
path (`crates/world-core/src/world.rs:40060`, `decay_for_rank(corpse.rank)`) ignores it too.
Measured — the 10 summonable templates with an override, all rank 0, all now getting 300 s where
upstream gives them seconds:

| entry | name | CorpseDelay (s) |
|---|---|---|
| 2673 | Target Dummy | 10 |
| 2674 | Advanced Target Dummy | 10 |
| 2675 | Explosive Sheep | 5 |
| 2676 | Compact Harvest Reaper | 5 |
| 7527 | Goblin Land Mine | 1 |
| 8035 | Dark Iron Land Mine | 10 |
| 8616 | Infernal Servant | 10 |
| 11262 | Onyxian Whelp | 5 |
| 12426 | Masterwork Target Dummy | 10 |
| 15300 | Vekniss Drone | 5 |

These were already wrong (60 s vs 1-10 s); they are now wrong by more. **Treat R1 as
required-before-deploy.** Exact patch, in files this dispatch does not own:
- `crates/world-core/src/entities.rs`, `pub struct Creature`: add next to `pub rank: u8,`
  ```rust
  /// Corpse-decay override (`creature_template.corpsedecay`, seconds); `0` = use the rank's
  /// `Corpse.Decay.<RANK>`. upstream: `Creature::InitEntry`'s `if (cinfo->CorpseDelay)`.
  pub corpse_delay: u32,
  ```
- `crates/world-core/src/entities/creature_load.rs`: add `ct.corpsedecay` to the creature-template
  SELECT and `corpse_delay: u32::try_from(row.corpsedecay).unwrap_or(0),` to the struct literal
  (plus the same default in every other `Creature` literal the compiler flags).
- `crates/world-core/src/world.rs` (owned here, one line each once the field exists):
  `summon_corpse_linger` gains a `corpse_delay: u32` argument and returns
  `Duration::from_secs(u64::from(if corpse_delay != 0 { corpse_delay } else {
  corpse.decay_for_rank(rank) }))`; the plain-corpse site at world.rs:40060 takes the same
  precedence. Upstream's third arm (`IsEncounter(entry, map)` → 3600) needs the encounter store,
  which `MapState` already carries as `sim.encounter_store`.

**R2 — APPLIED 2026-08-01 (see F5 above; landed in `loot_state.rs` as filed, with the clamp factored
into a testable `reduced_summon_despawn`).** A looted summon corpse is not accelerated. Upstream has ONE timer
(`m_corpseExpirationTime`), so `Creature::ReduceCorpseDecayTimer` (`Creature.cpp:2842-2852`,
`MINIMUM_LOOTING_TIME` = 2 min) shortens the summon's despawn too. The port keeps the summon's
deadline in `sim.summons.temp[..].expires_at` while `accelerate_corpse_decay`
(`crates/world-core/src/world/corpse_state.rs:70`) only touches `sim.corpse.decay`, so a
picked-clean summon corpse now lingers its full 300 s instead of 120 s. Latent before this fix
(60 s < 120 s), live now, for the **106** summonable templates with a `lootid`. Exact patch, in a
file this dispatch does not own — `crates/world-core/src/world/loot_state.rs:1486`, beside the
existing `world.sim.corpse.accelerate_corpse_decay(target);`:
```rust
// One timer upstream: shortening the corpse also shortens a temp summon's despawn.
// upstream: `Creature::ReduceCorpseDecayTimer` (MINIMUM_LOOTING_TIME).
if let Some(state) = world.sim.summons.temp.get_mut(&target) {
    let soon = Instant::now() + Duration::from_mins(2);
    if state.expires_at.is_none_or(|at| at > soon) {
        state.expires_at = Some(soon);
    }
}
```

**R3 — the `TempSpawnType` matrix is still collapsed.** `TempSummon`
(`crates/world-core/src/world/summon_state.rs:136`) models the nine upstream types as
`(expires_at, ooc_only)`, so the death path cannot distinguish
`TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` (whose *lifetime* also still counts down while dead) from
`TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN` (whose OOC lifetime stops mattering once dead). Both now
get the corpse delay outright, which is right for the second and can over-extend the first. Fixing
it needs a `kind: TempSpawnType` field on `TempSummon` (summon_state.rs — not owned here) threaded
from every summon site. Left open; the filed finding does not cover it.

- Status 2026-08-02: THREE attempts, and the blocker is now precisely located. It is NOT what earlier
  passes recorded, and two of their premises are refuted:
  `Unit::IsDead()` is `DEAD || CORPSE` (`Unit.h:1836`), not `DEAD`, and `Creature::SetDeathState(JUST_DIED)`
  calls `Unit::SetDeathState(CORPSE)` in the same call (`Creature.cpp:1941`) — so types 2/7/9
  `UnSummon()` the instant the summon dies: **no corpse, no loot window**. And the constructor default
  is a red herring: `WorldObject::SummonCreature`'s `spwtype` has NO default argument (`Object.h:1126`),
  so every upstream site picks explicitly and the ctor value is unreachable through that path.
  **The real blocker is that upstream picks the type PER SCRIPT CALL SITE**, and the ScriptDevAI
  distribution is: DEAD_DESPAWN 79, TIMED_OOC_OR_DEAD 40, TIMED_OOC 40, **CORPSE_TIMED 40**, TIMED 16,
  **CORPSE_DESPAWN 12**, **TIMED_OOC_OR_CORPSE 8**, TIMED_OR_DEAD 5, MANUAL 5. Those land in this port on
  `ScriptCtx::summon_at` and friends — **175 call sites in `crates/content`**. Any single default is
  wrong for roughly a quarter of them, and a CORPSE-family default silently deletes the corpse AND THE
  LOOT for 162 script summons.
  The safe subset is not worth taking either: every site derivable unambiguously (spell effects,
  dbscripts, EventAI, `.npc tempspawn`) is DEAD-family, i.e. identical to today. Only possessed units
  (`CORPSE_TIMED, 5000`, `Unit.cpp:11486`) would change, and Eye of Kilrogg has no loot. Adding a
  nine-variant enum to change one cosmetic corpse timer, while leaving 162 sites on a wrongly-named
  default, buys fidelity in the type NAME that the data does not have — worse than the honest
  `(expires_at, ooc_only)` pair it replaces.
  **To land this you need `crates/content` AND the `ScriptCtx`/`GameObjectCtx` signatures in the same
  dispatch.** That contradicts an earlier note in this report claiming the widening is "probably not
  needed": it is needed, because the type is per-site, not per-API. The maintainer has already
  authorised that widening.
- A separate, measured, high-reachability bug WAS found while surveying this and is filed and fixed as
  `DELTA_eventai_fill#F5`: the dbscript `TEMP_SPAWN_CREATURE` step passed `ooc_only` unconditionally,
  making 184 of 758 rows despawn on arrival.
- Resolution: FIXED, completely, after three previous batches deferred it. `TempSpawnType` (0..=9) and
  `TempSpawn { kind, lifetime_ms }` — upstream's adjacent `(spwtype, despwtime)` pair as one value —
  with three pure functions replacing the `(expires_at, ooc_only)` collapse: `temp_summon_expiry`,
  `temp_summon_tick -> SummonTick::{Hold,RestartLifetime,Despawn}`, and `temp_summon_death_expiry`.
  The port/upstream death-state mapping is recorded in the doc comment: a summon on the map with 0
  health is upstream's `CORPSE`, and upstream's `DEAD` — the state `IsDespawned()` tests, reached only
  after `RemoveCorpse()` — IS the removal, so the corpse-decay deadline the death path arms is
  `IsDespawned()`.
  `tick_temp_summons` now asks `Unit::IsInCombat()`, which in classic is ONLY the `UNIT_FLAG_IN_COMBAT`
  bit (`Unit.h:1631`), OR'd with the live melee table because the port publishes that bit from an
  event-driven refresh. Load-bearing: the triage patients hold that flag without a fight, which is
  exactly how their 5 s `TIMED_OOC_OR_CORPSE` clock stays frozen until they are bandaged.
  **The per-site mapping is the substance of this fix, and it could not have been defaulted.** 245
  upstream `SummonCreature` calls were extracted mechanically and joined to the 180 Rust sites by NPC
  constant and file, with 65 hand-resolved. 176 `crates/content` sites were rewritten:
  `dead` 43 · `timed_ooc_or_dead` 41 · `timed_ooc` 34 · `corpse_timed` 19 · `timed` 13 ·
  `timed_or_dead` 8 · `timed_ooc_or_corpse` 8 · `corpse` 6 · `manual` 4 — a distribution matching
  upstream's own ScriptDevAI shape.
- Two rules had to be stated and are recorded in code rather than left implicit:
  PROMOTION — where upstream's regime carries no timer but the port site passes one (22 sites; upstream
  itself frequently passes a dead `despwtime`), the port's timer is kept and the OOC/plain sibling of
  the SAME death family is used (`DEAD`->`TIMED_OOC_OR_DEAD`, `CORPSE`->`TIMED_OOC_OR_CORPSE`).
  Alive-side behaviour is preserved exactly; death-side becomes upstream's. Deleting those timers is a
  separately reviewable change.
  INFERENCE — ~30 sites have no upstream `SummonCreature` counterpart (AQ40 tentacles and globs are
  spell-driven; Darrowshire; Searing Gorge; Hillsbrad; Stranglethorn; Scarlet Monastery's Mograine; the
  Hinterlands picnic basket, a vmangos port). Each keeps today's observable regime per method, recorded
  as a per-site value and never as an API default.
- Deliberate deviation, stated rather than hidden: `summon_possessed`. Upstream is
  `SetSummonProperties(TEMPSPAWN_CORPSE_TIMED_DESPAWN, 5000)` (`Unit.cpp:11486`), but the possession's
  END rides the `TEMPSPAWN_LINKED_AURA_OWNER_CHECK` link `TakePossessOf` arms. This site arms no link,
  and `uncharm` was verified NOT to remove the possessed body — so kind 3 would leak Eye of Kilrogg
  forever. `TIMED_OR_CORPSE` keeps the port's spell-duration timer and gives upstream's near-immediate
  corpse (0 s vs 5 s) rather than a DEAD-family 300 s.
- Residual, recorded: `TIMED_OR_DEAD` lets the timer end a CORPSE early where upstream's `Pet` always
  waits the body out, so a timed guardian dying with little duration left decays sooner. Accepted as
  the closer of two inexact fits — `TIMED_OOC_OR_DEAD` would freeze a combat pet's countdown, which
  `Pet::Update` never does.
- Also: a killed totem now leaves NO corpse, matching `Totem::Update` (`Totem.cpp:83-100`), which
  unsummons on `!IsAlive()`.
- Evidence: four tests, each iterating ALL TEN variants so a new one cannot silently skip a case.
  RED via mutation: `CorpseDespawn unsummons the beat after the kill`, 2 of 4 failing.
- Bonus defect found while wiring this, same class as `DELTA_eventai_fill#F5`:
  `MapEffect::SummonCreatureAtObject` with `despawn_ms == 0` produced an already-expired summon, reaped
  on the first out-of-combat beat. Its only user is the Sunken Temple Hakkari-circle waves (4 sites),
  so **those minions were never seen**. Upstream is `TEMPSPAWN_DEAD_DESPAWN, 0`
  (`sunken_temple.cpp:436-465`). Now zero-guarded, as are `SummonCreatureAt` and `OnPath`.

# Acknowledged divergences
- Synchronous `SummonCreature` -> guid-at-allocation + off-task `load_summon_template` arriving
  via `MapCommand::TempSummonArrived` (`world.rs:21867-21897`, `finish_temp_summon` 21902).
  Faithful per KNOWN; the returned guid is fixed at counter allocation as documented.
- `WorldObject::SpawnCreature` / `SpawnGameObject` (DB-guid + `CanSpawn`/spawnMask + `LoadFromDB`)
  -> map-local respawn/pool path (`respawn_creature` 14885, `SpawnChange::SpawnCreature/
  SpawnGameObject` 12123, CanSpawn linking gate 11711). Architecture translation (ADR 0001).
- `SummonGameObject(despwtime)` -> `summon_wild_object` (`world.rs:22279`) with a duration timer
  and 5-minute default; upstream's `SetRespawnTime(despwtime / IN_MILLISECONDS)` ms->s is the
  same observable timed despawn.
- `settings.level` -> `SummonScaling.owner_level` (clamp_to_band mirrors the per-handler clamp);
  guardian faction/model overrides applied at `finish_temp_summon` (21919-21948); active-object,
  totem health override, spawn-counting present.
- Duration-0 + `ooc_only = false` == MANUAL_DESPAWN (scripts own despawn via
  `remove_temp_summon`) — matches KNOWN for patients/guardians.

# Deferred (tracked)
None in scope; KNOWN lists the pipeline as ported (M4.m), not as carrying named gaps here.

# Ledger & tag discrepancies
- `crates/world-core/src/world.rs:26528` comment claims duration-0 SPAWN "lingers until out of
  combat", but the code (F2) makes it linger forever. Comment and behavior disagree; the comment
  describes the correct upstream semantics.
- `TempSummon` (world.rs:2766) models 10 `TempSpawnType` variants with two booleans. The doc on
  `ooc_only` (2771) cites `TEMPSPAWN_TIMED_OOC_*` but does not note that the in-combat reset
  half of those types is unmodeled (F1). Doc-accuracy note, not a code tag error.
- The `setRun` / `pathId` / `forcedOnTop` / `corpseDespawnTime` members of `TempSpawnSettings`
  are not threaded through `temp_summon_creature`. Not exercised by classic EventAI/guardian
  data (EventAI summons use setRun=false/pathId=0/forcedOnTop=false; CreatureAI.cpp:376 same), so
  not a behavioral finding for the implemented surface — recorded so the ledger reflects the
  reduced settings surface.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: 5 (`SummonCreature(TempSpawnSettings)`, convenience overload,
  `SummonGameObject`, `SpawnGameObject`, `SpawnCreature`) + `TempSpawnSettings` /
  `TempSpawnType` / `TemporarySpawn::Update` despawn matrix. Mapped via behavior + provenance
  comments (no missing symbols; all five entry points have Rust counterparts).
- Constants verified against headers: `TempSpawnType` 0-9 (Object.h:44-56) — Rust does not use
  the numeric values (it remodels), so no numeric-constant mismatch to check; `m_corpseDelay`
  default 60 (Creature.cpp:143) cross-checked for F3.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none (no slice-specific TEST_CMD; `cargo check` not required for a read-only audit).
