use serde::{Deserialize, Serialize};
use shared_types::outbox::{OutboxAnchorResolution, OutboxEntry, ReplayReport};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotStatus};
use shared_types::remote_protocol::{RpcMethod, RpcOperation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestSnapshotOperation {
    Sync {
        number: Option<u64>,
        open_reviews: Vec<PullRequestSnapshotKey>,
    },
    Pin {
        number: u64,
    },
    Unpin {
        number: u64,
    },
    Read {
        number: u64,
    },
    List,
    Evict {
        number: Option<u64>,
        open_reviews: Vec<PullRequestSnapshotKey>,
    },
    Usage {
        number: Option<u64>,
    },
    OutboxList,
    OutboxFlush,
    OutboxRetry {
        pull_request_id: String,
        idempotency_key: String,
    },
    OutboxDiscard {
        pull_request_id: String,
        idempotency_key: String,
    },
    OutboxResolve {
        pull_request_id: String,
        idempotency_key: String,
        resolution: OutboxAnchorResolution,
    },
    ThreadOpen {
        number: u64,
        path: String,
        line: u64,
        body: String,
    },
    ThreadPostBack {
        number: u64,
        local_id: String,
    },
}

impl PullRequestSnapshotOperation {
    pub fn caller_open_reviews(&self) -> &[PullRequestSnapshotKey] {
        match self {
            Self::Sync { open_reviews, .. } | Self::Evict { open_reviews, .. } => open_reviews,
            _ => &[],
        }
    }
}

impl RpcOperation for PullRequestSnapshotOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Read { .. } | Self::List | Self::Usage { .. } | Self::OutboxList => {
                RpcMethod::RepositoryRead
            }
            Self::Sync { .. }
            | Self::Pin { .. }
            | Self::Unpin { .. }
            | Self::Evict { .. }
            | Self::OutboxFlush
            | Self::OutboxRetry { .. }
            | Self::OutboxDiscard { .. }
            | Self::OutboxResolve { .. }
            | Self::ThreadOpen { .. }
            | Self::ThreadPostBack { .. } => RpcMethod::RepositoryMutation,
        }
    }

    fn interrupted_outcome_unknown(&self) -> bool {
        !matches!(self.method(), RpcMethod::RepositoryRead)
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
    pub budget_failed: Vec<SnapshotSyncFailure>,
    pub mirror_failed: Vec<SnapshotSyncFailure>,
    pub fallback: Vec<SnapshotSyncFailure>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotEvictionReport {
    pub numbers: Vec<u64>,
    pub repositories: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSnapshotUsage {
    pub store_bytes: u64,
    pub sandbox_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestSnapshotResult {
    Synced(SnapshotSyncReport),
    Unpinned(bool),
    Snapshot(Option<PullRequestSnapshotStatus>),
    List(Vec<PullRequestSnapshotStatus>),
    Evicted(SnapshotEvictionReport),
    Usage(PullRequestSnapshotUsage),
    OutboxList(Vec<OutboxEntry>),
    OutboxFlushed(ReplayReport),
    OutboxTransitioned(OutboxEntry),
    ThreadOpened(String),
    ThreadPostedBack(ReplayReport),
}

impl PullRequestSnapshotResult {
    pub fn matches(&self, operation: &PullRequestSnapshotOperation) -> bool {
        matches!(
            (self, operation),
            (
                Self::Synced(_),
                PullRequestSnapshotOperation::Sync { .. }
                    | PullRequestSnapshotOperation::Pin { .. }
            ) | (Self::Unpinned(_), PullRequestSnapshotOperation::Unpin { .. })
                | (Self::Snapshot(_), PullRequestSnapshotOperation::Read { .. })
                | (
                    Self::OutboxTransitioned(_),
                    PullRequestSnapshotOperation::OutboxRetry { .. }
                        | PullRequestSnapshotOperation::OutboxDiscard { .. }
                        | PullRequestSnapshotOperation::OutboxResolve { .. }
                )
                | (Self::List(_), PullRequestSnapshotOperation::List)
                | (Self::Evicted(_), PullRequestSnapshotOperation::Evict { .. })
                | (Self::Usage(_), PullRequestSnapshotOperation::Usage { .. })
                | (Self::OutboxList(_), PullRequestSnapshotOperation::OutboxList)
                | (Self::OutboxFlushed(_), PullRequestSnapshotOperation::OutboxFlush)
                | (Self::ThreadOpened(_), PullRequestSnapshotOperation::ThreadOpen { .. })
                | (Self::ThreadPostedBack(_), PullRequestSnapshotOperation::ThreadPostBack { .. })
        )
    }
}
