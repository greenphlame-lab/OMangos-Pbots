# Hand-off — finish the deferred instance sub-events (engine verbs + data)

Paste into a FRESH `claude` session at repo root. First instruction:
**read this end-to-end, then build the remaining engine features so the flagged instance sub-events
go live. No deferrals — build the verbs/subsystems, don't flag them.**

## Status (what already shipped, on `main`, pushed)

A six-agent content sweep ported every instance sub-event that existing ScriptCtx verbs allowed, plus
two that needed engine work this session:
- `9c52acdf` feat(world): `MapEffect::CreatureAttackCreature` verb → DM Highborne charge Immol'thar.
- `20b81c07` feat(content): BRD Phalanx re-bars the door (used the existing `set_escort_waypoint`).
- `bfaa51bb` feat(content): SFK Nandos pack + Void Walker formation, DM Felvine respawn, Scholo
  Rattlegore reseed + Viewing Room door, ZG Jeklik bat-form + wipe-respawn + rider stagger, BRS taunts.

Also already done earlier this session and pushed: the audit-fix sweep (pet-kill loot, vendor honor
gate, realm flags, /bot stats, guild verbs, loot per-viewer, auction notifications, account-data MD5s,
honor last-week + migration 0071, etc.) and the AH-actor (ADR 0012). `git log --oneline -30` shows it.

## What REMAINS — build these (each is a real multi-file engine feature)

### A. Emerald-dragon rotation (`crates/content/src/world_scripts/bosses_emerald_dragons.rs`)
The four green world bosses (Ysondre 14887, Lethon 14888, Emeriss 14889, Taerar 14890) rotate: when
one dies, after a ~30h timer the next spawns at a roam point. A worker ported the data+algorithm but
it was reverted (dead code) because it needs a persisted world-state subsystem. BUILD that:
- `crates/world-core/src/world_state.rs:20` — add an `EmeraldDragons` member to `WorldState` (mirror
  `ahn_qiraj`/`scourge_invasion`): a 4-bit dead mask, a respawn timer, and the chosen spawn positions.
  Add `record_death(index)` and `tick(diff_ms) -> Option<respawns>`.
- `crates/world-core/src/world.rs:4490` `set_silithus_boss_killed` is the exact precedent for the
  ScriptCtx verb — add `set_emerald_dragon_died(entry)` (lock `world_state`, record, persist).
- `crates/world-core/src/world.rs:10978` `spawn_world_state_ticker` drives the periodic tick; add the
  emerald tick there and, on respawn, summon each dragon via the cross-map summon
  `world.summon_creature(map, entry, x, y, z, o)` (`world.rs:9535`). `orchestrate_scourge_invasion`
  (`world.rs:11058`) is the model for "decide under lock, summon after releasing it".
- Persistence: reuse the generic `saved_variables` table (`world.rs:9940`/`load_saved_variables`)
  rather than a new migration — the state is small (mask + timer + 4 positions). Initialise the
  subsystem from it at boot (where the AQ/scourge state is restored).
- Content: re-create `EMERALD_DRAGONS` + the spawn table (coords/map/path: points 0–1 on map 0, 2–3 on
  map 1; only point 0 has waypoint path 1) + `choose_rotation` (the shrinking-pool shuffle), and wire
  each dragon's `just_died` to `ctx.set_emerald_dragon_died(entry)`. upstream:
  `bosses_emerald_dragons.cpp` `JustDied`, `WorldState::RespawnEmeraldDragons`, `emeraldDragonSpawns`.

### B. Deadmines reinforcements / guards / chest (`crates/content/src/eastern_kingdoms/deadmines.rs`)
The module doc (`deadmines.rs:1`) itemises the flags. Build two engine primitives:
- **Activate-inactive-spawn-by-guid** `MapEffect`: upstream `instance_deadmines` activates specific
  inactive DB spawns by guid (`GUID_PREFIX + 200..=206` for the three Defias reinforcement patrols;
  the guards-to-door step moves the door guards). Add a `MapEffect` that spawns/activates a creature
  by its DB spawn guid (and/or moves a named spawn-group to a point). Wire the reinforcement spawns to
  each wing-boss `SetData(DONE)`.
- **Native `on_player_enter` MapScript hook** (shared with C below): the Mysterious Chest respawn
  (`DoRespawnGameObject(GO 180024, HOUR)` gated on quest 7938 complete-but-unrewarded) fires from
  `OnPlayerEnter`. `MapEffect::RespawnGameObject { entry }` already exists; the hook does not.
- Sneed's Shredder reveal is EventAI/DB-driven (creature death-summon), not a script — leave it.

### C. Native `on_player_enter` MapScript hook (engine, shared by B + Scholo)
- `crates/world-core/src/scripts.rs:1022` `trait MapScript` — add `fn on_player_enter(&mut self,
  player: ObjectGuid) {}` next to `on_creature_create`/`on_creature_death`.
- `crates/world-core/src/world.rs:70165` `map_script_on_creature_create` is the model — add
  `map_script_on_player_enter`.
- Fire it at `crates/world-core/src/world.rs:19961` (`dispatch.fire_map_player_enter(task, guid)` is
  the plugin fire; add the native call alongside).
- The quest-gated cases (Deadmines chest) need the player's quest status inside the script. Thread a
  quest-check closure into the hook, or have the hook return a request the MapState resolves with the
  player's quest log (the firing site has the player). Then: Scholomance reload-reseed
  (`scholomance.rs` — re-enter an already-DONE instance → reseed the entrance room) and Deadmines
  chest both wire to it. upstream: the `OnPlayerEnter` arms.

