//! The per-tick **decision trace** (design D32, "see why").
//!
//! While a bot is traced (an inspection subscriber asked for `BT_TRACE`), every behaviour-tree node
//! the tick visits — composites, gates, conditions and leaves — is recorded in visit order with its
//! depth, its result and, when the node said why, a short reason ([`TickContext::why`]). After the
//! tick [`DecisionTrace::finish`] marks the **winning path**: the nodes that returned `Success` or
//! `Running` under ancestors that did too. The inspector renders it as a collapsible tree.
//!
//! Untraced, nothing here runs: [`TickContext::decisions`] is `None`, the behaviour-tree interpreter
//! takes its one `is_none()` branch per node and goes straight to the node's logic, and a leaf's
//! `ctx.why(format_args!(..))` never formats its arguments. Without the `bot-debug` feature (the
//! production default) this module, the traced wrapper and the field do not exist at all:
//! `BtNode::tick` is the node's logic and `ctx.why` is an empty function.
//!
//! [`TickContext::why`]: crate::engine::context::TickContext::why
//! [`TickContext::decisions`]: crate::engine::context::TickContext::decisions

use crate::engine::bt_nodes::BtResult;

/// The most nodes one tick records. A tree visit is normally tens to a couple of hundred nodes;
/// past this the trace is cut (and flagged) rather than growing without bound.
pub const MAX_DECISION_NODES: usize = 1_024;

/// One visited behaviour-tree node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionNode {
    /// Nesting depth below the tree root (the root is `0`).
    pub depth: u16,
    /// The node's label (variant or leaf name, with its key parameter).
    pub label: String,
    /// What the node returned. `None` only while it is still running inside the tick.
    pub result: Option<BtResult>,
    /// Why the node decided what it did, when it said so (`ctx.why(..)`); the last statement wins.
    pub reason: Option<String>,
    /// Whether the node is on the winning path (filled by [`DecisionTrace::finish`]).
    pub on_path: bool,
    /// Whether the node is a registered behaviour (`Bt::Named`, design D31) rather than a plain
    /// node; its label is then the behaviour's name.
    pub behaviour: bool,
}

/// The decision trace of one tick (see the module docs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionTrace {
    /// The visited nodes in pre-order.
    nodes: Vec<DecisionNode>,
    /// Indices of the nodes currently open (entered, not yet returned), innermost last.
    open: Vec<usize>,
    /// More than [`MAX_DECISION_NODES`] were visited; the rest were not recorded.
    truncated: bool,
}

