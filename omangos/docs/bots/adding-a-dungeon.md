# Adding a dungeon route

A bot tank that leads a group through a 5-man (design §16 D27) walks the dungeon's **route**: its
creature packs in clearing order, each with a spot to pull it from. A route is **generated, then
authored** (D28):

1. `tools/route-gen` reads the dungeon's spawns from the content DB and its navmesh from `data/nav`,
   clusters the spawns into packs, orders them from the entrance to each boss, and writes a TOML file.
2. You review that file and commit it under `crates/playerbot/src/dungeon_route/routes/`. It is
   compiled into the server binary with `include_str!`; the server never reads route data at runtime.
3. You write the dungeon's **overrides** in Rust next to it (`crates/playerbot/src/dungeon_route/<dungeon>.rs`):
   doors to wait for, objects to use, packs to skip, safe pull spots, waits for patrols.
4. You register both, and the tests prove the route parses, the bosses come in order, and every
   override still lands on the pack it was written for.

The contract itself (types, parser, `plan`) is `crates/playerbot/src/dungeon_route.rs`. How the dungeon
lead walks a route, and how to verify it live, is the companion guide on the lead loop.

The worked example throughout is **the Deadmines** (map 36).

## 1. Generate

You need a local content DB (Postgres, the `vanilla` schema `dbtool import` loads) and the extracted
`data/dbc` and `data/nav`.

```sh
cargo run -p route-gen -- \
    --map 36 \
    --db-url postgres://mangos:mangos@127.0.0.1:5432/mangos \
    --data-dir data \
    --out crates/playerbot/src/dungeon_route/routes/deadmines.toml
```

`--db-url` is required and has **no environment fallback**, on purpose: a `DATABASE_URL` in your
shell or `.env` may point at a production server. The tool only runs `SELECT`s. `--schema`
(default `vanilla`), `--name` (default: the `Map.dbc` name) and `--pack-radius` (default 10 yd)
are optional. `RUST_LOG=debug` lists every spawn left out and why.

The output is deterministic: the same DB and navmesh give a byte-identical file, so a regenerate
reviews as a diff. It is already in the repository's `taplo fmt` style, so `taplo fmt --check` passes
on it as written.

### What the generator does

- **Spawns.** Every `creature` on the map, except script-only spawns (`spawnMask` 0, such as the
  Deadmines' post-boss patrols, which are not there when the group zones in), critters, and units
  players cannot attack. A random-entry spawn (`creature.id` 0) takes its lowest
  `creature_spawn_entry`.
- **Packs.** Two spawns share a pack when the content bonds them (a `creature_linking` or
  `creature_linking_template` row with an aggro flag, or a creature spawn group), when they stand
  within either one's call-for-help radius (`CallForHelp`, else the reference's 5 yd), or when they
  stand within the pack radius of each other in line of sight. Packs chain: A-B and B-C make one.
- **Bosses.** Every `instance_encounters` kill credit whose creature spawns on the map. When the credit
  creature is summoned instead (Sneed is ejected from Sneed's Shredder), the spawn whose template spell
  summons it carries the boss.
- **Entrance.** The `areatrigger_teleport` landing for the map (lowest trigger id).
- **Order.** The bosses, in encounter order, cut the route into legs: entrance → first boss → second
  boss … Every other pack joins the leg its detour lengthens least (navmesh path distance), and is
  cleared in order of its path distance from that leg's start.
- **The walked path.** The straight line a real group walks: the navmesh path entrance → first boss
  → second boss … in encounter order, written into the file as its `[[path]]` points.
- **Off the path.** A pack is cleared only when a member's aggro radius plus 5 yd (the pull's own
  drag) reaches a point of the walked path that the member can see — what a group walking past it
  would pull anyway. Every other pack is written `off_path = true`: it keeps its place and its id
  (so the overrides' pinned ids survive a regenerate) but the plan walks past it. A pack the
  overrides write a step for (a door, an object, a pull spot, a wait) or keep (`KeepPack`, or the
  edits file) is cleared wherever it stands; bosses always are.
- **Pull spot.** Walking back along the way the group came (up to 45 yd, past the previous pack if
  need be), the first point on the ground and reachable from the entrance that is out of the pack's own
  aggro radius and out of every not-yet-cleared creature's aggro radius plus 5 yd — the packs still
  ahead, and every off-path pack, which is never cleared. The way the group came runs through the
  packs it clears only. A creature only counts when it can see the point. If no point clears, the generator writes the one that comes
  closest, marked `CROWDED`, with how many yards it falls short.

The navmesh ignores doors (they are game objects), so the order and the paths assume every door is
open. The overrides add the doors back.

## 2. Review the file

Each pack carries a comment line naming its members:

```toml
# Rhahk'Zor, Defias Watchman x2
[[pack]]
id        = 30
center    = { x = -192.9, y = -452.0, z = 54.5 }
pull_spot = { x = -187.0, y = -431.7, z = 54.1 }
spawns    = [3600074, 3600080, 3600081]
boss      = "Rhahk'Zor"
patrol    = true
```

Check, against the dungeon as you know it (and the C++ instance script under
`../mangos-classic/src/game/AI/ScriptDevAI/scripts/`):

- **The boss order.** The generator logs it (`route written ... bosses=[...]`).
- **`CROWDED` packs.** A shortfall of a yard or two is noise; a big one is a pull that will drag in a
  neighbour. Either accept it, give the pack a `PullSpot` override, or regenerate with a different
  `--pack-radius` (larger merges neighbours into one pull; smaller splits them).
- **`UNREACHABLE` packs.** The navmesh found no path; the order around them fell back to straight
  lines. Usually a creature in water or on an unmeshed ledge: skip it or move its pull spot.
- **Doors and events.** Find, for every door, the first pack past it (section 3).
- **Optional areas** the group should not wander into.

For the Deadmines the run gives 140 packs from 191 hostile spawns, the bosses in the order Rhahk'Zor,
Sneed's Shredder, Gilnid, Mr. Smite, Cookie, Captain Greenskin, Edwin VanCleef. 26 packs are off the
walked path and skipped, so the run clears 114 (the ids are unchanged from the all-packs route): the
side galleries of the mine (packs 8, 10, 14, 16, 24, 25, 27, 35, 37 and 41, Miner Johnson's
alcove), the lumber mill's far Goblin Woodcarver (47), the foundry floor below the walkway (75, 76,
78), a Strip Miner pair in the cove tunnel (88), the shipbuilders along the cove's edges (96, 99,
100, 103, 105, 109), the pirates on the beach behind the ship (108, 115, 116, 117) and one on the
upper deck (127). The 25 `CROWDED` packs are mostly a few yards short in the dense mine and on the ship's
decks.

