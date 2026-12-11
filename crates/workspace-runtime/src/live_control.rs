use crate::flow_remote::{FlowOperation, FlowResult};
use crate::guest_layers::GuestLayerStatus;
use crate::repository_registry::{LabelPolicy, RegisteredRepository};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneJobUpdate, CloneStartOutcome, RemoteCloneRequest,
};
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_protocol::{
    ProtocolText, RemoteCloneJobId, RemoteGrantId, RpcMethod, RpcOperation,
};
use shared_types::remote_workers::WorkerOutputFrame;
use shared_types::user_guest_layer::{UserLayerBuildRequest, UserLayerStatus};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use store::engine::RecordVersion;
use tokio::sync::watch;

pub const MAX_LIVE_EVENTS: usize = 64;
pub const MAX_LIVE_JOBS: usize = 128;
pub const LIVE_CAPACITY_REASON: &str = "live job controller capacity reached";
const OUTPUT_UNAVAILABLE: &str = "live worker output is unavailable";
const OUTPUT_OWNER: &str = "the running gitvane-daemon process";
const ENGINE_COMMIT_WAIT: Duration = Duration::from_secs(30);
const ENGINE_COMMIT_UNAVAILABLE: &str = "engine commit publisher is unavailable";
const OUTPUT_FULL: &str = "live worker output capacity reached";
const OUTPUT_SCOPE: &str = "worker output lease does not match the subscription";
const OUTPUT_TERMINAL: &str = "worker output already completed";
const ACK_OUT_OF_RANGE: &str = "worker output acknowledgement is out of range";

#[derive(Default)]
pub struct LiveCapacity {
    reserved: AtomicUsize,
}

pub struct LiveReservation<'a> {
    capacity: &'a LiveCapacity,
}

impl LiveCapacity {
    pub fn reserved(&self) -> usize {
        self.reserved.load(Ordering::Acquire)
    }

    pub fn reserve(&self, active: usize) -> Result<LiveReservation<'_>> {
        let mut reserved = self.reserved();
        loop {
            if active >= MAX_LIVE_JOBS || reserved >= MAX_LIVE_JOBS - active {
                return Err(Error::ProcessStateUnavailable {
                    state: LIVE_CAPACITY_REASON,
                    owner: OUTPUT_OWNER,
                });
            }
            match self.reserved.compare_exchange_weak(
                reserved,
                reserved + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(LiveReservation { capacity: self }),
                Err(current) => reserved = current,
            }
        }
    }
}

