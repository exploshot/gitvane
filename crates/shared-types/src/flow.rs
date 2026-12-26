use std::collections::BTreeMap;

use crate::release_flow::{FlowReleaseSettings, ReleaseRun};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlowNodeType {
    #[serde(rename = "release.fetch")]
    ReleaseFetch,
    #[serde(rename = "release.promote")]
    ReleasePromote,
    #[serde(rename = "release.tag")]
    ReleaseTag,
    #[serde(rename = "release.push")]
    ReleasePush,
    #[serde(rename = "release.command")]
    ReleaseCommand,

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

impl FlowNodeType {
    pub fn is_release(self) -> bool {
        matches!(
            self,
            Self::ReleaseFetch
                | Self::ReleasePromote
                | Self::ReleaseTag
                | Self::ReleasePush
                | Self::ReleaseCommand
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowNodeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<FlowReleaseSettings>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowEdge {
    pub from: String,
    pub outcome: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowLimits {
    pub max_parallel_agents: u32,
    pub max_steps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowDefinition {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub limits: FlowLimits,
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<FlowEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowSummary {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub latest_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowVersion {
    pub number: u32,
    pub definition: FlowDefinition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowSimulationEvent {
    pub node_id: String,
    pub outcome: Option<String>,
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowSimulation {
    pub definition: FlowDefinition,
    pub choices: BTreeMap<String, String>,
    pub events: Vec<FlowSimulationEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowRecord {
    pub summary: FlowSummary,
    pub draft: FlowDefinition,
    pub versions: Vec<FlowVersion>,
    pub simulations: Vec<FlowSimulation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowPackage {
    pub repository_path: String,
    pub title: String,
    pub brief: String,
    pub target_branch: String,
    pub plan: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplan_approval: Option<MultiplanFlowApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanFlowApproval {
    pub multiplan_id: String,
    pub pr_id: String,
    pub approved_content_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowExecutionState {
    Running,
    Interrupted,
    WaitingReview,
    WaitingDelivery,
    WaitingGateRetry,
    Completed,
    Rejected,
    Stopped,
    NeedsAttention,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowNodeState {
    Queued,
    Running,
    Waiting,
    Completed,
    Failed,
    NeedsAttention,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowNodeRunRole {
    Planner,
    Author,
    Reviewer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowNodeRun {
    pub run_id: String,
    pub role: FlowNodeRunRole,
    pub local_pull_request_id: Option<String>,
}

impl FlowNodeRun {
    pub fn new(run_id: String, role: FlowNodeRunRole) -> Self {
        Self { run_id, role, local_pull_request_id: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowNodeExecution {
    pub node_id: String,
    pub state: FlowNodeState,
    pub attempts: u32,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub runs: Vec<FlowNodeRun>,
    pub review_verdicts: Vec<String>,
    pub gate_results: Vec<String>,
}

impl FlowNodeExecution {
    pub fn run_ids(&self) -> impl Iterator<Item = &String> {
        self.runs.iter().map(|run| &run.run_id)
    }

    pub fn local_pull_request_ids(&self) -> impl Iterator<Item = &String> {
        self.runs.iter().filter_map(|run| run.local_pull_request_id.as_ref())
    }

    pub fn has_run(&self, run_id: &str) -> bool {
        self.run_ids().any(|linked| linked == run_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowExecutionEvent {
    pub sequence: u32,
    pub node_id: String,
    pub state: FlowNodeState,
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<crate::ipc_refusal::IpcRefusal>,
    pub attempt: u32,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowExecution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Box<ReleaseRun>>,
    pub id: String,
    pub flow_id: String,
    pub version: u32,
    pub definition: FlowDefinition,
    pub package: FlowPackage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplan_build_local_pr_id: Option<String>,
    pub plan: Vec<String>,
    pub state: FlowExecutionState,
    pub current_node_id: String,
    pub revision: u64,
    pub nodes: Vec<FlowNodeExecution>,
    pub events: Vec<FlowExecutionEvent>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
