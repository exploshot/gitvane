use std::collections::BTreeMap;

use shared_errors::Result;
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType, FlowSimulation};
use workspace_runtime::flows;

use super::flow_runs::TimelineRow;
use crate::atoms::BadgeTone;
use crate::copy;

pub struct OutcomeChoice<'a> {
    pub node: &'a FlowNode,
    pub outcomes: &'static [&'static str],
    pub chosen: &'a str,
}

#[derive(Default)]
pub struct FlowSimulationModel {
    choices: BTreeMap<String, String>,
    result: Option<FlowSimulation>,
    position: usize,
}

fn branches(node: &FlowNode) -> bool {
    node.kind != FlowNodeType::ControlRetry && flows::outcomes(node.kind).len() > 1
}

impl FlowSimulationModel {
    pub fn choices<'a>(&'a self, definition: &'a FlowDefinition) -> Vec<OutcomeChoice<'a>> {
        definition
            .nodes
            .iter()
            .filter(|node| branches(node))
            .filter_map(|node| {
                let outcomes = flows::outcomes(node.kind);
                let chosen = self
                    .choices
                    .get(&node.id)
                    .map(String::as_str)
                    .or_else(|| outcomes.first().copied())?;
                Some(OutcomeChoice { node, outcomes, chosen })
            })
            .collect()
    }

    pub fn choose(&mut self, node_id: String, outcome: &str) {
        self.choices.insert(node_id, outcome.to_owned());
        self.result = None;
    }

    pub fn run(&mut self, definition: &FlowDefinition) -> Result<()> {
        self.choices
            .retain(|id, _| definition.nodes.iter().any(|node| node.id == *id && branches(node)));
        self.position = 0;
        self.result = None;
        self.result = Some(flows::simulate(definition, self.choices.clone())?);
        Ok(())
    }

    pub fn result(&self, definition: &FlowDefinition) -> Option<&FlowSimulation> {
        self.result.as_ref().filter(|result| result.definition == *definition)
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn go_to(&mut self, position: usize) {
        let last = self.result.as_ref().map(|result| result.events.len().saturating_sub(1));
        if last.is_some_and(|last| position <= last) {
            self.position = position;
        }
    }

    pub fn current_node(&self, definition: &FlowDefinition) -> Option<&str> {
        let event = self.result(definition)?.events.get(self.position)?;
        Some(&event.node_id)
    }

    pub fn show_node(&mut self, node_id: &str) {
        let first = self
            .result
            .as_ref()
            .and_then(|result| result.events.iter().position(|event| event.node_id == node_id));
        if let Some(position) = first {
            self.position = position;
        }
    }
}

pub fn simulation_rows(simulation: &FlowSimulation) -> Vec<TimelineRow> {
    simulation
        .events
        .iter()
        .map(|event| {
            let label = simulation
                .definition
                .nodes
                .iter()
                .find(|node| node.id == event.node_id)
                .map_or_else(|| event.node_id.clone(), |node| node.label.clone());
            TimelineRow {
                label,
                state: event.outcome.as_deref().and_then(copy::flow_outcome_text),
                tone: BadgeTone::Neutral,
                timing: (event.attempt > 0).then(|| copy::flow_event_attempt(event.attempt)),
                absolute: None,
            }
        })
        .collect()
}
