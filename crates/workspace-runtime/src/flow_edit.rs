use std::collections::{HashMap, HashSet, VecDeque};

use shared_errors::{FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
};

use crate::flows::{
    self, BUILTIN_COLUMN_PITCH, BUILTIN_ORIGIN_X, MAX_FLOW_EDGES, MAX_FLOW_NODES,
    MAX_FLOW_POSITION, rejected,
};

pub const NEW_NODE_CONCURRENCY: u32 = 1;
const LAYOUT_ORIGIN_Y: i32 = 40;
const LAYOUT_ROW_PITCH: i32 = 128;
const LAYOUT_ROWS: i32 = (MAX_FLOW_POSITION - LAYOUT_ORIGIN_Y) / LAYOUT_ROW_PITCH + 1;

fn id_stem(kind: FlowNodeType) -> &'static str {
    match kind {
        FlowNodeType::PackageReceived => "package",
        FlowNodeType::AgentsPlan => "plan",
        FlowNodeType::AgentsRun => "run",
        FlowNodeType::AgentsReview => "review",
        FlowNodeType::ControlRetry => "retry",
        FlowNodeType::ControlAttention => "attention",
        FlowNodeType::DeliveryHarvest => "harvest",
        FlowNodeType::DeliveryIntegrate => "integrate",
        FlowNodeType::DeliveryCleanup => "cleanup",
        FlowNodeType::ReleaseFetch => "fetch",
        FlowNodeType::ReleasePromote => "promote",
        FlowNodeType::ReleaseTag => "tag",
        FlowNodeType::ReleasePush => "push",
        FlowNodeType::ReleaseCommand => "command",
    }
}

fn node_index(definition: &FlowDefinition, id: &str) -> Result<usize> {
    definition
        .nodes
        .iter()
        .position(|node| node.id == id)
        .ok_or_else(|| rejected(FlowRejection::UnknownNode))
}

fn checked_position(position: FlowPosition) -> Result<FlowPosition> {
    if flows::valid_position(&position) {
        Ok(position)
    } else {
        Err(rejected(FlowRejection::NodeShape))
    }
}

fn checked_label(label: &str) -> Result<String> {
    if flows::valid_text(label) {
        Ok(label.to_owned())
    } else {
        Err(rejected(FlowRejection::NodeShape))
    }
}

fn unique_node_id(definition: &FlowDefinition, kind: FlowNodeType) -> Result<String> {
    (1..=MAX_FLOW_NODES + 1)
        .map(|suffix| format!("{}-{suffix}", id_stem(kind)))
        .find(|id| definition.nodes.iter().all(|node| &node.id != id))
        .ok_or_else(|| rejected(FlowRejection::Size))
}

pub fn add_node(
    definition: &mut FlowDefinition,
    kind: FlowNodeType,
    label: &str,
    position: FlowPosition,
) -> Result<String> {
    if definition.nodes.len() >= MAX_FLOW_NODES {
        return Err(rejected(FlowRejection::Size));
    }
    if kind == FlowNodeType::PackageReceived
        && definition.nodes.iter().any(|node| node.kind == FlowNodeType::PackageReceived)
    {
        return Err(rejected(FlowRejection::Trigger));
    }
    let label = checked_label(label)?;
    let position = checked_position(position)?;
    let id = unique_node_id(definition, kind)?;
    definition.nodes.push(FlowNode {
        id: id.clone(),
        kind,
        label,
        position,
        settings: flows::default_settings(kind, NEW_NODE_CONCURRENCY),
    });
    Ok(id)
}

pub fn remove_node(definition: &mut FlowDefinition, id: &str) -> Result<()> {
    let index = node_index(definition, id)?;
    if definition.nodes.len() == 1 {
        return Err(rejected(FlowRejection::Size));
    }
    definition.nodes.remove(index);
    definition.edges.retain(|edge| edge.from != id && edge.to != id);
    Ok(())
}

