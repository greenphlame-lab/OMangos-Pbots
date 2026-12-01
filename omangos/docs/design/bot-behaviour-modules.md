# Bot behaviour modules (design D31)

**Status:** implemented as a pure refactor (Phase 2 of the bots-for-humans program): every tree is
assembled from the registry and renders byte-identically to the hand-built trees (§6). Decisions: D31 and D32
in [`bot-role-and-raid-coordination.md`](./bot-role-and-raid-coordination.md) §16; deletions under
D25 are listed separately in [`bot-autonomy-deletion-list.md`](./bot-autonomy-deletion-list.md) and
were carried out after the owner's approval, each re-blessing the goldens deliberately (the §6
capabilities on that list were wired as new behaviour modules).

**The goal:** an engineer can **find, read and add** a bot behaviour **in one place**.

---

## 1. The problem

A bot's brain is four behaviour trees (`BotTrees`: world, combat, dead, maintenance) plus the
encounter overlay. Before this change their shape lived in three places at once:

- `crates/playerbot/src/bot/init.rs` (~1 500 lines) held the trees as ~700 lines of nested
  `Sel!`/`Seq!` literals: `build_world_tree`, `build_combat_tree`, `combat_wrapper`,
  `mode_dispatch`, `maintenance_subtree`. A behaviour's priority was **its position in a vec
  literal**, three levels deep. To find "why does a bot stop eating to follow?" you had to read the
  whole world tree.
- Subtree builders were scattered over `world/*.rs` (14 files), `strategies/*.rs` (18 files, most
  of them no longer called) and `combat/reactive.rs`.
- Leaves (`Bt` variants) and their interpreter lived in `crates/playerbot/src/engine/bt.rs`
  (10 723 lines: ~4 400 of enum + interpreter + helpers, ~6 300 of tests).

Adding a behaviour meant editing init.rs at the right nesting depth, maybe a `world/` builder, maybe
a new `Bt` variant + its interpreter arm in bt.rs, and hoping the position in the literal was the
priority you wanted.

## 2. The declaration

One Rust module per behaviour, under `crates/playerbot/src/behaviours/`. Each module exports one
function returning a `Behaviour`:

```rust
pub struct Behaviour<W: World + 'static> {
    /// snake_case, unique across the registry. It is the behaviour's label in the decision trace
    /// (D32) and the name an engineer greps for.
    pub name: &'static str,
    /// Which trees it runs in, and where: a (tree, priority) pair per tree. Higher priority runs
    /// first; priorities are unique within a tree (a test enforces it).
    pub placements: &'static [Placement],
    /// Build the node: gates + optional throttle + optional movement class + the leaf or subtree.
    /// Called once per placement when a bot's trees are (re)built, never per tick.
    pub build: fn(&Kit) -> Node<W>,
}

/// `(tree, priority)` — a tuple so `&[(Tree::World, 700)]` is promoted to `'static`.
pub type Placement = (Tree, u16);
```

`Node` is the behaviour's shape — the four things every branch of the old trees was made of:

| `Node` method | Meaning | Becomes |
|---|---|---|
| `Node::new(body)` | the **leaf** (one `Bt` action) or **subtree** (a composed `Bt`) | `body` |
| `.when(gate)` | a **gate / condition**; call it several times to AND them, in order | `Seq[gate…, body]` |
| `.every(ms)` | an optional **throttle**: run at most once per `ms` (running-transparent, see `engine/throttles.rs`) | `Throttle{ms, body}` |
| `.moves_as(class)` | the **movement class** the arbiter stamps on every move the body issues (`MoveClass`) | `MoveClass(class, body)` |

Assembly wraps the body inside-out: **throttle, then movement class, then gates** —
`Seq[gates…, MoveClass(class, Throttle(ms, body))]`, with each layer present only when declared (no
gate ⇒ no `Seq`). That is exactly the shape every hand-written branch already had, which is what
lets the refactor be proved identical (§6).

`Kit` is the per-bot input to building: the bot's class and spec, and from them its class rotation
(`kit.rotation()`), its persistent group buffs (`kit.buffs()`), and **nested trees**
(`kit.tree(Tree::…)`) — a behaviour whose body is a whole sub-tree (the follow mode, the combat
pipeline) mounts that tree by name instead of building it inline.

**Throttle keys.** A throttle's per-bot state is keyed by a source location
(`ThrottleKey { file, line }`). `Node::every` is `#[track_caller]`, so the key is the line of the
`.every(…)` call in the behaviour's own module — one independent throttle per declaration, as
before, and a behaviour placed in two trees shares one throttle between them (it is one behaviour).

Authoring stays plain Rust: no macros, no traits to implement, no registration side effects. The
node vocabulary is still the `Bt` enum (§15 D7: compiled and type-checked). Nothing is evaluated
differently at tick time: the registry exists only while trees are built.

## 3. Trees, the registry and assembly

`crates/playerbot/src/behaviours.rs` is **the registry**: the module list plus one function that
returns every declaration. Adding a behaviour = one new file + one line there.

