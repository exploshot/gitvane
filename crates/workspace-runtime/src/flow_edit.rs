use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
};

use crate::flows::{
    self, MAX_FLOW_AGENTS, MAX_FLOW_EDGES, MAX_FLOW_NODES, MAX_FLOW_POSITION, MAX_FLOW_STEPS,
};

pub const NEW_NODE_CONCURRENCY: u32 = 1;

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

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
    let range = 0..=MAX_FLOW_POSITION;
    if range.contains(&position.x) && range.contains(&position.y) {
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
    if !(1..=MAX_FLOW_AGENTS).contains(&limits.max_parallel_agents)
        || !(1..=MAX_FLOW_STEPS).contains(&limits.max_steps)
    {
        return Err(rejected(FlowRejection::Limits));
    }
    definition.limits = limits;
    Ok(())
}