`--pack-radius` and the reach margin decide what a group walks past. A pack the line should clear
but does not (or the reverse) is a hand edit: see "Reviewing and fixing a route in the viewer".

Do not hand-edit the generated file; anything you would change belongs in the overrides, which
survive a regenerate.

## 3. Write the overrides

Create `crates/playerbot/src/dungeon_route/<dungeon>.rs` with the map id and a `const OVERRIDES`:

```rust
pub(super) const MAP_ID: u32 = 36;
pub(super) const OVERRIDES: &[RouteOverride] = &[ /* ... */ ];
```

The override kinds (`RouteOverride`):

| Override | Use it for |
|---|---|
| `SkipPack(pack)` | an optional pack, or one off the way to every boss |
| `KeepPack(pack)` | a pack the generator marked `off_path` that the group must clear after all |
| `PullSpot { pack, at }` | a pull spot the generator got wrong (a doorway, a crowded spot) |
| `WaitBefore { pack, ms }` | letting a patrol pass, or an event play out |
| `UseObject { pack, object }` | an object to use before the pack: a door anyone can click, a lever, an event object |
| `AwaitDoor { pack, door }` | a door that must be open before advancing to the pack (a boss's death opens it, or a `UseObject`) |

`object` and `door` are `gameobject.guid`s; `pack` is the generated pack id. The lead loop walks a
step as: use the objects → wait for the doors → go to the pull spot → wait → pull.

Find the doors and events in the instance script (`instance_<dungeon>.cpp`: `DoUseDoorOrButton` on a
boss's `SetData(..., DONE)`; `GOUse_*` scripts) and the content (`gameobject` rows of type 0 doors and
type 1 buttons on the map, and `dbscripts_on_go_use` / `dbscripts_on_go_template_use` for levers). A
door's `gameobject_template.data1` is its lock: look the lock up in `Lock.dbc`; a lock whose key is
`LOCKTYPE_QUICK_OPEN` with no skill is a door anyone clicks open.

### Pin every pack id

Pack ids are the generator's, in clearing order, so a regenerate can renumber them. Name each pack an
override uses as a constant, and pin it in the module's tests to a spawn it must contain:

```rust
/// The first pack past the Factory Door (Rhahk'Zor's).
const PAST_FACTORY_DOOR: u32 = 31;

#[test]
fn every_override_names_the_pack_it_was_written_for() {
    for (pack, spawn) in [(PAST_FACTORY_DOOR, 3_600_029) /* , ... */] {
        assert_eq!(route().pack_of_spawn(spawn).map(|p| p.id), Some(pack));
    }
}
```

After a regenerate that fails this test, look up each pinned spawn's new pack id
(`DungeonRoute::pack_of_spawn`, or search the TOML for the guid) and update the constants.

### The Deadmines' overrides

From `instance_deadmines.cpp`, `deadmines.cpp` and the map's doors and levers
(`crates/playerbot/src/dungeon_route/deadmines.rs`):

- **Factory Door** (`3600001`) opens on Rhahk'Zor's death: `AwaitDoor` on pack 31, the first past it.
- **Heavy Door "to sneed"** (`3600006`, lock 86: quick-open, no skill) into the lumber mill:
  `UseObject` then `AwaitDoor` on pack 43.
- **Mast Room Door** (`3600005`) opens on Sneed's death: `AwaitDoor` on pack 52.
- **Heavy Door "to gilnid"** (`3600007`) out of the mast room: `UseObject` then `AwaitDoor` on pack 66.
- **Foundry Door** (`3600004`) opens on Gilnid's death: `AwaitDoor` on pack 80.
- **The Iron Clad Door** (`3600002`) opens when someone uses the **Defias Cannon** (`3600003`); Mr.
  Smite sounds the alarm and the door's three guards come to it, and 15 s later he sounds it again.
  On pack 94 (the first guard): `UseObject` the cannon, `AwaitDoor` the Iron Clad Door, a `PullSpot`
  beside the cannon (the generated one is in the doorway), and `WaitBefore` 15 s for the guards.
- **The beach** behind the ship: packs 108, 115, 116 and 117 are off the way to every boss, partly in
  the water: `SkipPack`.

## 4. Register

In `crates/playerbot/src/dungeon_route.rs`, add the module and both registry rows:

```rust
mod deadmines;

const ROUTE_FILES: &[(u32, &str)] = &[(
    deadmines::MAP_ID,
    include_str!("dungeon_route/routes/deadmines.toml"),
)];

const ROUTE_OVERRIDES: &[(u32, &[RouteOverride])] = &[(deadmines::MAP_ID, deadmines::OVERRIDES)];
```

`route_for_map(map_id)` and `overrides_for_map(map_id)` then serve them, and `plan(route, overrides)`
is the step list the lead loop walks.

## 5. Verify

```sh
# The contract and the dungeon's own tests: every embedded route parses and is filed under its
# map; the dungeon module's boss order, override pins and event steps.
cargo nextest run -p playerbot -E 'test(dungeon_route)'

# Every planned pull spot (generated and overridden) is reachable on the real navmesh from the
# entrance. Needs data/; point OMANGOS_DATA_DIR at it from a worktree.
OMANGOS_DATA_DIR=/path/to/data cargo nextest run -p route-gen --run-ignored only
```

Give the dungeon module a test that pins its bosses in clearing order (the Deadmines' is
`the_bosses_are_cleared_in_encounter_order`) and one per event step, as `deadmines.rs` does.

Then the live check: a bot-led group run through the dungeon, covered by the lead-loop guide.

## Reviewing and fixing a route in the viewer

`tools/nav-viewer --route` opens a route on its dungeon's navmesh and collision geometry and edits
the route's **edits file** (`routes/<dungeon>.edits.toml`), never the generated route or the Rust
overrides:

```sh
cargo run -p nav-viewer --release -- \
    --route crates/playerbot/src/dungeon_route/routes/deadmines.toml \
    --nav-dir data/nav --dbc-dir data/dbc
```

The map comes from the route's `map_id` through `Map.dbc` (or pass the nav folder name, e.g.
`DeadminesInstance`, as the first argument). `--edits <file>` picks another edits file; the default
is the route's sibling `<name>.edits.toml`.