```rust
pub(crate) mod world {
    pub(crate) mod rest;
    // …
}

pub(crate) fn registry<W: World + 'static>() -> Vec<Behaviour<W>> {
    vec![
        world::on_taxi::behaviour(),
        world::rest::behaviour(),
        // …
    ]
}
```

Tests on the registry: names are unique `snake_case`, every behaviour is placed somewhere and at
most once per tree, priorities are unique within each tree, every tree has behaviours.

`engine::behaviour::assemble(kit, tree)` builds one tree: take every behaviour placed in `tree`,
sort by priority (high first), build each node, compose them with the tree's compositor. The
compositor is a property of the tree:

| `Tree` | Compositor | Mounted by | Was |
|---|---|---|---|
| `World` | select | `BotTrees::world` (World FSM) | `build_world_tree` |
| `Modes` | select | behaviour `modes` (World) | `mode_dispatch` — per-mode dispatch, one behaviour per `BehaviorMode`, each gated `ModeIs(mode)` |
| `FollowMode` | select | behaviour `follow_mode` (Modes) | the `ModeIs(Follow)` branch |
| `FreeTime` | select | behaviour `free_time` (FollowMode) | the `ServesHumanGroup.not()` self-directed branch |
| `Combat` | select | `BotTrees::combat` (Combat FSM) | `build_combat_tree` |
| `CombatReactions` | select | behaviour `fight` (Combat) | `combat_wrapper` part A |
| `CombatPipeline` | **sequence** | behaviour `combat_pipeline` (CombatReactions) | `combat_wrapper` part B: target → hold → pet → position → rotate |
| `CombatPositioning` | select | behaviour `position` (CombatPipeline) | the behind / close / ranged / face selector |
| `CombatRotation` | select | behaviour `rotate` (CombatPipeline) | the threat holds + curse + class rotation |
| `Dead` | **sequence** | `BotTrees::dead` (Dead FSM) | `death_subtree` (record the death, then recover) |
| `DeathRecovery` | select | behaviour `recover_from_death` (Dead) | `death_subtree`'s selector |
| `Maintenance` | select | `BotTrees::maintenance` (every FSM but Dead, after the primary tree) | `maintenance_subtree` |

The **encounter overlay** is not assembled from the registry in this phase: it is the running
encounter's own `phase_bt()` (`encounters/`), ticked after the primary tree as
`MoveClass::Coordinator`. Phase 7 (D30, declarative encounters) replaces it with a phase struct run
by the coordinator; when a phase needs generic behaviours it will mount registry trees through the
same `assemble`. The class rotations (`classes/<class>/<spec>.rs`) are also unchanged: the registry
mounts them as the `class_rotation` body (`kit.rotation()`).

Per-mode dispatch is ordinary placement: `follow_mode`, `stay_mode`, `grind_mode`, `quest_mode`,
`guard_mode`, `rpg_mode`, `bg_mode` are behaviours in `Tree::Modes`, each gated on its
`BehaviorMode`. Two behaviours may share a body builder (the RPG subtree runs as the free-time
`rpg` and as `rpg_mode`); the builder lives in the module of the behaviour that owns it.

## 4. Decision-trace labels (D32)

Every assembled behaviour is wrapped in `Bt::Named(name, node)`: a transparent node (it ticks its
child and returns its result; the legacy monitor path skips it like `MoveClass`). In a traced tick
(`bot-debug`) it is recorded as its own decision-trace entry labelled with the behaviour's
snake_case `name`, so the inspector timeline reads

```
World tree
  rest                       Running
    Consumables              Running  "eating: 54% hp"
```

instead of `Sel[7] > Consumables`. Variant labels stay PascalCase, so behaviour entries are told
apart at a glance. `DecisionTrace::winning_behaviour()` names the innermost behaviour on the winning
path — the "why" line's subject. Untraced and in production builds the node costs one match arm per
behaviour visited.

## 5. Worked examples

### Rest (eat/drink between fights)

```rust
// crates/playerbot/src/behaviours/world/rest.rs
//! Eat and drink to recover between fights. Self-fails when already topped up.
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rest",
        placements: &[(Tree::World, 700)],
        build: |_| Node::new(Bt::Consumables),
    }
}
```

The leaf `Bt::Consumables` is `tick_consumables` in `engine/bt/self_sustain.rs`.

### Follow when the master leaves free-move range

```rust
// crates/playerbot/src/behaviours/world/follow_out_of_free_move_range.rs
//! A master who walked off outranks the meal: get up and follow. upstream: `FollowMasterStrategy`'s
//! "out of free move range" → `follow` at ACTION_HIGH, above food/drink (3.0).
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "follow_out_of_free_move_range",
        placements: &[(Tree::World, 750)], // above `rest` (700)
        build: |_| Node::new(Bt::Follow).when(Bt::OutOfFreeMoveRange),
    }
}
```

The priority numbers are the whole ordering story: 750 > 700 is "a bot stops eating to follow".

### Loot a nearby corpse