impl Drop for LiveReservation<'_> {
    fn drop(&mut self) {
        self.capacity.reserved.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveConnection {
    pub intent: RemoteConnectIntent,
    pub artifact_dir: PathBuf,
    pub resource_dir: Option<PathBuf>,
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum LiveOperation {
    StartLocal { request: RemoteCloneRequest, data_dir: PathBuf },
    StartRemote { request: RemoteCloneRequest, connection: LiveConnection },
    CloneProgress { job_id: RemoteCloneJobId, cursor: u64 },
    CancelClone { job_id: RemoteCloneJobId },
    WorkerProfiles { connection: LiveConnection },
    WorkerBlocked { connection: LiveConnection },
    LaunchWorker { connection: LiveConnection, profile_id: String, task_id: String, input: String },
    WorkerOutput { subscription: u64 },
    AcknowledgeWorkerOutput { subscription: u64, delivered: u64 },
    LayerStatus,
    LayerFetch { name: Option<String> },
    LayerImportBegin { name: String },
    LayerImportChunk { token: String, digest: String, offset: u64, data: String },
    LayerImportCommit { token: String },
    LayerImportAbort { token: String },
    LayerRemove { name: Option<String> },
    LayerPrune,
    UserLayerStatus,
    UserLayerBuild { request: UserLayerBuildRequest },
    UserLayerActivate { name: String },
    UserLayerRemove { name: String },
    Flow { grant_id: RemoteGrantId, repository_path: String, operation: FlowOperation },
    RegisterRepository { label: ProtocolText, label_policy: LabelPolicy, repository_path: String },
    ReleaseRepository { grant_id: RemoteGrantId },
    EngineCommit { after: u64 },
}

impl RpcOperation for LiveOperation {
    fn method(&self) -> RpcMethod {
        RpcMethod::HostLiveControl
    }

    fn interrupted_outcome_unknown(&self) -> bool {
        match self {
            Self::CloneProgress { .. }
            | Self::WorkerOutput { .. }
            | Self::WorkerProfiles { .. }
            | Self::WorkerBlocked { .. }
            | Self::LayerStatus
            | Self::UserLayerStatus
            | Self::ReleaseRepository { .. }
            | Self::EngineCommit { .. } => false,
            Self::Flow { operation, .. } => operation.interrupted_outcome_unknown(),
            Self::StartLocal { .. }
            | Self::StartRemote { .. }
            | Self::CancelClone { .. }
            | Self::LaunchWorker { .. }
            | Self::AcknowledgeWorkerOutput { .. }
            | Self::LayerFetch { .. }
            | Self::LayerImportBegin { .. }
            | Self::LayerImportChunk { .. }
            | Self::LayerImportCommit { .. }
            | Self::LayerImportAbort { .. }
            | Self::LayerRemove { .. }
            | Self::LayerPrune
            | Self::UserLayerBuild { .. }
            | Self::UserLayerActivate { .. }
            | Self::UserLayerRemove { .. }
            | Self::RegisterRepository { .. } => true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneProgressPage {
    pub start: CloneStartOutcome,
    pub cursor: u64,
    pub updates: Vec<CloneJobUpdate>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveWorkerProfile {
    pub profile_id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerStarted {
    pub profile_id: String,
    pub task_id: String,
    pub lease_id: String,
    pub subscription: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerOutputPage {
    pub subscription: u64,
    pub delivered: u64,
    pub frames: Vec<WorkerOutputFrame>,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum LiveResult {
    CloneStarted(CloneStartOutcome),
    CloneProgress(CloneProgressPage),
    CloneCancelled(CloneCancelOutcome),
    WorkerProfiles(Vec<LiveWorkerProfile>),
    WorkerBlocked(bool),
    WorkerStarted(WorkerStarted),
    WorkerOutput(WorkerOutputPage),
    WorkerOutputAcknowledged { subscription: u64, delivered: u64 },
    LayerStatus(Vec<GuestLayerStatus>),
    LayerFetched(Vec<GuestLayerStatus>),
    LayerImportStarted { token: String, needed: Vec<String> },
    LayerImported { status: GuestLayerStatus, staging_retained: bool },
    LayerImportAccepted,
    LayerRemoved(usize),
    LayerPruned(usize),
    UserLayerStatus(Vec<UserLayerStatus>),
    UserLayerBuilt(UserLayerStatus),
    UserLayerActivated(UserLayerStatus),
    UserLayerRemoved,
    Flow(Box<FlowResult>),
    RepositoryRegistered(RegisteredRepository),
    RepositoryReleased,
    EngineCommit { counter: u64 },
}

impl LiveResult {
    pub fn matches(&self, operation: &LiveOperation) -> bool {
        if let (Self::Flow(result), LiveOperation::Flow { repository_path, operation, .. }) =
            (self, operation)
        {
            return result.matches(operation, repository_path);
        }
        matches!(
            (self, operation),
            (
                Self::CloneStarted(_),
                LiveOperation::StartLocal { .. } | LiveOperation::StartRemote { .. }
            ) | (Self::CloneProgress(_), LiveOperation::CloneProgress { .. })
                | (Self::CloneCancelled(_), LiveOperation::CancelClone { .. })
                | (Self::WorkerProfiles(_), LiveOperation::WorkerProfiles { .. })
                | (Self::WorkerBlocked(_), LiveOperation::WorkerBlocked { .. })
                | (Self::WorkerStarted(_), LiveOperation::LaunchWorker { .. })
                | (Self::WorkerOutput(_), LiveOperation::WorkerOutput { .. })
                | (
                    Self::WorkerOutputAcknowledged { .. },
                    LiveOperation::AcknowledgeWorkerOutput { .. }
                )
                | (Self::LayerStatus(_), LiveOperation::LayerStatus)
                | (Self::LayerFetched(_), LiveOperation::LayerFetch { .. })
                | (Self::LayerImported { .. }, LiveOperation::LayerImportCommit { .. })
                | (Self::LayerImportStarted { .. }, LiveOperation::LayerImportBegin { .. })
                | (
                    Self::LayerImportAccepted,
                    LiveOperation::LayerImportChunk { .. } | LiveOperation::LayerImportAbort { .. }
                )
                | (Self::LayerRemoved(_), LiveOperation::LayerRemove { .. })
                | (Self::LayerPruned(_), LiveOperation::LayerPrune)
                | (Self::UserLayerStatus(_), LiveOperation::UserLayerStatus)
                | (Self::UserLayerBuilt(_), LiveOperation::UserLayerBuild { .. })
                | (Self::UserLayerActivated(_), LiveOperation::UserLayerActivate { .. })
                | (Self::UserLayerRemoved, LiveOperation::UserLayerRemove { .. })
                | (Self::RepositoryRegistered(_), LiveOperation::RegisterRepository { .. })
                | (Self::RepositoryReleased, LiveOperation::ReleaseRepository { .. })
                | (Self::EngineCommit { .. }, LiveOperation::EngineCommit { .. })
        )
    }
}

pub async fn wait_engine_commit(
    published: &mut watch::Receiver<RecordVersion>,
    after: u64,
) -> Result<u64> {
    let waited = tokio::time::timeout(
        ENGINE_COMMIT_WAIT,
        published.wait_for(|version| version.get() > after),
    )
    .await
    .map(|outcome| outcome.map(|version| version.get()));
    match waited {
        Ok(Ok(counter)) => Ok(counter),
        Ok(Err(_)) => Err(Error::ProcessStateUnavailable {
            state: ENGINE_COMMIT_UNAVAILABLE,
            owner: OUTPUT_OWNER,
        }),
        Err(_) => Ok(published.borrow().get()),
    }
}

pub struct LiveWorkerSubscription {
    lease_id: String,
    frames: VecDeque<WorkerOutputFrame>,
    sent: u64,
    acknowledged: u64,
    complete: bool,
    failed: bool,
}

impl LiveWorkerSubscription {
    pub fn new(lease_id: String) -> Self {
        Self {
            lease_id,
            frames: VecDeque::new(),
            sent: 0,
            acknowledged: 0,
            complete: false,
            failed: false,
        }
    }

    pub fn is_full(&self) -> bool {
        self.frames.len() >= MAX_LIVE_EVENTS
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }

    pub fn can_retire(&self) -> bool {
        self.failed || (self.complete && self.frames.is_empty())
    }

    pub fn push(&mut self, frame: WorkerOutputFrame) -> Result<bool> {
        if self.complete {
            return Err(Error::RemoteTransport { reason: OUTPUT_TERMINAL });
        }
        if frame.lease_id().as_str() != self.lease_id {
            return Err(Error::RemoteTransport { reason: OUTPUT_SCOPE });
        }
        if self.is_full() {
            return Err(Error::RemoteTransport { reason: OUTPUT_FULL });
        }
        let finished = frame.update().is_terminal();
        self.frames.push_back(frame);
        self.complete = finished;
        Ok(finished)
    }

    pub fn fail(&mut self) {
        self.failed = true;
    }

    pub fn read(&mut self, subscription: u64) -> Result<WorkerOutputPage> {
        if self.failed {
            return Err(Error::ProcessStateUnavailable {
                state: OUTPUT_UNAVAILABLE,
                owner: OUTPUT_OWNER,
            });
        }
        let frames: Vec<_> = self.frames.iter().cloned().collect();
        self.sent = self.acknowledged + frames.len() as u64;
        Ok(WorkerOutputPage { subscription, delivered: self.sent, frames, complete: self.complete })
    }

    pub fn acknowledge(&mut self, delivered: u64) -> Result<()> {
        if delivered < self.acknowledged || delivered > self.sent {
            return Err(Error::Validation { reason: ACK_OUT_OF_RANGE.to_owned() });
        }
        let count = (delivered - self.acknowledged) as usize;
        for _ in 0..count {
            self.frames.pop_front();
        }
        self.acknowledged = delivered;
        Ok(())
    }
}
