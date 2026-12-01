//! Behaviour declarations — the vocabulary the bot trees are assembled from (design D31,
//! `docs/design/bot-behaviour-modules.md`).
//!
//! A **behaviour** is one branch of a bot tree, declared once in its own module under
//! [`crate::behaviours`]: its `name`, the trees it runs in with a priority in each
//! ([`Placement`]), and how to build its [`Node`] — the gates that must pass, an optional throttle,
//! an optional movement class, and the leaf or subtree it runs. [`crate::behaviours::assemble`]
//! turns every behaviour placed in a [`Tree`] into that tree, highest priority first.
//!
//! The declaration exists only while trees are built; ticking is the plain [`Bt`] interpreter.

use crate::bot::state::{PlayerClass, PlayerSpec};
use crate::classes;
use crate::engine::bt::Bt;
use crate::engine::macro_fsm::ActiveFsm;
use crate::engine::throttles::ThrottleKey;
use crate::noncombat::GroupBuff;
use playerbot_world::{MoveClass, World};

/// A tree behaviours are placed in. The four roots are a bot's [`BotTrees`]; the others are nested
/// trees, each mounted by one behaviour of its parent (see [`Kit::tree`]).
///
/// [`BotTrees`]: crate::bot::state::BotTrees
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tree {
    /// Root of the World FSM (out of combat): taxi, rez, buffs, rest, then the mode dispatch.
    World,
    /// Per-mode dispatch, mounted by the World tree's `modes`: one behaviour per `BehaviorMode`.
    Modes,
    /// The follow mode's branches, mounted by `follow_mode`.
    FollowMode,
    /// A free (not human-grouped) bot's self-directed time, mounted by `free_time`.
    FreeTime,
    /// Root of the Combat FSM: passive, duels, then the fight.
    Combat,
    /// The fight's reactions (flee, interrupt, dispel, …) ahead of the combat pipeline, mounted by
    /// `fight`.
    CombatReactions,
    /// The combat pipeline, run in order: target, hold, pet, position, rotate. Mounted by
    /// `combat_pipeline`.
    CombatPipeline,
    /// One positioning system per bot type, mounted by `position`.
    CombatPositioning,
    /// The threat holds, upkeep and the class rotation, mounted by `rotate`.
    CombatRotation,
    /// Root of the Dead FSM, run in order: record the death, then recover from it.
    Dead,
    /// The ways back from death, mounted by `recover_from_death`.
    DeathRecovery,
    /// Low-priority upkeep, ticked after the primary tree in every FSM but Dead.
    Maintenance,
}

/// How a tree composes its behaviours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compose {
    /// The first behaviour that does not fail wins the tick (a `Sel`).
    Select,
    /// Every behaviour runs in order until one does not succeed (a `Seq`).
    Sequence,
}

impl Tree {
    /// Every tree, roots first.
    pub const ALL: [Self; 12] = [
        Self::World,
        Self::Combat,
        Self::Dead,
        Self::Maintenance,
        Self::Modes,
        Self::FollowMode,
        Self::FreeTime,
        Self::CombatReactions,
        Self::CombatPipeline,
        Self::CombatPositioning,
        Self::CombatRotation,
        Self::DeathRecovery,
    ];

    /// The tree's compositor.
    #[must_use]
    pub const fn compose(self) -> Compose {
        match self {
            Self::CombatPipeline | Self::Dead => Compose::Sequence,
            Self::World
            | Self::Modes
            | Self::FollowMode
            | Self::FreeTime
            | Self::Combat
            | Self::CombatReactions
            | Self::CombatPositioning
            | Self::CombatRotation
            | Self::DeathRecovery
            | Self::Maintenance => Compose::Select,
        }
    }
}

/// Where a behaviour runs: `(tree, priority)`. Higher priority runs first; priorities are unique
/// within a tree. A tuple (not a struct with a `const fn` constructor) so a declaration's
/// `&[(Tree::World, 700)]` is promoted to `'static`.
pub type Placement = (Tree, u16);

/// One behaviour: see the module docs.
pub struct Behaviour<W: World + 'static> {
    /// `snake_case`, unique across the registry: the behaviour's decision-trace label (D32).
    pub name: &'static str,
    /// The trees it runs in, with its priority in each: `&[(Tree::World, 700)]`.
    pub placements: &'static [Placement],
    /// Build its node. Called once per placement whenever a bot's trees are (re)built.
    pub build: fn(&Kit) -> Node<W>,
}

impl<W: World + 'static> Behaviour<W> {
    /// The behaviour's priority in `tree`, or `None` when it is not placed there.
    #[must_use]
    pub fn priority_in(&self, tree: Tree) -> Option<u16> {
        self.placements
            .iter()
            .find(|&&(placed, _)| placed == tree)
            .map(|&(_, priority)| priority)
    }
}

/// A behaviour's shape: gates, then an optional movement class, then an optional throttle, around
/// the leaf or subtree it runs. Becomes `Seq[gates…, MoveClass(class, Throttle(ms, body))]`, each
/// layer present only when declared.
pub struct Node<W: World + 'static> {
    body: Bt<W>,
    gates: Vec<Bt<W>>,
    throttle: Option<(u64, ThrottleKey)>,
    move_class: Option<MoveClass>,
}

