use crate::agent_run_remote::{AgentRunOperation, AgentRunResult};
#[cfg(unix)]
use crate::clone_operation::{CloneOperation, CloneResult};
use crate::flow_remote::{FlowOperation, FlowResult};
use crate::jobs::JobLane;
use crate::live_control::{LiveOperation, LiveResult};
use crate::local_check_remote::{LocalCheckOperation, LocalCheckResult};
use crate::mutations::{MutationOperation, MutationResult};
use crate::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult,
};
use crate::reads::{ReadOperation, ReadResult};
use crate::transport::{TransportOperation, TransportResult};
use serde::{Deserialize, Serialize};
use shared_types::agent_runtime::AgentRun;
use shared_types::preview::PreviewMappingOutcome;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult};
use shared_types::remote_protocol::{MIN_FRAME_BYTES, RemoteSessionId, RpcMethod, RpcOperation};
use shared_types::remote_workers::{WorkerControlOperation, WorkerControlResult};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::{JobCancelRequest, JobId, JobProgress, RepositorySettings};

pub const REMOTE_JOB_KEY_PREFIX: &str = "remote:";
const REMOTE_JOB_SEQUENCE: u32 = 1;

pub fn remote_job_id(session: &RemoteSessionId, request: &str) -> JobId {
    JobId {
        query_key: format!("{REMOTE_JOB_KEY_PREFIX}{}:{request}", session.as_str()),
        sequence: REMOTE_JOB_SEQUENCE,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositoryOperation {
    Read(ReadOperation),
    Settings(RepositorySettingsOperation),
    PreviewMapping,
    RestartWatch,
    IndexProgress {
        seen: Option<u64>,
    },
    JobProgress(JobId),
    JobCancel(JobCancelRequest),
    ReadInLane {
        operation: ReadOperation,
        lane: JobLane,
    },
    Mutation(MutationOperation),
    Transport(TransportOperation),
    #[cfg(unix)]
    HostClone(CloneOperation),
    LeaseControl(LeaseControlOperation),
    WorkerControl(WorkerControlOperation),
    AgentRun(AgentRunOperation),
    Flow(FlowOperation),
    LocalCheck(LocalCheckOperation),
    PullRequestSnapshot(PullRequestSnapshotOperation),
    LiveControl(LiveOperation),
    #[serde(rename_all = "camelCase")]
    ConflictDispatch {
        operation_id: String,
        branch_name: String,
        account_id: String,
        model_id: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositoryResult {
    Read(ReadResult),
    Settings(RepositorySettings),
    PreviewMapping(PreviewMappingOutcome),
    WatchRestarted,
    IndexProgress {
        generation: Option<u64>,
    },
    JobProgress(JobProgress),
    JobCancel(JobProgress),
    Mutation(MutationResult),
    Transport(TransportResult),
    #[cfg(unix)]
    HostClone(CloneResult),
    LeaseControl(LeaseControlResult),
    WorkerControl(WorkerControlResult),
    AgentRun(AgentRunResult),
    Flow(FlowResult),
    LocalCheck(LocalCheckResult),
    PullRequestSnapshot(PullRequestSnapshotResult),
    LiveControl(LiveResult),
    ConflictDispatch(AgentRun),
}
impl RpcOperation for RepositoryOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Read(operation) => operation.method(),
            Self::Settings(RepositorySettingsOperation::Show) => RpcMethod::RepositoryRead,
            Self::Settings(_) => RpcMethod::RepositoryMutation,
            Self::PreviewMapping | Self::IndexProgress { .. } => RpcMethod::RepositoryRead,
            Self::RestartWatch => RpcMethod::RepositoryMutation,
            Self::JobProgress(_) => RpcMethod::RepositoryJobProgress,
            Self::JobCancel(_) => RpcMethod::RepositoryJobCancel,
            Self::ReadInLane { operation, .. } => operation.method(),
            Self::Mutation(operation) => operation.method(),
            Self::Transport(operation) => operation.method(),
            #[cfg(unix)]
            Self::HostClone(operation) => operation.method(),
            Self::LeaseControl(operation) => operation.method(),
            Self::WorkerControl(operation) => operation.method(),
            Self::AgentRun(_) => RpcMethod::RepositoryAgentRun,
            Self::Flow(operation) => operation.method(),
            Self::LocalCheck(operation) => operation.method(),
            Self::PullRequestSnapshot(operation) => operation.method(),
            Self::LiveControl(operation) => operation.method(),
            Self::ConflictDispatch { .. } => RpcMethod::RepositoryConflictDispatch,
        }
    }
    fn expected_response_bytes(&self) -> Option<usize> {
        let waiting =
            matches!(self.method(), RpcMethod::RepositoryMutation | RpcMethod::RepositoryTransport);
        (waiting || matches!(self, Self::IndexProgress { .. })).then_some(MIN_FRAME_BYTES)
    }
    fn interrupted_outcome_unknown(&self) -> bool {
        match self {
            Self::LiveControl(operation) => operation.interrupted_outcome_unknown(),
            Self::Flow(operation) => operation.interrupted_outcome_unknown(),
            Self::LocalCheck(operation) => operation.interrupted_outcome_unknown(),
            Self::PullRequestSnapshot(operation) => operation.interrupted_outcome_unknown(),
            _ => true,
        }
    }
    fn worker_control(&self) -> Option<&WorkerControlOperation> {
        match self {
            Self::WorkerControl(operation) => Some(operation),
            _ => None,
        }
    }
    fn lease_control(&self) -> Option<&LeaseControlOperation> {
        match self {
            Self::LeaseControl(operation) => Some(operation),
            _ => None,
        }
    }
    fn worker_control_result<'a>(
        &self,
        result: &'a dyn std::any::Any,
    ) -> Option<&'a WorkerControlResult> {
        match (self, result.downcast_ref::<RepositoryResult>()) {
            (Self::WorkerControl(_), Some(RepositoryResult::WorkerControl(result))) => Some(result),
            _ => None,
        }
    }
}
impl From<TransportOperation> for RepositoryOperation {
    fn from(operation: TransportOperation) -> Self {
        Self::Transport(operation)
    }
}
impl From<ReadOperation> for RepositoryOperation {
    fn from(operation: ReadOperation) -> Self {
        Self::Read(operation)
    }
}
impl From<MutationOperation> for RepositoryOperation {
    fn from(operation: MutationOperation) -> Self {
        Self::Mutation(operation)
    }
}
#[cfg(unix)]
impl From<CloneOperation> for RepositoryOperation {
    fn from(operation: CloneOperation) -> Self {
        Self::HostClone(operation)
    }
}
impl From<LeaseControlOperation> for RepositoryOperation {
    fn from(operation: LeaseControlOperation) -> Self {
        Self::LeaseControl(operation)
    }
}
impl From<WorkerControlOperation> for RepositoryOperation {
    fn from(operation: WorkerControlOperation) -> Self {
        Self::WorkerControl(operation)
    }
}
impl From<TransportResult> for RepositoryResult {
    fn from(result: TransportResult) -> Self {
        Self::Transport(result)
    }
}
impl RepositoryResult {
    pub fn matches(&self, operation: &RepositoryOperation) -> bool {
        match (self, operation) {
            (Self::Read(result), RepositoryOperation::Read(operation)) => result.matches(operation),
            (Self::Settings(_), RepositoryOperation::Settings(_)) => true,
            (Self::PreviewMapping(_), RepositoryOperation::PreviewMapping) => true,
            (Self::WatchRestarted, RepositoryOperation::RestartWatch) => true,
            (Self::IndexProgress { .. }, RepositoryOperation::IndexProgress { .. }) => true,
            (Self::JobProgress(result), RepositoryOperation::JobProgress(job)) => {
                &result.job == job
            }
            (Self::JobCancel(result), RepositoryOperation::JobCancel(request)) => {
                result.job == request.job
            }
            (Self::Read(result), RepositoryOperation::ReadInLane { operation, .. }) => {
                result.matches(operation)
            }
            (Self::Transport(result), RepositoryOperation::Transport(operation)) => {
                result.matches(operation)
            }
            (Self::Mutation(result), RepositoryOperation::Mutation(operation)) => {
                result.matches(operation)
            }
            #[cfg(unix)]
            (Self::HostClone(result), RepositoryOperation::HostClone(operation)) => {
                result.matches(operation)
            }
            (Self::LeaseControl(result), RepositoryOperation::LeaseControl(operation)) => {
                result.matches(operation)
            }
            (Self::WorkerControl(result), RepositoryOperation::WorkerControl(operation)) => {
                result.matches(operation)
            }
            (Self::AgentRun(result), RepositoryOperation::AgentRun(operation)) => {
                result.matches(operation)
            }
            (Self::Flow(result), RepositoryOperation::Flow(operation)) => {
                result.matches_operation(operation)
            }
            (Self::LocalCheck(result), RepositoryOperation::LocalCheck(operation)) => {
                result.matches(operation)
            }
            (
                Self::PullRequestSnapshot(result),
                RepositoryOperation::PullRequestSnapshot(operation),
            ) => result.matches(operation),
            (Self::LiveControl(result), RepositoryOperation::LiveControl(operation)) => {
                result.matches(operation)
            }
            (Self::ConflictDispatch(_), RepositoryOperation::ConflictDispatch { .. }) => true,
            _ => false,
        }
    }
}