impl DecisionTrace {
    /// An empty trace sized for a typical tick.
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: Vec::with_capacity(128),
            open: Vec::with_capacity(32),
            truncated: false,
        }
    }

    /// Enter a node labelled `label()`. Returns its index, or `None` when the trace is full — the
    /// matching [`exit`](Self::exit) then does nothing.
    pub fn enter(&mut self, label: impl FnOnce() -> String) -> Option<usize> {
        if self.nodes.len() >= MAX_DECISION_NODES {
            self.truncated = true;
            return None;
        }
        let depth = u16::try_from(self.open.len()).unwrap_or(u16::MAX);
        let index = self.nodes.len();
        self.nodes.push(DecisionNode {
            depth,
            label: label(),
            result: None,
            reason: None,
            on_path: false,
            behaviour: false,
        });
        self.open.push(index);
        Some(index)
    }

    /// Flag the node `entered` (from [`enter`](Self::enter)) as a registered behaviour.
    pub fn mark_behaviour(&mut self, entered: Option<usize>) {
        if let Some(node) = entered.and_then(|index| self.nodes.get_mut(index)) {
            node.behaviour = true;
        }
    }

    /// Leave the node `entered` returned by [`enter`](Self::enter), recording its `result`.
    pub fn exit(&mut self, entered: Option<usize>, result: BtResult) {
        let Some(index) = entered else {
            return;
        };
        if let Some(node) = self.nodes.get_mut(index) {
            node.result = Some(result);
        }
        if let Some(at) = self.open.iter().rposition(|&i| i == index) {
            self.open.truncate(at);
        }
    }

    /// Attach `reason` to the innermost open node (the node now deciding). Last statement wins.
    pub fn note(&mut self, reason: String) {
        if let Some(&index) = self.open.last()
            && let Some(node) = self.nodes.get_mut(index)
        {
            node.reason = Some(reason);
        }
    }

    /// Attach `reason` to the innermost open node only if it has stated none yet — the fallback
    /// for a diagnostic `ctx.monitor` line, which an explicit [`note`](Self::note) overrides.
    pub fn note_default(&mut self, reason: &str) {
        if let Some(&index) = self.open.last()
            && let Some(node) = self.nodes.get_mut(index)
            && node.reason.is_none()
        {
            node.reason = Some(reason.to_string());
        }
    }

    /// Close the tick: mark the winning path. A node is on it when it returned `Success` or
    /// `Running` and so did every ancestor up to its tree root.
    pub fn finish(&mut self) {
        // `path_ok[d]` = the most recent node at depth `d` is on the path.
        let mut path_ok: Vec<bool> = Vec::with_capacity(32);
        for node in &mut self.nodes {
            let depth = usize::from(node.depth);
            let parent_ok = depth == 0 || path_ok.get(depth - 1).copied().unwrap_or(false);
            let ok = matches!(node.result, Some(BtResult::Success | BtResult::Running));
            node.on_path = parent_ok && ok;
            path_ok.truncate(depth);
            path_ok.push(node.on_path);
        }
    }

    /// The recorded nodes, in visit order.
    #[must_use]
    pub fn nodes(&self) -> &[DecisionNode] {
        &self.nodes
    }

    /// Whether nodes were dropped for exceeding [`MAX_DECISION_NODES`].
    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    /// The leaf that decided the tick: the LAST winning-path node (in visit order — the deepest,
    /// right-most one: a sequence's action after its gates, a selector's winning child) under the
    /// FIRST tree root with a winning descendant, or `None`. A root alone (the engagement-policy
    /// root) is not a winner.
    #[must_use]
    pub fn winner(&self) -> Option<&DecisionNode> {
        let mut best: Option<&DecisionNode> = None;
        for node in &self.nodes {
            if node.depth == 0 {
                if best.is_some() {
                    break;
                }
                continue;
            }
            if node.on_path {
                best = Some(node);
            }
        }
        best
    }

    /// The behaviour that decided the tick: the innermost behaviour on the winning path under the
    /// FIRST tree root with a winning descendant — the behaviour [`winner`](Self::winner) belongs
    /// to — or `None` (no winner, or a winner outside any registered behaviour).
    #[must_use]
    pub fn winning_behaviour(&self) -> Option<&DecisionNode> {
        let mut best: Option<&DecisionNode> = None;
        let mut won = false;
        for node in &self.nodes {
            if node.depth == 0 {
                if won {
                    break;
                }
                best = None;
                continue;
            }
            if node.on_path {
                won = true;
                if node.behaviour {
                    best = Some(node);
                }
            }
        }
        best
    }

    /// The first node below a tree root that FAILED with a stated reason — the gate that turned the
    /// tick away from something — or `None`. (Roots are skipped: the engagement-policy root states
    /// its reason whether or not the bot has a focus.)
    #[must_use]
    pub fn first_refusal(&self) -> Option<&DecisionNode> {
        self.nodes.iter().find(|node| {
            node.depth > 0 && node.result == Some(BtResult::Failure) && node.reason.is_some()
        })
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::indexing_slicing,
        reason = "assertions index traces of a known length"
    )]
    use super::*;

    #[test]
    fn nesting_follows_enter_and_exit() {
        let mut t = DecisionTrace::new();
        let root = t.enter(|| "Sel".into());
        let a = t.enter(|| "A".into());
        t.note("no corpse in 15y".into());
        t.exit(a, BtResult::Failure);
        let b = t.enter(|| "B".into());
        t.exit(b, BtResult::Running);
        t.exit(root, BtResult::Running);
        t.finish();
        let nodes = t.nodes();
        assert_eq!(nodes.len(), 3);
        assert_eq!((nodes[1].depth, nodes[2].depth), (1, 1));
        assert_eq!(nodes[1].reason.as_deref(), Some("no corpse in 15y"));
        assert!(nodes[0].on_path && !nodes[1].on_path && nodes[2].on_path);
        assert_eq!(t.winner().map(|n| n.label.as_str()), Some("B"));
        assert_eq!(t.first_refusal().map(|n| n.label.as_str()), Some("A"));
    }

    #[test]
    fn a_success_under_a_failed_parent_is_not_on_the_path() {
        let mut t = DecisionTrace::new();
        let seq = t.enter(|| "Seq".into());
        let gate = t.enter(|| "Gate".into());
        t.exit(gate, BtResult::Success);
        let act = t.enter(|| "Act".into());
        t.exit(act, BtResult::Failure);
        t.exit(seq, BtResult::Failure);
        t.finish();
        assert!(t.nodes().iter().all(|n| !n.on_path));
        assert!(t.winner().is_none());
    }

    #[test]
    fn an_explicit_reason_beats_a_monitor_line_either_way_round() {
        let mut t = DecisionTrace::new();
        let a = t.enter(|| "A".into());
        t.note_default("PULL: approaching");
        t.note("refused cast".into());
        t.exit(a, BtResult::Running);
        let b = t.enter(|| "B".into());
        t.note("explicit".into());
        t.note_default("monitor line");
        t.exit(b, BtResult::Failure);
        assert_eq!(t.nodes()[0].reason.as_deref(), Some("refused cast"));
        assert_eq!(t.nodes()[1].reason.as_deref(), Some("explicit"));
    }

    #[test]
    fn the_winning_behaviour_is_the_innermost_behaviour_on_the_path() {
        let mut t = DecisionTrace::new();
        let root = t.enter(|| "World tree".into());
        let rest = t.enter(|| "rest".into());
        t.mark_behaviour(rest);
        let leaf = t.enter(|| "Consumables".into());
        t.exit(leaf, BtResult::Failure);
        t.exit(rest, BtResult::Failure);
        let modes = t.enter(|| "modes".into());
        t.mark_behaviour(modes);
        let sel = t.enter(|| "Sel[2]".into());
        let follow = t.enter(|| "follow_mode".into());
        t.mark_behaviour(follow);
        let act = t.enter(|| "Follow".into());
        t.exit(act, BtResult::Success);
        t.exit(follow, BtResult::Success);
        t.exit(sel, BtResult::Success);
        t.exit(modes, BtResult::Success);
        t.exit(root, BtResult::Success);
        t.finish();
        assert_eq!(t.winner().map(|n| n.label.as_str()), Some("Follow"));
        assert_eq!(
            t.winning_behaviour().map(|n| n.label.as_str()),
            Some("follow_mode")
        );
    }

    #[test]
    fn no_winner_means_no_winning_behaviour() {
        let mut t = DecisionTrace::new();
        let root = t.enter(|| "World tree".into());
        let rest = t.enter(|| "rest".into());
        t.mark_behaviour(rest);
        t.exit(rest, BtResult::Failure);
        t.exit(root, BtResult::Failure);
        t.finish();
        assert!(t.winning_behaviour().is_none());
    }

    #[test]
    fn the_trace_is_capped() {
        let mut t = DecisionTrace::new();
        for _ in 0..MAX_DECISION_NODES + 5 {
            let i = t.enter(|| "N".into());
            t.exit(i, BtResult::Failure);
        }
        assert_eq!(t.nodes().len(), MAX_DECISION_NODES);
        assert!(t.truncated());
    }
}