impl<W: World + 'static> Node<W> {
    /// A node that runs `body` — a leaf (one `Bt` action) or a subtree.
    #[must_use]
    pub const fn new(body: Bt<W>) -> Self {
        Self {
            body,
            gates: Vec::new(),
            throttle: None,
            move_class: None,
        }
    }

    /// Run only when `gate` succeeds. Several gates must all pass, in declaration order.
    #[must_use]
    pub fn when(mut self, gate: Bt<W>) -> Self {
        self.gates.push(gate);
        self
    }

    /// Run at most once per `interval_ms` (running-transparent, see `engine/throttles.rs`). The
    /// throttle's per-bot state is keyed by this call's source line, so each declaration has its own.
    #[track_caller]
    #[must_use]
    pub fn every(mut self, interval_ms: u64) -> Self {
        let loc = std::panic::Location::caller();
        self.throttle = Some((
            interval_ms,
            ThrottleKey {
                file: loc.file(),
                line: loc.line(),
            },
        ));
        self
    }

    /// Stamp every movement the body issues as `class` for the per-tick movement arbiter.
    #[must_use]
    pub const fn moves_as(mut self, class: MoveClass) -> Self {
        self.move_class = Some(class);
        self
    }

    /// The node as a tree: see the type docs.
    #[must_use]
    pub fn into_bt(self) -> Bt<W> {
        let mut node = self.body;
        if let Some((interval_ms, key)) = self.throttle {
            node = Bt::Throttle {
                key,
                interval_ms,
                child: Box::new(node),
            };
        }
        if let Some(class) = self.move_class {
            node = Bt::move_class(class, node);
        }
        if self.gates.is_empty() {
            node
        } else {
            let mut seq = self.gates;
            seq.push(node);
            Bt::Seq(seq)
        }
    }
}

/// The per-bot input to building behaviours: the class and spec, and what follows from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kit {
    class: PlayerClass,
    spec: PlayerSpec,
}

impl Kit {
    /// The kit of a `class` bot playing `spec`.
    #[must_use]
    pub const fn new(class: PlayerClass, spec: PlayerSpec) -> Self {
        Self { class, spec }
    }

    /// The bot's class.
    #[must_use]
    pub const fn class(&self) -> PlayerClass {
        self.class
    }

    /// The bot's spec.
    #[must_use]
    pub const fn spec(&self) -> PlayerSpec {
        self.spec
    }

    /// A fresh copy of the class's combat rotation for this spec.
    ///
    /// Each class module's `build_tree(fsm, spec)` receives the `ActiveFsm` directly and dispatches
    /// to the appropriate spec tree — the `fn(state) -> Bt<W>` pattern from the architecture plan.
    /// Both the combat tree and the world tree's out-of-combat healing mount the Combat rotation.
    #[must_use]
    pub fn rotation<W: World + 'static>(&self) -> Bt<W> {
        use PlayerClass::{
            DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
        };
        let (fsm, spec) = (ActiveFsm::Combat, self.spec);
        match self.class {
            Warrior => classes::warrior::build_tree(fsm, spec),
            Paladin => classes::paladin::build_tree(fsm, spec),
            Priest => classes::priest::build_tree(fsm, spec),
            Druid => classes::druid::build_tree(fsm, spec),
            Hunter => classes::hunter::build_tree(fsm, spec),
            Mage => classes::mage::build_tree(fsm, spec),
            Rogue => classes::rogue::build_tree(fsm, spec),
            Shaman => classes::shaman::build_tree(fsm, spec),
            Warlock => classes::warlock::build_tree(fsm, spec),
            DeathKnight => classes::deathknight::build_tree(fsm, spec),
        }
    }

    /// The persistent group buffs this class/spec keeps up.
    #[must_use]
    pub fn buffs(&self) -> &'static [GroupBuff] {
        use PlayerClass::{
            DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
        };
        let spec = self.spec;
        match self.class {
            Warrior => classes::warrior::buffs(spec),
            Paladin => classes::paladin::buffs(spec),
            Priest => classes::priest::buffs(spec),
            Druid => classes::druid::buffs(spec),
            Hunter => classes::hunter::buffs(spec),
            Mage => classes::mage::buffs(spec),
            Rogue => classes::rogue::buffs(spec),
            Shaman => classes::shaman::buffs(spec),
            Warlock => classes::warlock::buffs(spec),
            DeathKnight => classes::deathknight::buffs(spec),
        }
    }

    /// Assemble a nested `tree` — for a behaviour whose body is a whole sub-tree.
    #[must_use]
    pub fn tree<W: World + 'static>(&self, tree: Tree) -> Bt<W> {
        crate::behaviours::assemble(self, tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockWorld;

    fn shape(bt: &Bt<MockWorld>) -> String {
        format!("{bt:?}")
    }

    #[test]
    fn a_bare_node_is_its_body() {
        let node: Node<MockWorld> = Node::new(Bt::Consumables);
        assert_eq!(shape(&node.into_bt()), "Consumables");
    }

    #[test]
    fn gates_wrap_the_movement_class_which_wraps_the_throttle() {
        let node: Node<MockWorld> = Node::new(Bt::LootNearest)
            .when(Bt::InCombat)
            .when(Bt::IsAlive)
            .every(2_000)
            .moves_as(MoveClass::Loot);
        let Bt::Seq(children) = node.into_bt() else {
            panic!("gated node is a sequence");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(children.first(), Some(Bt::InCombat)));
        assert!(matches!(children.get(1), Some(Bt::IsAlive)));
        let Some(Bt::MoveClass(MoveClass::Loot, inner)) = children.get(2) else {
            panic!("the movement class wraps the throttled body");
        };
        assert!(matches!(
            **inner,
            Bt::Throttle {
                interval_ms: 2_000,
                ..
            }
        ));
    }

    #[test]
    fn each_every_call_site_is_its_own_throttle() {
        let key = |node: Node<MockWorld>| match node.into_bt() {
            Bt::Throttle { key, .. } => key,
            _ => panic!("throttled"),
        };
        let a = key(Node::new(Bt::Noop).every(1_000));
        let b = key(Node::new(Bt::Noop).every(1_000));
        assert_ne!(a, b);
    }
}