pub fn move_node(definition: &mut FlowDefinition, id: &str, position: FlowPosition) -> Result<()> {
    let index = node_index(definition, id)?;
    definition.nodes[index].position = checked_position(position)?;
    Ok(())
}

#[derive(Default)]
struct Cells {
    taken: HashSet<(i32, i32)>,
    placed: HashMap<usize, (i32, i32)>,
}

impl Cells {
    fn place(&mut self, slot: usize, mut column: i32, mut row: i32) {
        while row >= LAYOUT_ROWS || self.taken.contains(&(column, row)) {
            if row >= LAYOUT_ROWS {
                column += 1;
                row = 0;
            } else {
                row += 1;
            }
        }
        self.taken.insert((column, row));
        self.placed.insert(slot, (column, row));
    }
}

fn wired_targets(definition: &FlowDefinition) -> Vec<Vec<usize>> {
    let slots: HashMap<&str, usize> =
        definition.nodes.iter().enumerate().map(|(slot, node)| (node.id.as_str(), slot)).collect();
    definition
        .nodes
        .iter()
        .map(|node| {
            flows::outcomes(node.kind)
                .iter()
                .filter_map(|outcome| {
                    let edge = definition
                        .edges
                        .iter()
                        .find(|edge| edge.from == node.id && edge.outcome == *outcome)?;
                    slots.get(edge.to.as_str()).copied()
                })
                .collect()
        })
        .collect()
}

pub fn arrange(definition: &FlowDefinition) -> Vec<FlowPosition> {
    let targets = wired_targets(definition);
    let mut roots: Vec<usize> = (0..definition.nodes.len()).collect();
    roots.sort_by_key(|slot| definition.nodes[*slot].kind != FlowNodeType::PackageReceived);
    let mut cells = Cells::default();
    for root in roots {
        if cells.placed.contains_key(&root) {
            continue;
        }
        let mut spine = VecDeque::new();
        let mut next = Some(root);
        while let Some(slot) = next.filter(|slot| !cells.placed.contains_key(slot)) {
            cells.place(slot, 0, 0);
            spine.push_back(slot);
            next = targets[slot].first().copied();
        }
        while let Some(slot) = spine.pop_front() {
            for target in &targets[slot] {
                if let Some((_, row)) = cells.placed.get(&slot).copied()
                    && !cells.placed.contains_key(target)
                {
                    cells.place(*target, 1, row + 1);
                    spine.push_back(*target);
                }
            }
        }
    }
    (0..definition.nodes.len())
        .filter_map(|slot| cells.placed.get(&slot))
        .map(|(column, row)| FlowPosition {
            x: BUILTIN_ORIGIN_X + column * BUILTIN_COLUMN_PITCH,
            y: LAYOUT_ORIGIN_Y + row * LAYOUT_ROW_PITCH,
        })
        .collect()
}

pub fn auto_layout(definition: &mut FlowDefinition) -> Result<()> {
    let positions = arrange(definition);
    for (node, position) in definition.nodes.iter_mut().zip(positions) {
        node.position = checked_position(position)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowChange {
    Renamed,
    Limits,
    Moved,
    Added(String),
    Removed(String),
    Changed(String),
    Connected { from: String, outcome: String, to: String },
    Disconnected { from: String, outcome: String, to: String },
}

fn find_node<'a>(definition: &'a FlowDefinition, id: &str) -> Option<&'a FlowNode> {
    definition.nodes.iter().find(|node| node.id == id)
}

fn unmatched_edges<'a>(
    of: &'a FlowDefinition,
    in_other: &'a FlowDefinition,
) -> impl Iterator<Item = (String, String, String)> + 'a {
    of.edges.iter().filter(|edge| !in_other.edges.contains(edge)).filter_map(|edge| {
        let from = find_node(of, &edge.from)?.label.clone();
        let to = find_node(of, &edge.to)?.label.clone();
        Some((from, edge.outcome.clone(), to))
    })
}

