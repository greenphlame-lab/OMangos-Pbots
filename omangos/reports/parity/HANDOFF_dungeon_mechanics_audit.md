# Handoff — Dungeon mechanics audit (all classic instances)

## Why this session exists

The production bug sweep (`~/.claude/plans/quiet-twirling-pine.md`, branch
`fix/production-bug-sweep`) fixed a batch of dungeon bugs, but almost every one turned out to be a
**general engine gap that surfaced in one dungeon**, not a one-off. The reported dungeon is just the
one a tester happened to hit — the same mechanic is broken everywhere it's used. Expect more broken
dungeons. This session audits the *mechanic categories* that already failed, across **all** vanilla
instances, against the C++ oracle.

Oracle: `../mangos-classic` (CMaNGOS classic).
More script-complete vanilla reference for gaps: `../vmangos-core`.
Rust instance scripts: `crates/content/src/…`; engine: `crates/world-core/src/world.rs`.
DB (dev, may be down — `ss -ltn | grep 5432`): `mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`.
Builds: `SQLX_OFFLINE=true`. Gate is in `AGENTS.md` / the plan's Verification section.

## Root-cause patterns already proven (use as the audit lens, not a fresh hunt)

1. **Delayed-dbscript source vanishing.** A later script step can't find its source/actor because an
   earlier step despawned or teleported it. Fixed instances: goober despawn-on-use (ZF gong,
   `37b6bc62`), MOVE_TO-to-origin (`0880cd2d`). **Check:** every `dbscripts_*` chain that despawns/
   moves a GO or creature and *then* references it (cmd 10 TEMP_SUMMON with the source, RESPAWN_GO,
   MOVE_TO followed by a source-relative step).
2. **GO create-block completeness / post-create field updates are ignored by the 1.12 client.**
   Proven live for `GAMEOBJECT_ROTATION` (`ecb034ac`): the client bakes an object's transform on the
   CreateObject block and ignores any later values-update. **Un-chased lead:** `corpse_equipment_fields`
   (`update::corpse_object` + the follow-up at the same site in `build_create`, world.rs ~83860) is
   sent as the *same* kind of post-create follow-up — corpse worn-gear visuals likely have the
   identical bug. Verify against a real client / capture, then fold the fields into the corpse create
   the way `create_gameobject` now folds rotation. Audit any other "create then patch indexed fields"
   site (creature virtual weapons `creature_extra_fields` — those *are* observed to work, so confirm
   which follow-ups the client honors vs. ignores).
3. **Static ownerless GO handlers only worked for player-spawned instances.** Fixed for
   SUMMONING_RITUAL (UBRS Emberseer altar, `5c87eb5b`). **Check:** other GO-Use arms that assume a
   `summoner`/owner and early-return for DB-placed dungeon objects (SPELLCASTER, GOOBER with a
   trigger, CAMERA, any `self.rituals`/owner-keyed lookup).
4. **Chest Use vs. loot split.** `open_lock` (spell/lockpick) didn't run the chest's `Use()`; fixed
   with a shared `use_chest` helper (`dfba0d3a`). **Check:** dungeon chests/clams behind a lock that
   drive a `data6` event or an instance `GO_ACTIVATED` watcher.
5. **Item `startquest` is unmodelled in world-core** (only playerbot crates read it). "Loot item →
   it starts a quest" has no core support. **Check:** dungeon quest chains that start from a looted
   item; this is a real feature gap, needs a design call before building.
6. **Area vs. parent-zone resolution** (`ad7ded5d`) and **instance graveyard lookup** (`8650ea34`)
   are fixed — reconfirm they cover all instance maps (each dungeon's `world_safe_locs` / area rows).

## Scope — every classic dungeon + raid

Dungeons: Ragefire Chasm, Wailing Caverns, Deadmines, Shadowfang Keep, Blackfathom Deeps, Stockade,
Gnomeregan, Razorfen Kraul, SM (Graveyard/Library/Armory/Cathedral), Razorfen Downs, Uldaman,
Zul'Farrak, Maraudon, Sunken Temple, Blackrock Depths, Lower/Upper Blackrock Spire, Dire Maul
(East/West/North), Scholomance, Stratholme (Live/UD).
Raids: Molten Core, Onyxia's Lair, Blackwing Lair, Zul'Gurub, Ruins of AQ (20), Temple of AQ (40),
Naxxramas (if present in the port).

## Mechanic categories to audit per instance

For each instance, cross-check the oracle's `InstanceScript` + `instance_template` + the DB
`gameobject`, `gameobject_template`, `dbscripts_*`, `areatrigger_*`, `conditions` rows against the
Rust port:

- **Doors / portcullises / gates** — open on encounter start/end, key, lever, or event; correct
  start state (`gameobject_addon.state`); do they actually toggle for all observers.
- **Levers / buttons / altars / gongs / summon GOs** — GO-Use handlers, delayed summons, ritual
  altars (pattern 3), gongs (pattern 1).
- **Key / attunement / areatrigger gates** — required item/quest/rep; the areatrigger script has the
  player param (`dispatch_area_trigger_script`); Seal-of-Ascension-style checks (Bug 5 pattern).
- **Boss encounter scripts** — phase transitions, adds/summons, enrage timers, "hold at 1 HP"
  scripted survival, event relays, `killed_unit`/`on_spawn` hooks.
- **In-dungeon quest chains** — quest-item loot (pattern 5), turn-in NPCs, escort/relay events.
- **Graveyard / spirit release, instance reset/save, saved-raid binding** (patterns 6).
- **Traps** — proximity-trap arm/fire, linked traps on GO use.

## Method (read-only first, then fix in small green commits)

1. **Fan out read-only** (Explore / parity-verifier agents or the `/parity-coverage` skill): one
   agent per dungeon cluster, each producing a findings list keyed to the 7 mechanic categories and
   the 6 root-cause patterns. Report file per cluster under `reports/parity/`.
2. **Triage** into: general-engine (fix once, helps every instance) vs. content-specific vs.
   genuine data-block. Prioritize general-engine.
3. **Fix** each as an independent tree-green commit with an `upstream:` provenance tag; add an
   in-process regression test where the logic is testable (as done for GO rotation).
4. **Flag anything needing a live client** (visibility, exact packet behavior, encounter timing) for
   a dedicated live session — the wow MCP drives a real 1.12.1 client, but keep the server up only
   briefly (it eats memory by design; coordinate if other work runs in parallel).

## Guardrails learned this sweep (do NOT repeat these mistakes)

- **Verify the plan's premises against the oracle before coding.** This sweep had two wrong
  premises: `skill_for_lock_type` was already complete/faithful, and the Bug 17 `build_create`
  in-flight-leg fix is *forbidden* (a documented FIELD DECISION: every spline-in-create variant
  crashed the 5875 client — `create_creature(.., None, ..)` is intentional). Don't touch
  crash-sensitive movement/create code speculatively.
- **`clippy::pedantic doc_markdown`** flags bare `SCREAMING_CASE` C++ symbols in `///` docs — backtick
  them.
- **`.gobject add` persists a DB row** — delete it (`.gobject delete <guid>`, and verify the row is
  gone) after a live GO test.

## Deliverable

A triaged findings report (`reports/parity/DUNGEON_MECHANICS_AUDIT.md`) + a series of tree-green
commits for the general-engine fixes, with content-specific and live-needed items clearly separated.
Gate green, nothing pushed without the user's say-so.