```rust
// crates/playerbot/src/behaviours/maintenance/loot_corpses.rs
//! Approach and loot nearby corpses when auto-loot is on and the bot is not fighting.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "loot_corpses",
        placements: &[(Tree::Maintenance, 110)],
        build: |_| {
            Node::new(Bt::LootNearest)
                .when(Bt::InCombatFsm.not())
                .when(Bt::SettingEnabled(Setting::AutoLoot))
                .every(2_000)
        },
    }
}
```

### Adding a new behaviour with its own logic

A new behaviour does not need a new `Bt` variant: its leaf is a plain function in the same module,
wrapped in the existing `Bt::Custom(BehaviorLeaf { label, handler, display_text })` — declaration,
gate and logic in one file, one line in the registry.

```rust
fn tick_wave_at_human<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult { … }

pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "wave_at_passing_human",
        placements: &[(Tree::Maintenance, 105)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "wave_at_passing_human",
                handler: tick_wave_at_human,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .every(20_000)
        },
    }
}
```

## 6. Proving the refactor changed nothing

`crates/playerbot/src/bot/tree_snapshot_tests.rs` renders each bot's four trees to a canonical
text — one node per line, indented, every leaf with its parameters (`derive_where(Debug)` on `Bt`
under `cfg(test)`), throttle keys renamed to `T0, T1, …` in order of first appearance across the
bot's four trees (so moving code between files does not change the text, but splitting or merging
throttle state does), `Named` wrappers elided. The goldens under
`crates/playerbot/tests/golden/bot_trees/` were generated from the hand-written trees **before**
the migration (commit "test(playerbot): golden snapshots of the assembled bot trees") and are never
regenerated by it: every later commit must render byte-identically (`git log` shows the golden files
touched only by that first commit). Full renders are checked in for a tank, a healer and a melee DPS
(all four trees each); every one of the 30 class/spec pairs is pinned by a 64-bit FNV-1a digest of
its full render. Mutation-checked: swapping two maintenance priorities fails both tests at the first
moved line.

## 7. File layout

**Before** (lines): `engine/bt.rs` 10 723 · `bot/init.rs` 1 501 (≈ 700 of tree literals) ·
`world/*.rs` 14 builder files · `strategies/*.rs` 18 files · `combat/reactive.rs` 298.

**After:**

```
crates/playerbot/src/
  engine/behaviour.rs           330  Behaviour, Placement, Tree, Compose, Node, Kit
  behaviours.rs                 399  the registry: module list, registry(), assemble() + tests
  behaviours/                   111 modules, one per behaviour (2 929 lines incl. moved builders)
    world/ modes/ follow_mode/ free_time/
    combat/ combat_reactions/ combat_pipeline/ combat_positioning/ combat_rotation/
    dead/ death_recovery/ maintenance/ common/
  bot/init.rs                   763  kits, specs, strategies; build_bot_trees = 4 × assemble()
  bot/tree_snapshot_tests.rs    221  the tree-equivalence goldens (§6)
  engine/bt.rs                1 534  module root: docs, leaf-module re-exports, Seq!/Sel!, the Bt enum
  engine/bt/values.rs           205  Resource, Op, WeaponType, ReputationRank, DispelSchool, Aura*, Setting
  engine/bt/build.rs            185  BehaviorLeaf, constructors (not/when/throttle/move_class/aura helpers)
  engine/bt/trace.rs            128  BtNode::tick + the bot-debug traced wrapper and labels
  engine/bt/interpreter.rs    1 704  tick_node: one arm per variant, plus the condition evaluators
  engine/bt/cast.rs             211  cast() and the shapeshift gate
  engine/bt/guards.rs           266  follow constants, flee, combat leash, free-move range
  engine/bt/spells.rs           121  shared spell ids, interrupt / rez tables
  engine/bt/chores.rs           146  grind diagnostics, elite gate, chore destinations
  engine/bt/tests.rs          6 343  the interpreter tests (moved whole)
  world/                        grind.rs (shared grind subtree + filters), pet.rs (summon), travel.rs (dead)
  (strategies/ and combat/reactive.rs — the builders nothing called — were deleted under D25 §5)
```

The single-use subtree builders from `world/`, `strategies/` and `combat/reactive.rs` moved into the
behaviour module that uses them; builders shared by several behaviours stay in one owner module
(`free_time::rpg::rpg_subtree`, `world::grind::grind_subtree`,
`combat_pipeline::acquire_target::targeting_subtree`) and are called from the others — one builder,
so the throttle state the two placements share stays shared. `strategies/` modules that nothing
calls were **not** deleted by this refactor — they went later, under the approved deletion list.

## 8. Not in this phase

- `engine/bt/tests.rs` moved whole (6 343 lines); splitting it by topic needs its interleaved
  helpers (`BtTestWorld`, the encounter mocks) lifted into a shared test module first.
- Leaf implementations stay where they are (`engine/bt/<topic>.rs`); a behaviour module names its
  leaf variant. Moving each leaf's `tick_*` into its behaviour module (so old behaviours are as
  self-contained as new `Custom` ones) is follow-up work, one behaviour at a time.
- The "why" line keeps its wording; it can start naming `winning_behaviour()` once the inspector
  shows behaviour entries (Phase 1 follow-up).
- Deleting unused autonomy (D25): done after approval, see the deletion list's outcome section.
