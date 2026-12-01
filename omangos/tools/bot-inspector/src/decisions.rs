//! The decision-trace view (design D32): the flat, pre-order node list a traced tick records,
//! rebuilt into a forest and rendered as a collapsible tree — the winning path highlighted and
//! open, failed gates with their reasons — plus the movement arbiter's decision log.
//!
//! The tree is rebuilt from whatever frame the timeline is showing, so it follows the scrubber.
//! Collapse state is keyed by each node's label path (not its index), so it survives scrubbing to a
//! neighbouring frame whose trace has the same shape.

use admin_proto::v1::{ArbiterEntry, BtTraceView, DecisionNode, DecisionResult};

/// Which nodes the tree shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TraceFilter {
    /// Every visited node.
    #[default]
    All,
    /// The winning path plus every node that stated a reason (the "why" without the noise).
    PathAndReasons,
}

/// One node of the rebuilt forest: its index in the flat list and its children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// Index into the trace's `decisions`.
    pub index: usize,
    /// Child nodes, in visit order.
    pub children: Vec<TreeNode>,
}

/// Rebuild the forest from the flat pre-order list (`depth` gives the nesting). A node whose depth
/// jumps more than one below its predecessor is attached to the deepest open ancestor.
#[must_use]
pub fn forest(nodes: &[DecisionNode]) -> Vec<TreeNode> {
    fn build(nodes: &[DecisionNode], at: &mut usize, depth: u32) -> Vec<TreeNode> {
        let mut out = Vec::new();
        while let Some(node) = nodes.get(*at) {
            if node.depth < depth {
                break;
            }
            let index = *at;
            *at += 1;
            let children = build(nodes, at, node.depth + 1);
            out.push(TreeNode { index, children });
        }
        out
    }
    let mut at = 0;
    build(nodes, &mut at, 0)
}

/// Whether `node` (or anything below it) passes `filter`.
#[must_use]
pub fn visible(tree: &TreeNode, nodes: &[DecisionNode], filter: TraceFilter) -> bool {
    match filter {
        TraceFilter::All => true,
        TraceFilter::PathAndReasons => {
            nodes
                .get(tree.index)
                .is_some_and(|n| n.on_path || !n.reason.is_empty())
                || tree.children.iter().any(|c| visible(c, nodes, filter))
        }
    }
}

/// A node's result as a short tag.
#[must_use]
pub fn result_tag(node: &DecisionNode) -> &'static str {
    match node.result() {
        DecisionResult::Success => "ok",
        DecisionResult::Failure => "fail",
        DecisionResult::Running => "run",
        DecisionResult::Unspecified => "?",
    }
}

/// Colours: the winning path green, a failure that said why amber, other failures dimmed.
fn node_text(node: &DecisionNode) -> egui::RichText {
    let mut text = format!("[{}] {}", result_tag(node), node.label);
    if !node.reason.is_empty() {
        text.push_str(" — ");
        text.push_str(&node.reason);
    }
    let rich = egui::RichText::new(text).monospace();
    if node.on_path {
        rich.color(egui::Color32::from_rgb(0x40, 0xC0, 0x60))
            .strong()
    } else if node.result() == DecisionResult::Failure && !node.reason.is_empty() {
        rich.color(egui::Color32::from_rgb(0xE0, 0xA0, 0x30))
    } else {
        rich.weak()
    }
}

/// Render the decision trace and the arbiter log of `trace` (the frame under the scrubber).
pub fn render(ui: &mut egui::Ui, trace: &BtTraceView, filter: &mut TraceFilter) {
    egui::CollapsingHeader::new(format!("Decision trace ({} nodes)", trace.decisions.len()))
        .default_open(true)
        .show(ui, |ui| {
            if trace.decisions.is_empty() {
                ui.weak("(no traced tick yet)");
                return;
            }
            ui.horizontal(|ui| {
                ui.selectable_value(filter, TraceFilter::All, "all nodes");
                ui.selectable_value(filter, TraceFilter::PathAndReasons, "path + reasons");
                if trace.decisions_truncated {
                    ui.weak("(truncated)");
                }
            });
            let roots = forest(&trace.decisions);
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .id_salt("decisions")
                .show(ui, |ui| {
                    for root in &roots {
                        render_node(ui, root, &trace.decisions, *filter, "");
                    }
                });
        });
    render_arbiter(ui, &trace.arbiter);
}

