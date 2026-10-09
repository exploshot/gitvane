use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FlowNodeType {
    #[serde(rename = "package.received")]
    PackageReceived,
    #[serde(rename = "agents.plan")]
    AgentsPlan,
    #[serde(rename = "agents.run")]
    AgentsRun,
    #[serde(rename = "agents.review")]
    AgentsReview,
    #[serde(rename = "control.retry")]
    ControlRetry,
    #[serde(rename = "control.attention")]
    ControlAttention,
    #[serde(rename = "delivery.harvest")]
    DeliveryHarvest,
    #[serde(rename = "delivery.integrate")]
    DeliveryIntegrate,
    #[serde(rename = "delivery.cleanup")]
    DeliveryCleanup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowNodeSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
}

impl FlowNodeSettings {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowNode {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: FlowNodeType,
    pub label: String,
    pub position: FlowPosition,
    #[serde(default, skip_serializing_if = "FlowNodeSettings::is_empty")]
    pub settings: FlowNodeSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowEdge {
    pub from: String,
    pub outcome: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowLimits {
    pub max_parallel_agents: u32,
    pub max_steps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct FlowDefinition {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub limits: FlowLimits,
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<FlowEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSummary {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub latest_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowVersion {
    pub number: u32,
    pub definition: FlowDefinition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSimulationEvent {
    pub node_id: String,
    pub outcome: Option<String>,
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSimulation {
    pub definition: FlowDefinition,
    pub choices: BTreeMap<String, String>,
    pub events: Vec<FlowSimulationEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowRecord {
    pub summary: FlowSummary,
    pub draft: FlowDefinition,
    pub versions: Vec<FlowVersion>,
    pub simulations: Vec<FlowSimulation>,
}