### D. ZG Bat Rider bombing run (`crates/content/src/eastern_kingdoms/zulgurub.rs`)
The two Gurubashi Bat Riders (entry **14750**) should fly a strafing bomb path. Verified: entry 14750
has ZERO `creature_movement_template` rows in this DB **and none in vmangos** — genuine data-block.
- **Author** the waypoints: add a migration under `crates/db/migrations/characters/` (next free number;
  characters migrations track in `vanilla._sqlx_migrations`, apply with
  `?options=-csearch_path%3Dvanilla`) inserting a `creature_movement_template` path (e.g. pathid 1) for
  entry 14750 — a circular bombing run over the Jeklik platform (derive coords from the platform around
  `-12281, -1392, 146`).
- Add a **summon-on-path** verb: a `MapEffect` (or extend the summon effects) that summons a creature
  and starts it on a named `creature_movement_template` pathid. `walk_movement_template` (`world.rs:4064`)
  starts path 0 for the AI's own creature — generalise to a summoned creature + arbitrary pathid. Wire
  the rider summons in `zulgurub.rs` (the stagger + untargetable are already done). upstream:
  `boss_jeklikAI` `bat->GetMotionMaster()->MovePath(1)`.

### E. Lower-priority / cosmetic (do after A–D, or note as faithful approximations)
- Scholo necrofiend patrol (summon-on-path — reuse D's verb).
- BRS arena spectators walk-around (`blackrock_spire.rs` flags): needs summon-returning-guid (MapEffect
  is fire-and-forget today; the guid surfaces via `on_creature_create`), a passive/REACT_DEFENSIVE
  effect, a face-to-raw-orientation effect, and a delayed-despawn effect. The 5% taunts are already done.
- DM ogre-suit disguise (`dire_maul.rs`): vmangos-only, a whole creature-gossip + player-aura + learn-
  spell subsystem — a large separate feature, not a dire_maul.rs edit.

## Engine extension points (verified this session)
- `enum MapEffect` — `crates/world-core/src/scripts.rs:699`; applied in
  `MapState::apply_map_effects` — `crates/world-core/src/world.rs:69488` (add a match arm; `now` is in
  scope). The `CreatureAttackCreature` commit (`9c52acdf`) is a complete worked example of adding a verb.
- `trait MapScript` hooks — `crates/world-core/src/scripts.rs:1022`; fired via `map_script_on_*`
  (`world.rs:70165+`).
- Task primitives already present: `begin_attack(attacker, victim, now)` (`world.rs:40561`),
  `summon_creature(map,…)` (`world.rs:9535`), `walk_movement_template` (`world.rs:4064`),
  `set_escort_waypoint` (`world.rs:2994`), `set_react_state`, `set_facing`, `set_creature_visible`.
- ScriptCtx world-state verb precedent: `set_silithus_boss_killed` (`world.rs:4490`).

## GOTCHAS — heed these (all cost real time this session)
- **OOM is the #1 hazard.** NEVER run `cargo fmt --all` or `rustfmt` over `crates/world-core/src/world.rs`
  — that file is ~75k lines and rustfmt OOMs the box every time regardless of free memory. Format only
  the *changed* files, excluding world.rs: `git diff --name-only --diff-filter=d | grep '\.rs$' | grep
  -v 'world-core/src/world.rs' | xargs rustfmt --edition 2024`. Hand-format world.rs edits to match.
- **Cap every cargo build at `-j2`** and run gate steps ONE command at a time (never chain check+clippy+
  test). `cargo nextest run --workspace` is the worst OOM offender — use scoped `cargo check -p <crate>
  --tests -j2` and `cargo test -p <crate> -j2 <filter>` instead. Kill any leftover `vanilla-world`
  server process (it holds ~3GB) before building: `ps -o pid,rss,comm -u $(id -u) | sort -k2 -nr | head`.
- **DB**: `postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`, always up. Set
  `DATABASE_URL` for `query!` validation; `SQLX_OFFLINE=true` for offline builds.
- **sqlx**: after a new/changed `query!`, run `cargo sqlx prepare --workspace`, then `git checkout --
  .sqlx/` (it spuriously deletes ~22 feature-gated caches), keep the new `??` files, and `git rm` any
  genuine orphan (the pre-modification hash of a changed query). Runtime `sqlx::query_as`/`query` need
  no prepare.
- **Migrations**: never edit an applied one; add a NEW numbered file. Characters migrations apply with
  `sqlx migrate run --source crates/db/migrations/characters --database-url ".../mangos?options=-csearch_path%3Dvanilla"`.
- Content scripts: `crates/content` denies `clippy::indexing_slicing` (use `.get()`), pedantic on,
  `doc_markdown` (backtick CamelCase like `EventAI`). The full gate: `cargo fmt --check` (per-file),
  `taplo fmt --check`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo check`, scoped
  `cargo test`, `typos`, `ast-grep scan`. `.typos.toml` allowlists upstream-misspelled idents (e.g.
  `LOOTITEM_TYPE_CONDITIONNAL`).

## Oracles
cmangos ScriptDevAI: `/home/cg/Code/forgejo/Karatefylla/mangos/classic/source/src/game/AI/ScriptDevAI/scripts/`.
vmangos (more script-complete, different schema): `/home/cg/Code/forgejo/cg/vmangos-core/src/scripts/`
and its DB migrations under `vmangos-core/sql/migrations/` (data is in vmangos schema — adapt, don't copy).

## On landing
Small reviewable commits, each gate-green and pushed (the user wants commit+push when done). Update the
content audit notes. Engineering standards: `~/.claude/CLAUDE.md` + `AGENTS.md`.
