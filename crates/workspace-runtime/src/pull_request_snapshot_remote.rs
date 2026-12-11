use serde::{Deserialize, Serialize};
use shared_types::outbox::{OutboxEntry, ReplayReport};
use shared_types::pull_request_snapshot::PullRequestSnapshotStatus;
use shared_types::remote_protocol::{RpcMethod, RpcOperation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestSnapshotOperation {
    Sync { number: Option<u64> },
    List,
    OutboxList,
    OutboxFlush,
}

impl RpcOperation for PullRequestSnapshotOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::List | Self::OutboxList => RpcMethod::RepositoryRead,
            Self::Sync { .. } | Self::OutboxFlush => RpcMethod::RepositoryMutation,
        }
    }

    fn interrupted_outcome_unknown(&self) -> bool {
        matches!(self, Self::Sync { .. } | Self::OutboxFlush)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotSyncFailure {
    pub number: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotSyncReport {
    pub synced: Vec<PullRequestSnapshotStatus>,
    pub failed: Vec<SnapshotSyncFailure>,
    pub mirror_failed: Vec<SnapshotSyncFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestSnapshotResult {
    Synced(SnapshotSyncReport),
    List(Vec<PullRequestSnapshotStatus>),
    OutboxList(Vec<OutboxEntry>),
    OutboxFlushed(ReplayReport),
}

impl PullRequestSnapshotResult {
    pub fn matches(&self, operation: &PullRequestSnapshotOperation) -> bool {
        matches!(
            (self, operation),
            (Self::Synced(_), PullRequestSnapshotOperation::Sync { .. })
                | (Self::List(_), PullRequestSnapshotOperation::List)
                | (Self::OutboxList(_), PullRequestSnapshotOperation::OutboxList)
                | (Self::OutboxFlushed(_), PullRequestSnapshotOperation::OutboxFlush)
        )
    }
}