pub fn compare(base: &FlowDefinition, draft: &FlowDefinition) -> Vec<FlowChange> {
    let mut changes = Vec::new();
    if base.name != draft.name {
        changes.push(FlowChange::Renamed);
    }
    if base.limits != draft.limits {
        changes.push(FlowChange::Limits);
    }
    let mut moved = false;
    for node in &draft.nodes {
        match find_node(base, &node.id) {
            None => changes.push(FlowChange::Added(node.label.clone())),
            Some(old) => {
                moved |= old.position != node.position;
                if (old.kind, &old.label, &old.settings) != (node.kind, &node.label, &node.settings)
                {
                    changes.push(FlowChange::Changed(node.label.clone()));
                }
            }
        }
    }
    changes.extend(
        base.nodes
            .iter()
            .filter(|node| find_node(draft, &node.id).is_none())
            .map(|node| FlowChange::Removed(node.label.clone())),
    );
    changes.extend(
        unmatched_edges(base, draft).map(|(from, outcome, to)| FlowChange::Disconnected {
            from,
            outcome,
            to,
        }),
    );
    changes.extend(unmatched_edges(draft, base).map(|(from, outcome, to)| FlowChange::Connected {
        from,
        outcome,
        to,
    }));
    if moved {
        changes.push(FlowChange::Moved);
    }
    changes
}

pub fn connect(definition: &mut FlowDefinition, edge: FlowEdge) -> Result<()> {
    let source = &definition.nodes[node_index(definition, &edge.from)?];
    let target = &definition.nodes[node_index(definition, &edge.to)?];
    if source.id == target.id {
        return Err(rejected(FlowRejection::UnboundedCycle));
    }
    if target.kind == FlowNodeType::PackageReceived {
        return Err(rejected(FlowRejection::Trigger));
    }
    if !flows::outcomes(source.kind).contains(&edge.outcome.as_str()) {
        return Err(rejected(FlowRejection::UnknownOutcome));
    }
    let wired = definition
        .edges
        .iter()
        .position(|wired| wired.from == edge.from && wired.outcome == edge.outcome);
    match wired {
        Some(index) => definition.edges[index].to = edge.to,
        None if definition.edges.len() >= MAX_FLOW_EDGES => {
            return Err(rejected(FlowRejection::Size));
        }
        None => definition.edges.push(edge),
    }
    Ok(())
}

pub fn disconnect(definition: &mut FlowDefinition, from: &str, outcome: &str) -> Result<()> {
    let index = definition
        .edges
        .iter()
        .position(|edge| edge.from == from && edge.outcome == outcome)
        .ok_or_else(|| rejected(FlowRejection::UnwiredOutcome))?;
    definition.edges.remove(index);
    Ok(())
}

pub fn set_label(definition: &mut FlowDefinition, id: &str, label: &str) -> Result<()> {
    let index = node_index(definition, id)?;
    definition.nodes[index].label = checked_label(label)?;
    Ok(())
}

pub fn set_settings(
    definition: &mut FlowDefinition,
    id: &str,
    settings: FlowNodeSettings,
) -> Result<()> {
    let index = node_index(definition, id)?;
    let candidate = FlowNode { settings, ..definition.nodes[index].clone() };
    flows::validate_settings(&candidate, definition.limits.max_parallel_agents)?;
    definition.nodes[index] = candidate;
    Ok(())
}

pub fn set_limits(definition: &mut FlowDefinition, limits: FlowLimits) -> Result<()> {
    let over_limit = definition.nodes.iter().any(|node| {
        node.settings
            .concurrency
            .is_some_and(|concurrency| concurrency > limits.max_parallel_agents)
    });
    if !flows::valid_limits(&limits) || over_limit {
        return Err(rejected(FlowRejection::Limits));
    }
    definition.limits = limits;
    Ok(())
}