/// One node and its subtree. `parent_path` keys the collapse state.
fn render_node(
    ui: &mut egui::Ui,
    tree: &TreeNode,
    nodes: &[DecisionNode],
    filter: TraceFilter,
    parent_path: &str,
) {
    if !visible(tree, nodes, filter) {
        return;
    }
    let Some(node) = nodes.get(tree.index) else {
        return;
    };
    let path = format!("{parent_path}/{}", node.label);
    if tree.children.is_empty() {
        ui.horizontal(|ui| {
            // Line the leaf up with the collapsing headers' text.
            ui.add_space(ui.spacing().indent);
            ui.label(node_text(node));
        });
        return;
    }
    egui::CollapsingHeader::new(node_text(node))
        .id_salt(&path)
        .default_open(node.on_path)
        .show(ui, |ui| {
            for child in &tree.children {
                render_node(ui, child, nodes, filter, &path);
            }
        });
}

/// The movement arbiter's decision log: every request, the winner flagged.
fn render_arbiter(ui: &mut egui::Ui, log: &[ArbiterEntry]) {
    egui::CollapsingHeader::new(format!("Movement arbiter ({} requests)", log.len()))
        .default_open(true)
        .show(ui, |ui| {
            if log.is_empty() {
                ui.weak("(no movement requested this tick)");
                return;
            }
            egui::Grid::new("arbiter")
                .num_columns(4)
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("class");
                    ui.strong("goal");
                    ui.strong("from");
                    ui.strong("outcome");
                    ui.end_row();
                    for entry in log {
                        ui.monospace(&entry.class);
                        ui.monospace(&entry.goal);
                        ui.monospace(if entry.source.is_empty() {
                            "—"
                        } else {
                            &entry.source
                        });
                        let outcome = if entry.detail.is_empty() {
                            entry.outcome.clone()
                        } else {
                            format!("{} ({})", entry.outcome, entry.detail)
                        };
                        if entry.won {
                            ui.label(
                                egui::RichText::new(format!("▶ {outcome}"))
                                    .color(egui::Color32::from_rgb(0x40, 0xC0, 0x60))
                                    .strong(),
                            );
                        } else {
                            ui.label(egui::RichText::new(outcome).weak());
                        }
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    #![expect(clippy::indexing_slicing, reason = "assertions index a known fixture")]
    use super::*;

    fn node(depth: u32, label: &str, on_path: bool, reason: &str) -> DecisionNode {
        DecisionNode {
            depth,
            label: label.into(),
            result: if on_path {
                DecisionResult::Running as i32
            } else {
                DecisionResult::Failure as i32
            },
            reason: reason.into(),
            on_path,
        }
    }

    fn sample() -> Vec<DecisionNode> {
        vec![
            node(0, "World tree", true, ""),
            node(1, "Sel[2]", true, ""),
            node(2, "Loot", false, "no corpse in 15y"),
            node(2, "Seq[2]", false, ""),
            node(3, "IsTank", false, ""),
            node(2, "Follow", true, "formation slot"),
            node(0, "Maintenance tree", true, ""),
        ]
    }

    #[test]
    fn the_flat_list_rebuilds_into_a_forest() {
        let roots = forest(&sample());
        assert_eq!(roots.len(), 2);
        let sel = &roots[0].children[0];
        assert_eq!(sel.index, 1);
        let kids: Vec<usize> = sel.children.iter().map(|c| c.index).collect();
        assert_eq!(kids, vec![2, 3, 5]);
        assert_eq!(sel.children[1].children[0].index, 4);
        assert_eq!(roots[1].index, 6);
    }

    #[test]
    fn the_path_and_reasons_filter_hides_silent_failures() {
        let nodes = sample();
        let roots = forest(&nodes);
        let sel = &roots[0].children[0];
        let shown: Vec<usize> = sel
            .children
            .iter()
            .filter(|c| visible(c, &nodes, TraceFilter::PathAndReasons))
            .map(|c| c.index)
            .collect();
        assert_eq!(shown, vec![2, 5], "the silent Seq/IsTank branch is hidden");
        assert!(
            sel.children
                .iter()
                .all(|c| visible(c, &nodes, TraceFilter::All))
        );
    }
}
