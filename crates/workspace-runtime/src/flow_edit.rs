use std::collections::{HashMap, VecDeque};

use shared_errors::{FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
};

use crate::flows::{
    self, BUILTIN_COLUMN_PITCH, BUILTIN_ORIGIN_X, MAX_FLOW_EDGES, MAX_FLOW_NODES, rejected,
};

pub const NEW_NODE_CONCURRENCY: u32 = 1;
const LAYOUT_ORIGIN_Y: i32 = 80;
const LAYOUT_ROW_PITCH: i32 = 220;
const LAYOUT_BAND_COLUMNS: usize = 20;
const LAYOUT_COLUMN_ROWS: usize = 8;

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

fn layout_columns(definition: &FlowDefinition) -> Vec<Vec<usize>> {
    let slots: HashMap<&str, usize> =
        definition.nodes.iter().enumerate().map(|(slot, node)| (node.id.as_str(), slot)).collect();
    let mut targets = vec![Vec::new(); definition.nodes.len()];
    for edge in &definition.edges {
        if let (Some(from), Some(to)) = (slots.get(edge.from.as_str()), slots.get(edge.to.as_str()))
        {
            targets[*from].push(*to);
        }
    }
    let mut roots: Vec<usize> = (0..definition.nodes.len()).collect();
    roots.sort_by_key(|slot| definition.nodes[*slot].kind != FlowNodeType::PackageReceived);
    let mut columns: Vec<Vec<usize>> = Vec::new();
    let mut placed = vec![false; definition.nodes.len()];
    for root in roots {
        if std::mem::replace(&mut placed[root], true) {
            continue;
        }
        let mut pending = VecDeque::from([(root, 0)]);
        while let Some((slot, column)) = pending.pop_front() {
            if columns.len() == column {
                columns.push(Vec::new());
            }
            columns[column].push(slot);
            for target in &targets[slot] {
                if !std::mem::replace(&mut placed[*target], true) {
                    pending.push_back((*target, column + 1));
                }
            }
        }
    }
    columns
}

pub fn auto_layout(definition: &mut FlowDefinition) -> Result<()> {
    let layers = layout_columns(definition);
    let columns: Vec<&[usize]> =
        layers.iter().flat_map(|layer| layer.chunks(LAYOUT_COLUMN_ROWS)).collect();
    let mut top = LAYOUT_ORIGIN_Y;
    for band in columns.chunks(LAYOUT_BAND_COLUMNS) {
        let mut bottom = top;
        for (column, slots) in (0_i32..).zip(band) {
            let mut y = top;
            for slot in *slots {
                let x = BUILTIN_ORIGIN_X + column * BUILTIN_COLUMN_PITCH;
                definition.nodes[*slot].position = checked_position(FlowPosition { x, y })?;
                y += LAYOUT_ROW_PITCH;
            }
            bottom = bottom.max(y);
        }
        top = bottom;
    }
    Ok(())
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