**What it draws.** Each pack is a ring with a dot per member, labelled `#<id> [<plan position>]`,
coloured by what the plan does with it: green cleared, cyan off the path but kept, grey off the
path and walked past, dark red skipped by the Rust overrides, orange skipped by an edit. The route
file has no spawn positions, so the member dots ring the pack centre rather than sit on the spawns.
Boss packs get a gold ring and `B<n> <name>` (boss order). The walked `path` is the blue line (a
thin line joining the planned pull spots when the file has no `path`). A pull spot is an orange
dot with a line to its pack, magenta when an override or edit moved it. The Rust overrides show as
labels on their pack (`await door …`, `use object …`, `wait 15.0 s`, `skip (Rust)`); they are
read-only here. The side panel has the legend, a pack list and the selected pack's details.

**Seeing indoors.** Backface culling (`C`, on by default for an instance) hides a ceiling seen from
above; the height clip (`H`, the slider, `PgUp` / `PgDn` to step it 2 yd, Shift for 10) hides
everything above a Z. Both apply to the navmesh and the collision geometry (WMO walls, floors,
ceilings and doodads), the clip to the overlay too, and a click never lands on anything they hide.

**Editing.**

- Select a pack: click it, pick it in the pack list, or `]` / `[` for the next / previous (the
  camera jumps to it).
- `K` toggles it between cleared and skipped (an edit `keep = true` / `false`). A pack the Rust
  overrides skip cannot be brought back from here: change the override.
- Move its pull spot: `P`, then click the walkable surface; or right-drag it across the surface.
  `R` removes the pull-spot edit.
- `Ctrl+S` (or **save**) writes the edits file. Every change re-runs `plan` with the Rust
  overrides and the edits, so the colours and plan positions update at once.

Edits are keyed by a member's `creature.guid`, not by pack id, so they survive a regenerate that
renumbers the packs. An edit whose spawn is in no pack any more is reported as stale when the file
opens and dropped on the next save. Commit the edits file with the route; the server compiles it in
beside it.

`--headless` runs the same overlay without a window: it prints how many packs, bosses, path points
and labels it drew and how much collision geometry the view filters leave, and fails if nothing
draws.
