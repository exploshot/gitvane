use serde::{Deserialize, Serialize};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowExecutionState, FlowPackage};
use shared_types::remote_protocol::{RpcMethod, RpcOperation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum FlowOperation {
    Start {
        flow_id: String,
        version: u32,
        package: FlowPackage,
        definition: Option<Box<FlowDefinition>>,
    },
    Get {
        id: String,
    },
    List {
        flow_id: String,
        offset: u64,
    },
    ForRun {
        run_id: String,
    },
    Approve {
        id: String,
        expected_revision: u64,
    },
    Reject {
        id: String,
        expected_revision: u64,
    },
    Resume {
        id: String,
        expected_revision: u64,
    },
    Stop {
        id: String,
        expected_revision: u64,
    },
}

impl RpcOperation for FlowOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Get { .. } | Self::List { .. } | Self::ForRun { .. } => RpcMethod::RepositoryRead,
            Self::Start { .. }
            | Self::Approve { .. }
            | Self::Reject { .. }
            | Self::Resume { .. }
            | Self::Stop { .. } => RpcMethod::RepositoryMutation,
        }
    }

    fn interrupted_outcome_unknown(&self) -> bool {
        !matches!(self, Self::Get { .. } | Self::List { .. } | Self::ForRun { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum FlowResult {
    Execution(FlowExecution),
    List { executions: Vec<FlowExecution>, next_offset: Option<u64> },
    ForRun(Option<FlowExecution>),
}

impl FlowResult {
    pub fn matches(&self, operation: &FlowOperation, repository_path: &str) -> bool {
        if !self.matches_operation(operation) {
            return false;
        }
        match self {
            Self::Execution(execution) | Self::ForRun(Some(execution)) => {
                execution.package.repository_path == repository_path
            }
            Self::List { executions, .. } => executions
                .iter()
                .all(|execution| execution.package.repository_path == repository_path),
            Self::ForRun(None) => true,
        }
    }

    pub(crate) fn matches_operation(&self, operation: &FlowOperation) -> bool {
        match (self, operation) {
            (
                Self::Execution(execution),
                FlowOperation::Start { flow_id, version, package, definition },
            ) => {
                execution.flow_id == *flow_id
                    && execution.version == *version
                    && definition.as_deref() == Some(&execution.definition)
                    && execution.package.title == package.title
                    && execution.package.brief == package.brief
                    && execution.package.target_branch == package.target_branch
                    && execution.package.plan == package.plan
            }
            (Self::Execution(execution), FlowOperation::Get { id }) => execution.id == *id,
            (
                Self::Execution(execution),
                FlowOperation::Approve { id, expected_revision }
                | FlowOperation::Resume { id, expected_revision },
            ) => {
                execution.id == *id
                    && (execution.revision > *expected_revision
                        || (execution.revision == *expected_revision
                            && execution.state == FlowExecutionState::Unavailable))
                    && !matches!(
                        execution.state,
                        FlowExecutionState::Interrupted
                            | FlowExecutionState::Rejected
                            | FlowExecutionState::Stopped
                    )
            }
            (Self::Execution(execution), FlowOperation::Reject { id, expected_revision }) => {
                execution.id == *id
                    && execution.revision > *expected_revision
                    && !matches!(
                        execution.state,
                        FlowExecutionState::Interrupted | FlowExecutionState::Stopped
                    )
            }
            (Self::Execution(execution), FlowOperation::Stop { id, expected_revision }) => {
                execution.id == *id
                    && matches!(
                        execution.state,
                        FlowExecutionState::Stopped | FlowExecutionState::Unavailable
                    )
                    && (execution.revision > *expected_revision
                        || (execution.revision == *expected_revision
                            && execution.state == FlowExecutionState::Unavailable))
            }
            (Self::List { executions, next_offset }, FlowOperation::List { flow_id, offset }) => {
                executions.len() <= store::FLOW_EXECUTION_PAGE_SIZE
                    && next_offset.is_none_or(|next| {
                        next > *offset
                            && next - *offset <= store::FLOW_EXECUTION_PAGE_SIZE as u64
                            && next - *offset >= executions.len() as u64
                    })
                    && executions.iter().all(|execution| execution.flow_id == *flow_id)
            }
            (Self::ForRun(Some(execution)), FlowOperation::ForRun { run_id }) => execution
                .nodes
                .iter()
                .any(|node| node.agent_run_ids.iter().any(|linked| linked == run_id)),
            (Self::ForRun(None), FlowOperation::ForRun { .. }) => true,
            _ => false,
        }
    }
}
