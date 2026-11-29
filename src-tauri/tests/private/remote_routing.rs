use super::read_jobs::{
    JobKind, READ_JOB_CAPACITY, READ_SEQUENCE_CAPACITY, ReadJobs, TransportSettlement,
};
use super::routing::{
    RemoteRoute, cancel_job, list_leases, list_worker_profiles, poll_job, read, read_job,
    repository_transport, reserve_local,
};
use super::service::{RegisteredRemoteWindow, RemoteConnectionService};
use super::tests::{
    Handler, ServiceFixture, isolated_arc_registry, service_connector_with, service_window,
};
use super::*;
use crate::ipc::dispatch::{
    run_repository_mutation, run_repository_read, run_repository_read_in_lane,
    run_repository_transport,
};
use providers_remote::{InvalidationReceiver, ReadHandler, TransportLimits};
use shared_errors::Result as BackendResult;
use shared_types::endpoint::REMOTE_SCHEME;
use shared_types::flow::FlowPackage;
use shared_types::remote_catalog::RepositoryGrants;
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseList};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteIncarnationId, RemoteSessionId, RequestId,
    RpcFailure, RpcRequest, RpcTypedFailure, ServerWelcome,
};
use shared_types::repository_insights::{
    CouplingReport, GraphDateBin, GraphDateMap, GraphDateMapOutcome, GraphInsightUnavailableReason,
};
use shared_types::{
    AgentLeaseStatus, AgentWorktreeLease, BranchRef, CommitNode, DeleteRemoteBranchOutcome,
    DeleteRemoteBranchRequest, DiffFile, DiffFileStatus, DiffFileSummary, DiffTarget, FetchOutcome,
    FetchRequest, HistoryIndexStatus, JobCancellationPoint, JobCancellationReason, JobPhase,
    MessageWarning, PullOutcome, PullPolicy, PullRequest, PushOutcome, PushRequest, RefKind,
    RefUpdate, RemoteEntry, RepositoryStatus, Signature, Worktree, WorktreeState,
};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use tauri::Manager;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::message_insights::{MessageInsightsSample, SAMPLE_LIMIT, analyze};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};
use workspace_runtime::repository_insights::CouplingSample;

const WAIT: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_millis(25);
const MAIN: &str = "main";
const SIDE: &str = "side";
const GHOST: &str = "ghost";
const INTENT: &[u8] = br#"{"schemaVersion":1,"host":"fixture.example.test","port":22,"repository":{"label":"Remote fixture","path":"/fixture/repository"}}"#;

const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const SNAPSHOT: &str = "ngg-243-snapshot";
const MERGE_BASE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const INDEXED_COUNT: u64 = 1;
const CHANGE_TOKEN: &str = "ngg-243-change-token";
const BRANCH: &str = "main";
const BRANCH_REF: &str = "refs/heads/main";
const AUTHOR: &str = "Fixture Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const SUMMARY: &str = "fixture commit";
const REMOTE_NAME: &str = "origin";
const REMOTE_URL: &str = "https://example.test/repository.git";
const WORKTREE_PATH: &str = "/fixture/repository";
const OTHER_FLOW_REPOSITORY_PATH: &str = "/other/repository";
const CHANGED_FILE: &str = "tracked.txt";
const COUPLING_SOURCE: &str = "src/a.ts";
const COUPLING_COMPANION: &str = "src/b.ts";
const COUPLING_WINDOW_COMMITS: u32 = 4;
const COUPLING_SUPPORT: u32 = 3;
const OCCUPIED_FILE: &str = "occupied.txt";
const UNCONFIRMED_FILE: &str = "unconfirmed.txt";
const OCCUPIED_OWNER: &str = "AgentQ";
const OCCUPIED_TASK: &str = "run-243";
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const LEASE_REMAINING_MS: u64 = 60_000;
const TYPED_FAILURE_REQUEST_ID: u64 = 1;

const LEASE_COMMAND: &str = "list_agent_worktree_leases";
const FLOW_COMMAND: &str = "start_flow_execution";
const FLOW_TEST_WORKERS: usize = 1;
const FLOW_SECOND_VERSION: u32 = 2;
const STASHES_COMMAND: &str = "list_stashes";
const BRANCHES_COMMAND: &str = "list_branches";
const STAGE_COMMAND: &str = "stage_file";
const GRAPH_COMMAND: &str = "get_commit_graph";
const WORKTREE_STATE_COMMAND: &str = "get_worktree_state";
const BACKGROUND_REMOTE_READ_COUNT: usize = 2;
const SAMPLED_INSIGHT_READ_COUNT: usize = 2;
const OPEN_PATH: [&str; 12] = [
    "get_commit_index_status",
    "get_repository_change_token",
    GRAPH_COMMAND,
    BRANCHES_COMMAND,
    "get_repository_status",
    "list_remotes",
    "list_worktrees",
    WORKTREE_STATE_COMMAND,
    "list_diff_files",
    "resolve_merge_base",
    "get_diff",
    LEASE_COMMAND,
];

const UNSCRIPTED: &str = "unscripted fixture operation";
const HOST_CANCELLED: &str = "fixture read observed cancellation";
const UNCONFIRMED: &str = "fixture mutation outcome cannot be confirmed";
const RESULT_MISMATCH: &str = "remote result mismatch";
const INVALID_READ_RESPONSE: &str = "indexed history response is invalid";
const MUTATION_JOB: &str = "remote mutations do not accept a job identity";
const WINDOW_UNREGISTERED: &str = "remote window not registered";
const OUT_OF_SCOPE_HOST: &str = "other.example.test";
const FIXTURE_GRANT: &str = "fixture-grant-one";
const OUT_OF_SCOPE_GRANT: &str = "fixture-grant-other";
const FOREIGN_JOB: &str = "remote job belongs to another window";
const DUPLICATE_JOB: &str = "job identity has already been submitted";
const LOCAL_COLLISION: &str = "job identity is held by a local repository job";
const REMOTE_COLLISION: &str = "job identity is held by a remote repository job";
const USER_CANCEL_ONLY: &str = "only user-requested cancellation may be submitted";
const SLOTS_EXHAUSTED: &str = "client request capacity exhausted";
const BYTES_EXHAUSTED: &str = "client request byte capacity exhausted";
const HOST_BUSY: &str = "Remote request capacity is busy; request was not started";

const MISMATCH_KEY: &str = "ngg-243:routing:mismatch";
const MUTATION_KEY: &str = "ngg-243:routing:mutation";
const CLOSED_KEY: &str = "ngg-243:routing:closed";
const FENCED_KEY: &str = "ngg-1335:routing:fenced";
const CANCEL_KEY: &str = "ngg-243:routing:cancel";
const SUPERSEDE_KEY: &str = "ngg-243:routing:supersede";
const LOCAL_KEY: &str = "ngg-243:routing:local";
const SATURATION_KEY: &str = "ngg-243:routing:saturation";
const OVERFLOW_KEY: &str = "ngg-243:routing:overflow";
const REUSE_KEY: &str = "ngg-243:routing:reuse";
const EVICTED_SEQUENCE_KEY: &str = "ngg-1202:routing:evicted-sequence";
const ADMISSION_KEY: &str = "ngg-243:routing:admission";
const PROGRESS_COMMAND: &str = "get_commit_index_progress";

const FETCH_COMMAND: &str = "fetch_remote";
const PULL_COMMAND: &str = "pull_branch";
const PUSH_COMMAND: &str = "push_branch";
const DELETE_REMOTE_COMMAND: &str = "delete_remote_branch";
const FETCH_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
const REMOTE_REF: &str = "refs/remotes/origin/main";
const ADVANCED_SHA: &str = "89abcdef0123456789abcdef0123456789abcdef";
const TRANSPORT_RUNNING: &str = "job query key is held by an unfinished remote transport job";
const STALE_TRANSPORT_SEQUENCE: &str = "remote transport job sequence is stale";
const INCONSISTENT: &str = "remote job registry is inconsistent";
const CONNECTION_CLOSED: &str = "remote connection closed";
const HOST_SECRET: &str = "ghp_fixture-secret denied for fixture.example.test";
const SESSION_ID: &str = "ngg-243-fixture-session";
const INCARNATION_ID: &str = "ngg-243-fixture-incarnation";
const GRANT_ID: &str = "ngg-243-fixture-grant";
const PULL_KEY: &str = "ngg-243:routing:pull";
const SHAPE_KEY: &str = "ngg-243:routing:transport-shape";
const CLOSED_PULL_KEY: &str = "ngg-243:routing:closed-pull";
const LOCAL_PULL_KEY: &str = "ngg-243:routing:local-pull";
const EXCLUSIVE_KEY: &str = "ngg-243:routing:exclusive";
const SWAPPED_KEY: &str = "ngg-243:routing:swapped";

#[derive(Default)]
struct Script {
    inner: Handler,
    observed: Mutex<Vec<&'static str>>,
    lanes: Mutex<Vec<JobLane>>,
    blocked: Notify,
    gate: Notify,
    cancelled: AtomicUsize,
    swapped: AtomicBool,
    poison_sample: AtomicBool,
    flow_repository_override: Mutex<Option<String>>,
}
impl Script {
    fn record(&self, command: &'static str) {
        self.observed.lock().unwrap().push(command);
    }
    fn observed(&self) -> Vec<&'static str> {
        self.observed.lock().unwrap().clone()
    }
    fn lanes(&self) -> Vec<JobLane> {
        self.lanes.lock().unwrap().clone()
    }
    async fn execute(
        &self,
        operation: RepositoryOperation,
        cancellation: Cancellation,
    ) -> BackendResult<RepositoryResult> {
        match operation {
            RepositoryOperation::Read(operation) => {
                self.record(operation.command_name());
                self.read(operation, cancellation).await.map(RepositoryResult::Read)
            }
            RepositoryOperation::ReadInLane { operation, lane } => {
                self.lanes.lock().unwrap().push(lane);
                self.record(operation.command_name());
                self.read(operation, cancellation).await.map(RepositoryResult::Read)
            }
            RepositoryOperation::Mutation(operation) => {
                self.record(operation.command_name());
                mutate(operation).map(RepositoryResult::Mutation)
            }
            RepositoryOperation::LeaseControl(LeaseControlOperation::List {}) => {
                self.record(LEASE_COMMAND);
                let leases = RemoteLeaseList::try_from(vec![lease()])?;
                Ok(RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }))
            }
            RepositoryOperation::Transport(operation) => {
                self.record(operation.command_name());
                let operation = self.scripted(operation);
                Ok(RepositoryResult::Transport(self.transport(operation, cancellation).await))
            }
            RepositoryOperation::Flow(FlowOperation::Start {
                version,
                package,
                definition,
                ..
            }) => {
                self.record(FLOW_COMMAND);
                let mut package = package;
                package.repository_path = WORKTREE_PATH.to_owned();
                if let Some(path) = self.flow_repository_override.lock().unwrap().as_ref() {
                    package.repository_path.clone_from(path);
                }
                let definition = definition.ok_or(Error::RemoteTransport { reason: UNSCRIPTED })?;
                let execution = workspace_runtime::flow_execution::start(
                    LEASE_ID.to_owned(),
                    version,
                    *definition,
                    package,
                    1,
                )?;
                Ok(RepositoryResult::Flow(FlowResult::Execution(execution)))
            }
            _ => Err(Error::RemoteTransport { reason: UNSCRIPTED }),
        }
    }
    fn scripted(&self, operation: TransportOperation) -> TransportOperation {
        if self.swapped.load(Ordering::SeqCst) {
            return rotated(operation);
        }
        operation
    }
    async fn transport(
        &self,
        operation: TransportOperation,
        cancellation: Cancellation,
    ) -> TransportResult {
        match operation {
            TransportOperation::UpdateSubmodule { .. } => TransportResult::UpdateSubmodule(()),
            TransportOperation::RemoteTip { .. } => {
                TransportResult::RemoteTip(COMMIT_SHA.to_owned())
            }
            TransportOperation::Fetch { request } => TransportResult::Fetch(FetchOutcome {
                remote_name: request.remote_name,
                updates: vec![RefUpdate {
                    ref_name: REMOTE_REF.to_owned(),
                    old_oid: COMMIT_SHA.to_owned(),
                    new_oid: ADVANCED_SHA.to_owned(),
                }],
            }),
            TransportOperation::DeleteRemoteBranch { request } => {
                TransportResult::DeleteRemoteBranch(DeleteRemoteBranchOutcome {
                    remote_name: request.remote_name,
                    branch_name: request.branch_name,
                    deleted_remote_oid: request.expected_remote_oid.unwrap(),
                    warnings: vec![],
                })
            }
            TransportOperation::Push { request } => TransportResult::Push(PushOutcome {
                remote_name: request.remote_name,
                branch_name: request.branch_name,
                local_oid: ADVANCED_SHA.to_owned(),
                advertised_remote_oid: Some(COMMIT_SHA.to_owned()),
                remote_oid: COMMIT_SHA.to_owned(),
                warnings: vec![],
            }),
            TransportOperation::PushRefspec { request } => {
                TransportResult::PushRefspec(PushOutcome {
                    remote_name: request.remote_name,
                    branch_name: request.destination_branch,
                    local_oid: ADVANCED_SHA.to_owned(),
                    advertised_remote_oid: Some(COMMIT_SHA.to_owned()),
                    remote_oid: COMMIT_SHA.to_owned(),
                    warnings: vec![],
                })
            }
            TransportOperation::Pull { request }
            | TransportOperation::PullAbortingConflicts { request } => {
                let status = match request.policy {
                    PullPolicy::FastForwardOnly => PullStatus::FastForwarded,
                    PullPolicy::Merge => PullStatus::Merged,
                    PullPolicy::Rebase => {
                        self.blocked.notify_one();
                        tokio::select! {
                            () = cancellation.cancelled() => {
                                self.cancelled.fetch_add(1, Ordering::SeqCst);
                                PullStatus::Cancelled
                            }
                            () = self.gate.notified() => PullStatus::Rebased,
                        }
                    }
                };
                TransportResult::Pull(pulled(status))
            }
        }
    }
    async fn read(
        &self,
        operation: ReadOperation,
        cancellation: Cancellation,
    ) -> BackendResult<ReadResult> {
        Ok(match operation {
            ReadOperation::MessageInsightsSample {} => {
                let subject = if self.poison_sample.load(Ordering::SeqCst) {
                    "feat\nInjected: false"
                } else {
                    "feat(editor): keep draft"
                };
                ReadResult::MessageInsightsSample(MessageInsightsSample {
                    bound: SAMPLE_LIMIT,
                    history_complete: true,
                    subjects: vec![subject.to_owned()],
                    staged_paths: vec!["src/editor/composer.rs".to_owned()],
                })
            }
            ReadOperation::CurrentFileHotspots { .. } => {
                ReadResult::FileHotspots(FileHotspots::SnapshotReplaced)
            }
            ReadOperation::Coupling { ref paths }
                if paths.len() == 1
                    && paths.first().is_some_and(|path| path.as_str() == COUPLING_SOURCE) =>
            {
                ReadResult::Coupling(CouplingSample::Ready {
                    window_commits: COUPLING_WINDOW_COMMITS,
                    commits: (0..COUPLING_WINDOW_COMMITS)
                        .map(|index| {
                            if index < COUPLING_SUPPORT {
                                vec![COUPLING_SOURCE.to_owned(), COUPLING_COMPANION.to_owned()]
                            } else {
                                vec![COUPLING_SOURCE.to_owned()]
                            }
                        })
                        .collect(),
                })
            }
            ReadOperation::Coupling { .. } => ReadResult::Coupling(CouplingSample::Ready {
                window_commits: 0,
                commits: vec![vec![CHANGED_FILE.to_owned()]],
            }),
            ReadOperation::CommitIndexStatus { .. } => {
                ReadResult::CommitIndexStatus(HistoryIndexStatus {
                    refs: Vec::new(),
                    snapshot: SNAPSHOT.to_owned(),
                    indexed_count: INDEXED_COUNT,
                    is_complete: true,
                    total_count: Some(INDEXED_COUNT),
                })
            }
            ReadOperation::CommitIndexProgress { snapshot } => {
                self.blocked.notify_one();
                self.gate.notified().await;
                ReadResult::CommitIndexProgress(HistoryIndexStatus {
                    refs: Vec::new(),
                    snapshot,
                    indexed_count: INDEXED_COUNT,
                    is_complete: true,
                    total_count: Some(INDEXED_COUNT),
                })
            }
            ReadOperation::GraphDateMap { snapshot } => {
                self.blocked.notify_one();
                self.gate.notified().await;
                ReadResult::GraphDateMap(GraphDateMap {
                    snapshot,
                    indexed_count: INDEXED_COUNT,
                    earliest_timestamp: 0,
                    latest_timestamp: 0,
                    bins: vec![GraphDateBin { start_timestamp: 0, count: INDEXED_COUNT }],
                })
            }
            ReadOperation::ChangeToken {} => ReadResult::ChangeToken(CHANGE_TOKEN.to_owned()),
            ReadOperation::CommitGraph { .. } => ReadResult::CommitGraph(Arc::new(vec![commit()])),
            ReadOperation::Branches {} | ReadOperation::MergeConflicts {} => {
                ReadResult::Branches(vec![branch()])
            }
            ReadOperation::ResolveMergeBase { .. } => {
                ReadResult::ResolveMergeBase(MERGE_BASE_OID.to_owned())
            }
            ReadOperation::Status {} => ReadResult::Status(status()),
            ReadOperation::Remotes {} => ReadResult::Remotes(vec![RemoteEntry {
                name: REMOTE_NAME.to_owned(),
                sanitized_url: REMOTE_URL.to_owned(),
            }]),
            ReadOperation::Worktrees {} => ReadResult::Worktrees(vec![worktree()]),
            ReadOperation::WorktreeState { .. } => ReadResult::WorktreeState(WorktreeState {
                cleanup_recovery: Vec::new(),
                worktree: Worktree { is_current: true, ..worktree() },
                status: status(),
            }),
            ReadOperation::DiffFiles { .. } => ReadResult::DiffFiles(vec![DiffFileSummary {
                old_path: Some(CHANGED_FILE.to_owned()),
                new_path: Some(CHANGED_FILE.to_owned()),
                status: DiffFileStatus::Modified,
                similarity: None,
                identity: Some("content-id".to_owned()),
            }]),
            ReadOperation::Diff { .. } => ReadResult::Diff(vec![DiffFile {
                context: None,
                context_unavailable_reason: None,
                old_path: Some(CHANGED_FILE.to_owned()),
                new_path: Some(CHANGED_FILE.to_owned()),
                status: DiffFileStatus::Modified,
                binary: false,
                old_blob: None,
                new_blob: None,
                hunks: Vec::new(),
            }]),
            ReadOperation::Stashes {} => {
                self.blocked.notify_one();
                cancellation.cancelled().await;
                self.cancelled.fetch_add(1, Ordering::SeqCst);
                return Err(Error::RemoteTransport { reason: HOST_CANCELLED });
            }
            _ => return Err(Error::RemoteTransport { reason: UNSCRIPTED }),
        })
    }
}

#[derive(Clone, Default)]
struct Scripted(Arc<Script>);
impl ReadHandler for Scripted {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;
    fn session_opened(&self, welcome: &ServerWelcome) -> BackendResult<()> {
        self.0.inner.session_opened(welcome)
    }
    fn session_closed(&self, session: &RemoteSessionId) {
        self.0.inner.session_closed(session);
    }
    fn take_invalidations(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<InvalidationReceiver>> {
        self.0.inner.take_invalidations(welcome)
    }
    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<RepositoryGrants>> {
        self.0.inner.repository_grants(welcome)
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> BackendResult<RemoteGrantId> {
        self.0.inner.resolve_grant(request)
    }
    fn matches_result(&self, _: &Self::Operation, _: &Self::Output) -> bool {
        true
    }
    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> BackendResult<Self::Output> {
        self.0.execute(request.params, cancellation).await
    }
}

fn mutate(operation: MutationOperation) -> BackendResult<MutationResult> {
    match operation {
        MutationOperation::StageFile { path } if path == CHANGED_FILE => {
            Ok(MutationResult::StageFile(()))
        }
        MutationOperation::StageFile { path } if path == OCCUPIED_FILE => Err(occupied()),
        _ => Err(Error::RemoteTransport { reason: UNCONFIRMED }),
    }
}
fn occupied() -> Error {
    Error::WorktreeOccupiedByAgent {
        worktree_path: WORKTREE_PATH.to_owned(),
        owner: OCCUPIED_OWNER.to_owned(),
        task_id: OCCUPIED_TASK.to_owned(),
    }
}
fn signature() -> Signature {
    Signature {
        name: AUTHOR.to_owned(),
        email: AUTHOR_EMAIL.to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    }
}
fn commit() -> CommitNode {
    CommitNode {
        sha: COMMIT_SHA.to_owned(),
        parents: Vec::new(),
        author: signature(),
        committer: signature(),
        summary: SUMMARY.to_owned(),
        body: None,
    }
}
fn branch() -> BranchRef {
    BranchRef {
        name: BRANCH.to_owned(),
        full_name: BRANCH_REF.to_owned(),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: COMMIT_SHA.to_owned(),
        is_head: true,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}
fn status() -> RepositoryStatus {
    RepositoryStatus {
        head: Some(BRANCH.to_owned()),
        head_sha: Some(COMMIT_SHA.to_owned()),
        detached: false,
        merge_state: None,
        entries: Vec::new(),
    }
}
fn worktree() -> Worktree {
    Worktree {
        path: WORKTREE_PATH.to_owned(),
        branch_name: Some(BRANCH.to_owned()),
        head_oid: Some(COMMIT_SHA.to_owned()),
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}
fn lease() -> AgentWorktreeLease {
    AgentWorktreeLease {
        lease_id: LEASE_ID.to_owned(),
        worktree_path: WORKTREE_PATH.to_owned(),
        owner: OCCUPIED_OWNER.to_owned(),
        task_id: OCCUPIED_TASK.to_owned(),
        remaining_ms: LEASE_REMAINING_MS,
        status: AgentLeaseStatus::Active,
    }
}
fn pulled(status: PullStatus) -> PullOutcome {
    PullOutcome {
        branch_name: Some(BRANCH.to_owned()),
        remote_name: Some(REMOTE_NAME.to_owned()),
        upstream_ref: Some(REMOTE_REF.to_owned()),
        previous_oid: Some(COMMIT_SHA.to_owned()),
        target_oid: Some(ADVANCED_SHA.to_owned()),
        head_oid: Some(ADVANCED_SHA.to_owned()),
        status,
        refusal_reason: None,
        rebase: None,
    }
}
fn fetch() -> TransportOperation {
    TransportOperation::Fetch {
        request: FetchRequest {
            remote_name: REMOTE_NAME.to_owned(),
            refspecs: vec![FETCH_REFSPEC.to_owned()],
            prune: false,
            download_tags: false,
        },
    }
}
fn pull(policy: PullPolicy) -> TransportOperation {
    TransportOperation::PullAbortingConflicts { request: PullRequest { policy } }
}
fn rotated(operation: TransportOperation) -> TransportOperation {
    match operation {
        TransportOperation::Fetch { .. } => push(),
        TransportOperation::Pull { .. } | TransportOperation::PullAbortingConflicts { .. } => {
            fetch()
        }
        TransportOperation::Push { .. } => pull(PullPolicy::FastForwardOnly),
        TransportOperation::PushRefspec { .. } => pull(PullPolicy::FastForwardOnly),
        TransportOperation::DeleteRemoteBranch { .. } => push(),
        TransportOperation::UpdateSubmodule { .. } => fetch(),
        TransportOperation::RemoteTip { .. } => fetch(),
    }
}
fn delete_remote() -> TransportOperation {
    TransportOperation::DeleteRemoteBranch {
        request: DeleteRemoteBranchRequest {
            remote_name: REMOTE_NAME.to_owned(),
            branch_name: BRANCH.to_owned(),
            expected_remote_oid: Some(ADVANCED_SHA.to_owned()),
        },
    }
}
fn push() -> TransportOperation {
    TransportOperation::Push {
        request: PushRequest {
            remote_name: REMOTE_NAME.to_owned(),
            branch_name: BRANCH.to_owned(),
            force: false,
        },
    }
}

#[derive(Default)]
struct CountingCredentials(AtomicUsize);
impl git_engine::CredentialSource for CountingCredentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> BackendResult<git_engine::GitCredential> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential { host: request.remote().host().to_owned(), username: None })
    }
}
impl CountingCredentials {
    fn prompts(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}
async fn transported(
    route: Option<RemoteRoute<'_>>,
    endpoint: &str,
    operation: TransportOperation,
    credentials: &Arc<CountingCredentials>,
    job: Option<JobId>,
) -> Result<TransportResult, IpcError> {
    let credentials: Arc<dyn git_engine::RepositoryCredentials> =
        Arc::new(CountingRepositories(Arc::clone(credentials)));
    run_repository_transport(route, endpoint.to_owned(), operation, credentials, job).await
}
struct CountingRepositories(Arc<CountingCredentials>);
impl git_engine::RepositoryCredentials for CountingRepositories {
    fn for_repository(
        &self,
        _repository: &std::path::Path,
    ) -> Arc<dyn git_engine::CredentialSource> {
        self.0.clone()
    }
}
fn unknown_outcome() -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: OUTCOME_UNKNOWN.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    }
}
fn unknown_phase() -> JobPhase {
    JobPhase::Failed { detail: OUTCOME_UNKNOWN.to_owned(), code: None }
}
fn refusal<T>(result: BackendResult<T>) -> IpcError {
    match result {
        Err(error) => IpcError::from(error),
        Ok(_) => panic!("expected a refusal"),
    }
}
async fn host_cancels(script: &Script, expected: usize) {
    tokio::time::timeout(WAIT, async {
        while script.cancelled.load(Ordering::SeqCst) < expected {
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(script.cancelled.load(Ordering::SeqCst), expected, "expected vs actual cancels");
}

fn job_id(query_key: &str, sequence: u32) -> JobId {
    JobId { query_key: query_key.to_owned(), sequence }
}
fn transport_error(reason: &'static str) -> IpcError {
    IpcError::from(Error::RemoteTransport { reason })
}
fn validation_error(reason: &str) -> IpcError {
    IpcError::from(Error::Validation { reason: reason.to_owned() })
}
fn cancelled_error(job: &JobId, reason: JobCancellationReason) -> IpcError {
    IpcError::from(Error::JobCancelled {
        query_key: job.query_key.clone(),
        sequence: job.sequence,
        reason: format!("{reason:?}"),
        cause: reason.into(),
    })
}
fn cancelled_phase(reason: JobCancellationReason) -> JobPhase {
    JobPhase::Cancelled { reason, point: JobCancellationPoint::ReadCheckpoint }
}
fn assert_capacity<T: std::fmt::Debug>(result: Result<T, IpcError>) {
    let error = result.unwrap_err();
    let busy = IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: HOST_BUSY.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    };
    let expected = [transport_error(SLOTS_EXHAUSTED), transport_error(BYTES_EXHAUSTED), busy];
    assert!(expected.contains(&error), "expected a capacity refusal, got {error:?}");
}
async fn dispatched(
    route: Option<RemoteRoute<'_>>,
    endpoint: &str,
    operation: ReadOperation,
) -> Result<ReadResult, IpcError> {
    run_repository_read(route, endpoint.to_owned(), operation, ReadServices::default(), None).await
}
async fn staged(
    route: Option<RemoteRoute<'_>>,
    endpoint: &str,
    path: &str,
    job: Option<JobId>,
) -> Result<MutationResult, IpcError> {
    let operation = MutationOperation::StageFile { path: path.to_owned() };
    run_repository_mutation(route, endpoint.to_owned(), operation, job).await
}

async fn register(
    service: &RemoteConnectionService,
    windows: &RemoteWindowRegistry,
    label: &str,
) -> RegisteredRemoteWindow {
    let window = service.insert(service.scope(label.to_owned(), service_window())).await.unwrap();
    windows.insert(label.to_owned(), window.clone()).unwrap();
    window
}
async fn connect(
    service: &RemoteConnectionService,
    window: &RegisteredRemoteWindow,
    release: &Notify,
) -> String {
    release.notify_one();
    let intent = decode_remote_connect_intent(INTENT).unwrap();
    let catalog = service.connect(window, intent).await.unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    catalog.repositories()[0].endpoint().to_owned()
}

struct Harness {
    registry: Arc<RemoteConnections>,
    service: RemoteConnectionService,
    windows: RemoteWindowRegistry,
    main: RegisteredRemoteWindow,
    endpoint: String,
    scripts: Vec<Scripted>,
    fixtures: Vec<ServiceFixture>,
    release: Arc<Notify>,
    _app_data: tempfile::TempDir,
}
impl Harness {
    async fn new(sessions: usize) -> Self {
        let (app_data, registry) = isolated_arc_registry();
        let release = Arc::new(Notify::new());
        let scripts: Vec<Scripted> = (0..sessions).map(|_| Scripted::default()).collect();
        assert_eq!(scripts.len(), sessions);
        let (connector, fixtures) = service_connector_with(
            Arc::clone(&registry),
            scripts.clone(),
            Arc::new(Notify::new()),
            Arc::clone(&release),
            0,
        )
        .await;
        assert_eq!(fixtures.len(), sessions);
        let service = RemoteConnectionService::with_connector(
            Handle::current(),
            Arc::clone(&registry),
            connector,
        );
        let windows = RemoteWindowRegistry::default();
        let main = register(&service, &windows, MAIN).await;
        let endpoint = connect(&service, &main, &release).await;
        Self {
            registry,
            service,
            windows,
            main,
            endpoint,
            scripts,
            fixtures,
            release,
            _app_data: app_data,
        }
    }
    fn route<'a>(&'a self, label: &'a str) -> Option<RemoteRoute<'a>> {
        Some(RemoteRoute::labelled(label, &self.service, &self.windows))
    }
    fn observed(&self, session: usize) -> Vec<&'static str> {
        self.scripts[session].0.observed()
    }
    async fn finish(self) {
        self.service.shutdown().await.unwrap();
        for fixture in self.fixtures {
            fixture.joined().await;
        }
    }
}

#[tokio::test]
async fn desktop_flow_start_uses_saved_builtin_version_two_and_preserves_endpoint() {
    let harness = Harness::new(1).await;
    let app = tauri::test::mock_app();
    let window = tauri::WindowBuilder::new(&app, MAIN).build().unwrap();
    let windows = RemoteWindowRegistry::default();
    windows.insert(MAIN.to_owned(), harness.main.clone()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_peer_sql_store(directory.path()).unwrap());
    workspace_runtime::flows::ensure_builtin(&store).await.unwrap();
    let mut definition = workspace_runtime::flows::built_in_definition();
    definition.name = "Locally saved built-in version two".to_owned();
    store.save_flow_draft(definition.clone()).await.unwrap();
    let saved = store
        .save_flow_version(definition.id.clone(), workspace_runtime::flows::validate)
        .await
        .unwrap();
    assert_eq!(saved.number, FLOW_SECOND_VERSION);
    let leases = Arc::new(
        agents::LeaseService::new(FLOW_TEST_WORKERS, Arc::new(agents::SystemLeaseClock)).unwrap(),
    );
    let services = Arc::new(
        workspace_runtime::agent_runs::RunServices::new(
            crate::ipc::dispatch::repository_scope_handle(),
            Arc::clone(&store),
            workspace_runtime::jobs::GitScheduler::new(Default::default()).unwrap(),
            leases,
            workspace_runtime::agent_runs::DEFAULT_RUN_CAPACITY,
            workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    assert!(app.manage(harness.service.clone()));
    assert!(app.manage(windows));
    assert!(app.manage(store));
    assert!(app.manage(services));
    let package = FlowPackage {
        repository_path: harness.endpoint.clone(),
        title: SUMMARY.to_owned(),
        brief: SUMMARY.to_owned(),
        target_branch: BRANCH.to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let execution = crate::flow_commands::start_flow_execution_with_window(
        workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
        FLOW_SECOND_VERSION,
        package.clone(),
        app.state::<Arc<store::SqlStore>>(),
        app.state::<Arc<workspace_runtime::agent_runs::RunServices>>(),
        window.clone(),
    )
    .await
    .unwrap();
    assert_eq!(execution.package.repository_path, harness.endpoint);
    assert_eq!(execution.version, FLOW_SECOND_VERSION);
    assert_eq!(execution.definition, saved.definition);
    assert_eq!(harness.observed(0).len(), 1);
    assert_eq!(harness.observed(0), vec![FLOW_COMMAND]);
    *harness.scripts[0].0.flow_repository_override.lock().unwrap() =
        Some(OTHER_FLOW_REPOSITORY_PATH.to_owned());
    let mismatch = crate::flow_commands::start_flow_execution_with_window(
        workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
        FLOW_SECOND_VERSION,
        package,
        app.state::<Arc<store::SqlStore>>(),
        app.state::<Arc<workspace_runtime::agent_runs::RunServices>>(),
        window,
    )
    .await
    .unwrap_err();
    assert_eq!(mismatch, transport_error(RESULT_MISMATCH));
    assert_eq!(harness.observed(0).len(), 2);
    harness.finish().await;
}

#[tokio::test]
async fn desktop_route_analyzes_poisoned_remote_sample_locally() {
    let harness = Harness::new(1).await;
    let operation = ReadOperation::MessageInsights { message: Some("plain subject".to_owned()) };
    let report = read(harness.route(MAIN), &harness.endpoint, operation.clone())
        .await
        .unwrap()
        .into_message_insights()
        .unwrap();
    let mut local_status = status();
    local_status.entries.push(shared_types::StatusEntry {
        path: "src/editor/composer.rs".to_owned(),
        orig_path: None,
        index_status: shared_types::WorkingTreeStatus::Modified,
        worktree_status: shared_types::WorkingTreeStatus::Unmodified,
    });
    let mut local_commit = commit();
    local_commit.summary = "feat(editor): keep draft".to_owned();
    let mut expected =
        analyze(std::slice::from_ref(&local_commit), &local_status, Some("plain subject"));
    expected.history_complete = true;
    assert_eq!(serde_json::to_value(&report).unwrap(), serde_json::to_value(expected).unwrap());
    assert_eq!(report.suggested_scope.as_deref(), Some("editor"));
    assert_eq!(report.warnings, vec![MessageWarning::ExpectedConventional]);
    harness.scripts[0].0.poison_sample.store(true, Ordering::SeqCst);
    let report = read(harness.route(MAIN), &harness.endpoint, operation)
        .await
        .unwrap()
        .into_message_insights()
        .unwrap();
    local_commit.summary = "feat\nInjected: false".to_owned();
    let mut expected = analyze(&[local_commit], &local_status, Some("plain subject"));
    expected.history_complete = true;
    assert_eq!(serde_json::to_value(&report).unwrap(), serde_json::to_value(expected).unwrap());
    assert_eq!(report.suggested_type, None);
    let observed = harness.observed(0);
    assert!(!observed.is_empty());
    assert_eq!(observed.len(), SAMPLED_INSIGHT_READ_COUNT);
    assert_eq!(observed, ["get_message_insights"; SAMPLED_INSIGHT_READ_COUNT]);
    harness.finish().await;
}

#[tokio::test]
async fn remote_hotspot_read_preserves_the_typed_replacement_state() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let result =
        read(route, harness.endpoint.as_str(), ReadOperation::CurrentFileHotspots { since: 0 })
            .await
            .expect("remote hotspot state")
            .into_file_hotspots()
            .expect("hotspot result");
    assert_eq!(result, FileHotspots::SnapshotReplaced);
    let observed = harness.observed(0);
    assert!(!observed.is_empty());
    assert_eq!(observed, ["get_file_hotspots"]);
    harness.finish().await;
}

#[tokio::test]
async fn registered_window_completes_the_initial_remote_open_path() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    let operation = ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false };
    let index = read(route, endpoint, operation).await.unwrap();
    assert_eq!(index.into_commit_index_status().unwrap().snapshot, SNAPSHOT);
    let token = dispatched(route, endpoint, ReadOperation::ChangeToken {}).await.unwrap();
    assert_eq!(token.into_change_token().unwrap(), CHANGE_TOKEN);
    let operation = ReadOperation::CommitGraph { seed_filter: None };
    let graph = dispatched(route, endpoint, operation).await.unwrap().into_commit_graph().unwrap();
    assert_eq!(graph.len(), 1);
    assert_eq!(graph[0].sha, COMMIT_SHA);
    let branches = dispatched(route, endpoint, ReadOperation::Branches {}).await.unwrap();
    assert_eq!(branches.into_branches().unwrap().len(), 1);
    let status = dispatched(route, endpoint, ReadOperation::Status {}).await.unwrap();
    assert_eq!(status.into_status().unwrap().head_sha.as_deref(), Some(COMMIT_SHA));
    let remotes = dispatched(route, endpoint, ReadOperation::Remotes {}).await.unwrap();
    let remotes = remotes.into_list_remotes().unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, REMOTE_NAME);
    let worktrees = dispatched(route, endpoint, ReadOperation::Worktrees {}).await.unwrap();
    assert_eq!(worktrees.into_list_worktrees().unwrap().len(), 1);
    let operation = ReadOperation::WorktreeState { worktree_path: WORKTREE_PATH.to_owned() };
    let state = dispatched(route, endpoint, operation).await.unwrap();
    assert!(state.into_get_worktree_state().unwrap().worktree.is_current);
    let operation =
        ReadOperation::DiffFiles { target: DiffTarget::WorkdirToIndex, tracked_only: false };
    let files = dispatched(route, endpoint, operation).await.unwrap().into_diff_files().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].status, DiffFileStatus::Modified);
    let operation = ReadOperation::ResolveMergeBase {
        base_sha: COMMIT_SHA.to_owned(),
        head_sha: COMMIT_SHA.to_owned(),
    };
    let merge_base = dispatched(route, endpoint, operation).await.unwrap();
    assert_eq!(merge_base.into_resolve_merge_base().unwrap(), MERGE_BASE_OID);
    let operation = ReadOperation::Diff { target: DiffTarget::WorkdirToIndex };
    let diff = dispatched(route, endpoint, operation).await.unwrap().into_diff().unwrap();
    assert_eq!(diff.len(), 1);
    let leases = list_leases(route, endpoint).await.unwrap();
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].lease_id, LEASE_ID);

    let observed = harness.observed(0);
    assert_eq!(observed.len(), OPEN_PATH.len(), "expected vs actual host commands");
    assert_eq!(observed, OPEN_PATH);

    let error = dispatched(route, endpoint, ReadOperation::MergeConflicts {}).await.unwrap_err();
    assert_eq!(error, transport_error(RESULT_MISMATCH));
    let classified = crate::repository_insights_commands::unavailable_activity_read(Err(error))
        .expect_err("mismatched remote result must remain an activity error");
    assert_eq!(classified.code, IpcErrorCode::Transport);
    let job = job_id(MISMATCH_KEY, 1);
    let operation = ReadOperation::MergeConflicts {};
    let error = read_job(route, endpoint, operation, Some(job.clone())).await.unwrap_err();
    assert_eq!(error, transport_error(RESULT_MISMATCH));
    let classified = crate::repository_insights_commands::validate_coupling_read(Err(error), &[])
        .expect_err("mismatched remote result must remain a coupling error");
    assert_eq!(classified.code, IpcErrorCode::Transport);
    let progress = poll_job(route, &job).unwrap();
    assert!(matches!(progress.phase, JobPhase::Failed { .. }), "{:?}", progress.phase);
    assert_eq!(harness.observed(0).len(), OPEN_PATH.len() + 2);
    harness.finish().await;
}

#[tokio::test]
async fn remote_coupling_rejects_sample_exceeding_window_bound() {
    let harness = Harness::new(1).await;
    let operation = ReadOperation::Coupling { paths: vec![CHANGED_FILE.to_owned()] };
    let error = dispatched(harness.route(MAIN), &harness.endpoint, operation).await.unwrap_err();
    assert_eq!(error, validation_error(INVALID_READ_RESPONSE));
    harness.finish().await;
}

#[tokio::test]
async fn remote_coupling_computes_warning_from_raw_sample() {
    let harness = Harness::new(1).await;
    let selected = vec![COUPLING_SOURCE.to_owned()];
    let operation = ReadOperation::Coupling { paths: selected.clone() };
    let result = dispatched(harness.route(MAIN), &harness.endpoint, operation).await.unwrap();
    let CouplingReport::Ready { observed_paths, relations, missing, .. } =
        result.coupling_report(&selected).expect("coupling report")
    else {
        panic!("expected ready coupling report");
    };
    assert!(!observed_paths.is_empty());
    assert_eq!(observed_paths, selected);
    assert_eq!(relations.len(), 1);
    assert_eq!(missing, relations);
    assert_eq!(missing[0].companion, COUPLING_COMPANION);
    harness.finish().await;
}

#[tokio::test]
async fn background_graph_and_worktree_reads_carry_their_lane_to_the_remote_host() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.clone();
    let graph = run_repository_read_in_lane(
        route,
        endpoint.clone(),
        ReadOperation::CommitGraph { seed_filter: None },
        ReadServices::default(),
        None,
        JobLane::Background,
    )
    .await
    .unwrap();
    assert_eq!(graph.into_commit_graph().unwrap().len(), 1);
    let state = run_repository_read_in_lane(
        route,
        endpoint,
        ReadOperation::WorktreeState { worktree_path: WORKTREE_PATH.to_owned() },
        ReadServices::default(),
        None,
        JobLane::Background,
    )
    .await
    .unwrap();
    assert!(state.into_get_worktree_state().unwrap().worktree.is_current);
    assert_eq!(harness.scripts[0].0.lanes(), [JobLane::Background; BACKGROUND_REMOTE_READ_COUNT]);
    assert_eq!(harness.observed(0), [GRAPH_COMMAND, WORKTREE_STATE_COMMAND]);
    harness.finish().await;
}

#[tokio::test]
async fn remote_mutations_preserve_typed_refusals_and_unknown_outcomes() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    let result = staged(route, endpoint, CHANGED_FILE, None).await.unwrap();
    result.into_stage_file().unwrap();
    let error = staged(route, endpoint, OCCUPIED_FILE, None).await.unwrap_err();
    assert_eq!(error, IpcError::from(occupied()));
    let error = staged(route, endpoint, UNCONFIRMED_FILE, None).await.unwrap_err();
    let unknown = IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: OUTCOME_UNKNOWN.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    };
    assert_eq!(error, unknown);
    let job = Some(job_id(MUTATION_KEY, 1));
    let error = staged(route, endpoint, CHANGED_FILE, job).await.unwrap_err();
    assert_eq!(error, validation_error(MUTATION_JOB));

    let observed = harness.observed(0);
    assert_eq!(observed, [STAGE_COMMAND; 3], "expected vs actual host mutations");
    harness.finish().await;
}

#[tokio::test]
async fn unknown_foreign_and_unrouted_windows_are_refused_without_local_fallback() {
    let harness = Harness::new(1).await;
    register(&harness.service, &harness.windows, SIDE).await;
    let endpoint = harness.endpoint.as_str();
    let refusals = [
        (
            harness.route(GHOST),
            IpcError::from(Error::RemoteSessionUnavailable),
            transport_error(WINDOW_UNREGISTERED),
        ),
        (
            harness.route(SIDE),
            IpcError::from(Error::RepositoryNotInSession { path: None }),
            IpcError::from(Error::RepositoryNotInSession { path: None }),
        ),
        (
            None,
            IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }),
            IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }),
        ),
    ];
    assert_eq!(refusals.len(), 3);
    for (route, read_expected, mutation_expected) in &refusals {
        let error = dispatched(*route, endpoint, ReadOperation::Branches {}).await.unwrap_err();
        assert_eq!(&error, read_expected);
        let error = staged(*route, endpoint, CHANGED_FILE, None).await.unwrap_err();
        assert_eq!(&error, mutation_expected);
    }
    assert!(harness.observed(0).is_empty(), "{:?}", harness.observed(0));

    let parsed = shared_types::endpoint::parse_repository_endpoint(endpoint).unwrap();
    let shared_types::RepositoryEndpoint::Remote { port, path, .. } = parsed else {
        panic!("fixture endpoint must be remote")
    };
    let different_host = shared_types::endpoint::repository_endpoint_uri(
        &shared_types::RepositoryEndpoint::Remote {
            host: OUT_OF_SCOPE_HOST.to_owned(),
            port,
            path,
        },
    )
    .unwrap();
    assert_ne!(different_host, endpoint);
    let denied = dispatched(harness.route(MAIN), &different_host, ReadOperation::Branches {})
        .await
        .expect_err("another host has no active grant");
    assert_eq!(denied.code, IpcErrorCode::RepositoryNotInSession);
    let denied = list_leases(harness.route(MAIN), &different_host)
        .await
        .expect_err("lease listing requires a grant");
    assert_eq!(denied.code, IpcErrorCode::RepositoryNotInSession);
    let denied = list_worker_profiles(harness.route(MAIN), &different_host)
        .await
        .expect_err("worker listing requires a grant");
    assert_eq!(denied.code, IpcErrorCode::RepositoryNotInSession);
    assert!(harness.observed(0).is_empty(), "{:?}", harness.observed(0));

    let local = tempfile::NamedTempFile::new().unwrap();
    let local = local.path().to_str().unwrap().to_owned();
    let error = dispatched(harness.route(MAIN), &local, ReadOperation::Branches {}).await;
    assert!(matches!(error.unwrap_err().code, IpcErrorCode::RepositoryNotInSession));
    assert!(harness.observed(0).is_empty(), "{:?}", harness.observed(0));

    let route = harness.route(MAIN);
    let branches = dispatched(route, endpoint, ReadOperation::Branches {}).await.unwrap();
    assert_eq!(branches.into_branches().unwrap().len(), 1);
    assert_eq!(harness.observed(0), [BRANCHES_COMMAND]);
    harness.finish().await;
}

#[tokio::test]
async fn closed_and_replaced_sessions_fence_pending_and_stale_requests() {
    let harness = Harness::new(2).await;
    let route = harness.route(MAIN);
    let old = harness.endpoint.clone();
    let job = job_id(CLOSED_KEY, 1);
    let result = {
        let pending = read_job(route, &old, ReadOperation::Stashes {}, Some(job.clone()));
        tokio::pin!(pending);
        tokio::select! {
            () = harness.scripts[0].0.blocked.notified() => {}
            result = &mut pending => panic!("blocking read finished before the host: {result:?}"),
        }
        let (closed, result) = tokio::join!(harness.service.close_window(&harness.main), pending);
        closed.unwrap();
        result
    };
    let shutdown = JobCancellationReason::SchedulerShutdown;
    assert_eq!(result.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
    assert_eq!(poll_job(route, &job).unwrap().phase, cancelled_phase(shutdown));
    let error = dispatched(route, &old, ReadOperation::Branches {}).await.unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
    let activity = crate::repository_insights_commands::unavailable_activity_read(Err(error))
        .expect("closed session must be unavailable");
    assert!(matches!(
        activity,
        shared_types::repository_insights::RepositoryActivity::Unavailable {
            reason: shared_types::repository_insights::ActivityUnavailableReason::RemoteSession,
        }
    ));
    let never_granted = old.replace(FIXTURE_GRANT, OUT_OF_SCOPE_GRANT);
    let error = dispatched(route, &never_granted, ReadOperation::Branches {}).await.unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let error = staged(route, &old, CHANGED_FILE, None).await.unwrap_err();
    assert_eq!(error, IpcError::from(Error::RemoteSessionUnavailable));

    let released = harness.windows.take_for_release(MAIN).unwrap();
    assert!(released.is_some(), "reload must release the closed window before replacing it");
    let replacement = register(&harness.service, &harness.windows, MAIN).await;
    let endpoint = connect(&harness.service, &replacement, &harness.release).await;
    assert_ne!(endpoint, old);
    let route = harness.route(MAIN);
    let error = dispatched(route, &old, ReadOperation::Branches {}).await.unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let operation = ReadOperation::CommitGraph { seed_filter: None };
    let graph = dispatched(route, &endpoint, operation).await.unwrap().into_commit_graph().unwrap();
    assert_eq!(graph.len(), 1);

    assert_eq!(harness.observed(0), [STASHES_COMMAND]);
    assert_eq!(harness.observed(1), [GRAPH_COMMAND]);
    harness.finish().await;
}

#[tokio::test]
async fn retired_session_reconnects_on_the_same_window_and_preserves_grant_history() {
    let harness = Harness::new(2).await;
    let old = harness.endpoint.clone();
    let session = recover(&harness.registry.state).endpoints[&old].session.clone();
    session.request_stop();
    tokio::time::timeout(WAIT, async {
        while session.alive.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let endpoint = connect(&harness.service, &harness.main, &harness.release).await;
    assert_ne!(endpoint, old);
    let route = harness.route(MAIN);
    let error = dispatched(route, &old, ReadOperation::Branches {}).await.unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
    let current = dispatched(route, &endpoint, ReadOperation::Branches {}).await.unwrap();
    assert_eq!(current.into_branches().unwrap().len(), 1);
    harness.finish().await;
}

#[tokio::test]
async fn supervisor_retirement_fences_a_pending_read() {
    let harness = Harness::new(1).await;
    {
        let route = harness.route(MAIN);
        let endpoint = harness.endpoint.as_str();
        let script = &harness.scripts[0].0;
        let pending = read(
            route,
            endpoint,
            ReadOperation::CommitIndexProgress { snapshot: SNAPSHOT.to_owned() },
        );
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("read finished before the host: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
        session.request_stop();
        let error = tokio::time::timeout(WAIT, pending).await.unwrap().unwrap_err();
        assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
    }
    harness.service.shutdown().await.unwrap();
    for fixture in harness.fixtures {
        let joined = fixture.joined_result().await;
        assert!(joined.is_ok(), "{joined:?}");
    }
    harness.scripts[0].0.gate.notify_one();
}

#[tokio::test]
async fn registry_shutdown_fences_a_granted_read_and_refuses_an_unknown_endpoint() {
    let harness = Harness::new(1).await;
    {
        let route = harness.route(MAIN);
        let endpoint = harness.endpoint.as_str();
        let pending = read(route, endpoint, ReadOperation::Stashes {});
        tokio::pin!(pending);
        tokio::select! {
            () = harness.scripts[0].0.blocked.notified() => {}
            result = &mut pending => panic!("read finished before shutdown: {result:?}"),
        }
        let (closed, result) = tokio::join!(harness.registry.shutdown(), pending);
        closed.unwrap();
        assert_eq!(result.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        let error = read(route, endpoint, ReadOperation::Branches {}).await.unwrap_err();
        assert_eq!(error, IpcError::from(Error::RemotePeerClosed));
        let unknown = read(route, "remote://unknown/repository", ReadOperation::Branches {})
            .await
            .unwrap_err();
        assert_eq!(unknown, IpcError::from(Error::RepositoryNotInSession { path: None }));
    }
    harness.finish().await;
}

#[tokio::test]
async fn replacement_connection_keeps_retired_grants_unavailable_to_the_original_owner() {
    let harness = Harness::new(2).await;
    {
        let route = harness.route(MAIN);
        let old = harness.endpoint.clone();
        let pending = read(route, &old, ReadOperation::Stashes {});
        tokio::pin!(pending);
        tokio::select! {
            () = harness.scripts[0].0.blocked.notified() => {}
            result = &mut pending => panic!("read finished before retirement: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[&old].session.clone();
        retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
            .unwrap();
        session.request_stop();
        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        let replacement = connect(&harness.service, &harness.main, &harness.release).await;
        assert_ne!(replacement, old);
        let stale = read(route, &old, ReadOperation::Branches {}).await.unwrap_err();
        assert_eq!(stale, IpcError::from(Error::RemotePeerClosed));
        let current = read(route, &replacement, ReadOperation::Branches {}).await.unwrap();
        assert_eq!(current.into_branches().unwrap().len(), 1);
        assert_eq!(harness.observed(0), [STASHES_COMMAND]);
        assert_eq!(harness.observed(1), [BRANCHES_COMMAND]);
    }
    harness.finish().await;
}

#[tokio::test]
async fn cancelled_pending_reads_release_client_capacity_beyond_the_slot_count() {
    let harness = Harness::new(1).await;
    let script = &harness.scripts[0].0;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let cycles = TransportLimits::default().pending + 1;
    let user = JobCancellationReason::RequestedByUser;
    let mut sequence = 0;
    for _ in 0..cycles {
        let job = tokio::time::timeout(WAIT, async {
            loop {
                sequence += 1;
                let job = job_id(CANCEL_KEY, sequence);
                let operation = ReadOperation::Stashes {};
                let pending = read_job(route, endpoint, operation, Some(job.clone()));
                tokio::pin!(pending);
                tokio::select! {
                    () = script.blocked.notified() => {
                        let request = JobCancelRequest { job: job.clone(), reason: user };
                        assert_eq!(cancel_job(route, &request).unwrap().phase, JobPhase::Running);
                        assert_eq!(pending.await.unwrap_err(), cancelled_error(&job, user));
                        return job;
                    }
                    result = &mut pending => assert_capacity(result),
                }
                tokio::time::sleep(RETRY).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(poll_job(route, &job).unwrap().phase, cancelled_phase(user));
    }

    tokio::time::timeout(WAIT, async {
        while script.cancelled.load(Ordering::SeqCst) < cycles {
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(script.cancelled.load(Ordering::SeqCst), cycles, "expected vs actual cancels");
    let entered = harness.observed(0).into_iter().filter(|name| *name == STASHES_COMMAND);
    assert_eq!(entered.count(), cycles, "expected vs actual host reads");

    let branches = tokio::time::timeout(WAIT, async {
        loop {
            match dispatched(route, endpoint, ReadOperation::Branches {}).await {
                Ok(result) => return result,
                Err(error) => assert_capacity::<ReadResult>(Err(error)),
            }
            tokio::time::sleep(RETRY).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(branches.into_branches().unwrap().len(), 1);
    harness.finish().await;
}

#[tokio::test]
async fn window_owned_job_ids_require_explicit_cancellation_and_fence_foreign_windows() {
    let harness = Harness::new(1).await;
    register(&harness.service, &harness.windows, SIDE).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();

    let first = job_id(SUPERSEDE_KEY, 2);
    let newer = job_id(SUPERSEDE_KEY, 3);
    let requested = JobCancellationReason::RequestedByUser;
    {
        let pending = read_job(route, endpoint, ReadOperation::Stashes {}, Some(first.clone()));
        tokio::pin!(pending);
        tokio::select! {
            () = harness.scripts[0].0.blocked.notified() => {}
            result = &mut pending => panic!("blocking read finished before the host: {result:?}"),
        }
        let operation = ReadOperation::Branches {};
        let branches = read_job(route, endpoint, operation, Some(newer.clone())).await.unwrap();
        assert_eq!(branches.into_branches().unwrap().len(), 1);
        assert_eq!(poll_job(route, &first).unwrap().phase, JobPhase::Running);
        cancel_job(route, &JobCancelRequest { job: first.clone(), reason: requested }).unwrap();
        assert_eq!(pending.await.unwrap_err(), cancelled_error(&first, requested));
    }
    assert_eq!(poll_job(route, &first).unwrap().phase, cancelled_phase(requested));
    assert_eq!(poll_job(route, &newer).unwrap().phase, JobPhase::Succeeded);
    let stale = Some(job_id(SUPERSEDE_KEY, 1));
    let error = read_job(route, endpoint, ReadOperation::Branches {}, stale).await.unwrap_err();
    assert_eq!(
        error,
        cancelled_error(&job_id(SUPERSEDE_KEY, 1), JobCancellationReason::SupersededByNewerRequest)
    );
    let repeated = Some(newer.clone());
    let error = read_job(route, endpoint, ReadOperation::Branches {}, repeated).await.unwrap_err();
    assert_eq!(error, validation_error(DUPLICATE_JOB));

    let user = JobCancellationReason::RequestedByUser;
    let request = JobCancelRequest { job: newer.clone(), reason: user };
    for label in [SIDE, GHOST] {
        let foreign = harness.route(label);
        assert_eq!(poll_job(foreign, &newer).unwrap_err(), transport_error(FOREIGN_JOB));
        assert_eq!(cancel_job(foreign, &request).unwrap_err(), transport_error(FOREIGN_JOB));
    }
    let request = JobCancelRequest {
        job: newer.clone(),
        reason: JobCancellationReason::SupersededByNewerRequest,
    };
    assert_eq!(cancel_job(route, &request).unwrap_err(), validation_error(USER_CANCEL_ONLY));

    match reserve_local(route, Some(&newer)) {
        Err(error) => assert_eq!(IpcError::from(error), validation_error(REMOTE_COLLISION)),
        Ok(_) => panic!("a remote job identity must refuse a local reservation"),
    }
    let local = job_id(LOCAL_KEY, 1);
    let reservation = match reserve_local(route, Some(&local)) {
        Ok(Some(reservation)) => reservation,
        Ok(None) => panic!("a routed local job must be reserved"),
        Err(error) => panic!("local reservation refused: {error}"),
    };
    let held = Some(local.clone());
    let error = read_job(route, endpoint, ReadOperation::Branches {}, held).await.unwrap_err();
    assert_eq!(error, validation_error(LOCAL_COLLISION));
    drop(reservation);
    let released = Some(local);
    let branches = read_job(route, endpoint, ReadOperation::Branches {}, released).await.unwrap();
    assert_eq!(branches.into_branches().unwrap().len(), 1);

    let observed = harness.observed(0);
    assert_eq!(observed, [STASHES_COMMAND, BRANCHES_COMMAND, BRANCHES_COMMAND]);
    harness.finish().await;
}

#[test]
fn read_job_table_saturates_at_capacity_and_evicts_only_terminal_jobs() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let registered: Vec<JobId> = (0..READ_JOB_CAPACITY)
        .map(|index| job_id(&format!("{SATURATION_KEY}:{index}"), 1))
        .collect();
    assert_eq!(registered.len(), READ_JOB_CAPACITY);
    let registrations: Vec<_> = registered
        .iter()
        .map(|job| jobs.register(job, &owner, Weak::new(), false, JobKind::Read).unwrap().1)
        .collect();
    assert_eq!(registrations.len(), READ_JOB_CAPACITY);
    let overflow = job_id(OVERFLOW_KEY, 1);
    let Err(error) = jobs.register(&overflow, &owner, Weak::new(), false, JobKind::Read) else {
        panic!("a full job table must refuse registration");
    };
    let capacity = u32::try_from(READ_JOB_CAPACITY).unwrap();
    let saturated = Error::SchedulerSaturated { queued: capacity, capacity };
    assert_eq!(IpcError::from(error), IpcError::from(saturated));

    jobs.complete(&registered[0], registrations[0], true, None).unwrap();
    jobs.register(&overflow, &owner, Weak::new(), false, JobKind::Read).unwrap();
    assert!(jobs.poll(&registered[0], Some(&owner)).unwrap().is_none());
    let progress = jobs.poll(&overflow, Some(&owner)).unwrap().unwrap();
    assert_eq!(progress.phase, JobPhase::Running);
    let running = registered.iter().skip(1).filter(|job| {
        jobs.poll(job, Some(&owner)).unwrap().is_some_and(|p| p.phase == JobPhase::Running)
    });
    assert_eq!(running.count(), READ_JOB_CAPACITY - 1);
}

#[test]
fn evicted_remote_job_keeps_its_sequence_watermark() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let completed = job_id(EVICTED_SEQUENCE_KEY, 2);
    let (_, completed_registration) =
        jobs.register(&completed, &owner, Weak::new(), false, JobKind::Read).unwrap();
    jobs.complete(&completed, completed_registration, true, None).unwrap();

    let fillers: Vec<JobId> = (0..READ_JOB_CAPACITY - 1)
        .map(|index| job_id(&format!("{EVICTED_SEQUENCE_KEY}:{index}"), 1))
        .collect();
    assert!(!fillers.is_empty());
    let registrations: Vec<_> = fillers
        .iter()
        .map(|job| jobs.register(job, &owner, Weak::new(), false, JobKind::Read).unwrap().1)
        .collect();
    jobs.complete(&fillers[0], registrations[0], true, None).unwrap();
    assert!(!jobs.jobs.is_empty());
    assert_eq!(jobs.jobs.len(), READ_JOB_CAPACITY);

    let evictor = job_id(&format!("{EVICTED_SEQUENCE_KEY}:evictor"), 1);
    jobs.register(&evictor, &owner, Weak::new(), false, JobKind::Read).unwrap();
    assert!(jobs.poll(&completed, Some(&owner)).unwrap().is_none());

    let stale = job_id(EVICTED_SEQUENCE_KEY, 1);
    let result = jobs.register(&stale, &owner, Weak::new(), false, JobKind::Read);
    assert!(matches!(
        result,
        Err(Error::JobCancelled {
            cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
            ..
        })
    ));
}

#[test]
fn stale_remote_transport_watermark_is_a_visible_refusal() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let previous = job_id(PULL_KEY, 2);
    jobs.sequences.insert(previous.query_key.clone(), previous.sequence);
    let stale = job_id(PULL_KEY, 1);
    let transport = jobs.register(&stale, &owner, Weak::new(), false, JobKind::Transport);
    assert_eq!(refusal(transport), validation_error(STALE_TRANSPORT_SEQUENCE));
    let read = jobs.register(&stale, &owner, Weak::new(), false, JobKind::Read);
    assert_eq!(
        refusal(read),
        cancelled_error(&stale, JobCancellationReason::SupersededByNewerRequest)
    );
}

#[test]
fn evicted_caller_sequence_does_not_reject_an_unrelated_query_key() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let population = READ_SEQUENCE_CAPACITY * 2 + 1;
    let mut admitted = 0;
    for index in 0..population {
        let sequence = if index == 0 { u32::MAX } else { u32::try_from(index).unwrap() };
        let job = job_id(&format!("{EVICTED_SEQUENCE_KEY}:bounded:{index}"), sequence);
        let (_, registration) =
            jobs.register(&job, &owner, Weak::new(), false, JobKind::Read).unwrap();
        jobs.complete(&job, registration, true, None).unwrap();
        admitted += 1;
    }
    assert_eq!(admitted, population);
    assert!(admitted > READ_SEQUENCE_CAPACITY);
    assert_eq!(jobs.sequences.len(), READ_SEQUENCE_CAPACITY);
    assert_eq!(jobs.sequence_order.len(), READ_SEQUENCE_CAPACITY);
    let fresh = job_id(&format!("{EVICTED_SEQUENCE_KEY}:bounded:fresh"), 1);
    assert!(jobs.register(&fresh, &owner, Weak::new(), false, JobKind::Read).is_ok());
    assert_eq!(jobs.sequences.len(), READ_SEQUENCE_CAPACITY);
}

#[test]
fn issued_job_sequences_increase_globally() {
    let first = crate::ipc::issue_job_sequence().unwrap();
    let second = crate::ipc::issue_job_sequence().unwrap();
    assert!(second > first);
}

#[test]
fn saturated_read_job_registry_preserves_superseded_candidate() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let candidate = job_id(SATURATION_KEY, 1);
    let (candidate_stop, _) =
        jobs.register(&candidate, &owner, Weak::new(), false, JobKind::Read).unwrap();
    let mut fillers = Vec::new();
    for index in 1..READ_JOB_CAPACITY {
        let job = job_id(&format!("{SATURATION_KEY}:{index}"), 1);
        jobs.register(&job, &owner, Weak::new(), false, JobKind::Read).unwrap();
        fillers.push(job);
    }
    assert!(!fillers.is_empty());
    assert_eq!(fillers.len() + 1, READ_JOB_CAPACITY);
    assert_eq!(jobs.jobs.len(), READ_JOB_CAPACITY);

    let replacement = job_id(SATURATION_KEY, 2);
    assert!(matches!(
        jobs.register(&replacement, &owner, Weak::new(), false, JobKind::Read),
        Err(Error::SchedulerSaturated { .. })
    ));

    assert!(!candidate_stop.requested());
    let progress = jobs.poll(&candidate, Some(&owner)).unwrap().unwrap();
    assert_eq!(progress.phase, JobPhase::Running);
}

#[test]
fn stale_abandonment_guard_leaves_a_reused_job_id_running() {
    let state = Arc::new(Mutex::new(Connections::default()));
    let owner = Arc::new(());
    let reused = job_id(REUSE_KEY, 1);
    let (_, old) =
        recover(&state).jobs.register(&reused, &owner, Weak::new(), false, JobKind::Read).unwrap();
    let stale =
        AbandonOnDrop { state: Arc::downgrade(&state), job: reused.clone(), registration: old };
    recover(&state).jobs.complete(&reused, old, true, None).unwrap();

    let fillers: Vec<JobId> =
        (0..READ_JOB_CAPACITY).map(|index| job_id(&format!("{REUSE_KEY}:{index}"), 1)).collect();
    assert_eq!(fillers.len(), READ_JOB_CAPACITY);
    let (last, rest) = fillers.split_last().unwrap();
    for job in rest {
        recover(&state).jobs.register(job, &owner, Weak::new(), false, JobKind::Read).unwrap();
    }
    let (_, evictor) =
        recover(&state).jobs.register(last, &owner, Weak::new(), false, JobKind::Read).unwrap();
    assert!(recover(&state).jobs.poll(&reused, Some(&owner)).unwrap().is_none());
    recover(&state).jobs.complete(last, evictor, true, None).unwrap();
    for index in 0..(READ_SEQUENCE_CAPACITY - fillers.len()) {
        let filler = job_id(&format!("{REUSE_KEY}:retire:{index}"), 1);
        let (_, registration) = recover(&state)
            .jobs
            .register(&filler, &owner, Weak::new(), false, JobKind::Read)
            .unwrap();
        recover(&state).jobs.complete(&filler, registration, true, None).unwrap();
    }
    let (stop, fresh) =
        recover(&state).jobs.register(&reused, &owner, Weak::new(), false, JobKind::Read).unwrap();
    assert_ne!(fresh, old);
    assert!(recover(&state).jobs.poll(last, Some(&owner)).unwrap().is_none());

    drop(stale);
    assert!(!stop.requested());
    let progress = recover(&state).jobs.poll(&reused, Some(&owner)).unwrap().unwrap();
    assert_eq!(progress.phase, JobPhase::Running);
    let running = rest.iter().chain([&reused]).filter(|job| {
        let progress = recover(&state).jobs.poll(job, Some(&owner)).unwrap();
        progress.is_some_and(|p| p.phase == JobPhase::Running)
    });
    assert_eq!(running.count(), READ_JOB_CAPACITY, "expected vs actual running jobs");

    drop(AbandonOnDrop { state: Arc::downgrade(&state), job: reused.clone(), registration: fresh });
    assert!(stop.requested());
    let progress = recover(&state).jobs.poll(&reused, Some(&owner)).unwrap().unwrap();
    assert_eq!(progress.phase, cancelled_phase(JobCancellationReason::RequestedByUser));
}

#[tokio::test]
async fn no_job_index_reads_are_fenced_after_the_response_arrives() {
    let harness = Harness::new(1).await;
    {
        let script = &harness.scripts[0].0;
        let route = harness.route(MAIN);
        let endpoint = harness.endpoint.as_str();
        let progress = || ReadOperation::CommitIndexProgress { snapshot: SNAPSHOT.to_owned() };

        let pending = read(route, endpoint, progress());
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("index read finished before the host: {result:?}"),
        }
        recover(&harness.registry.state).closed = true;
        script.gate.notify_one();
        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        recover(&harness.registry.state).closed = false;

        let pending = read(route, endpoint, progress());
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("index read finished before the host: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
        retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
            .unwrap();
        script.gate.notify_one();
        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        session.request_stop();
    }

    let observed = harness.observed(0);
    assert_eq!(observed.len(), 2, "expected vs actual host index reads");
    assert_eq!(observed, [PROGRESS_COMMAND; 2]);
    harness.finish().await;
}

#[tokio::test]
async fn retired_granted_insight_is_unavailable_through_ipc_dispatch() {
    let harness = Harness::new(1).await;
    let endpoint = harness.endpoint.as_str();
    let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
    retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
        .unwrap();
    let error = dispatched(
        harness.route(MAIN),
        endpoint,
        ReadOperation::GraphDateMap { snapshot: SNAPSHOT.to_owned() },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
    let outcome = crate::ipc::classify_graph_date_map_read(Err(error)).unwrap();
    assert!(matches!(
        outcome,
        GraphDateMapOutcome::Unavailable { reason: GraphInsightUnavailableReason::RemoteSession }
    ));
    let unknown = dispatched(
        harness.route(MAIN),
        "remote://unknown/repository",
        ReadOperation::GraphDateMap { snapshot: SNAPSHOT.to_owned() },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown, IpcError::from(Error::RepositoryNotInSession { path: None }));
    assert!(harness.observed(0).is_empty());
    session.request_stop();
    harness.finish().await;
}

#[tokio::test]
async fn fenced_insight_is_unavailable_through_ipc_dispatch() {
    let harness = Harness::new(1).await;
    {
        let endpoint = harness.endpoint.as_str();
        let pending = dispatched(
            harness.route(MAIN),
            endpoint,
            ReadOperation::GraphDateMap { snapshot: SNAPSHOT.to_owned() },
        );
        tokio::pin!(pending);
        tokio::select! {
            () = harness.scripts[0].0.blocked.notified() => {}
            result = &mut pending => panic!("insight read finished before the host: {result:?}"),
        }
        let session = recover(&harness.registry.state).endpoints[endpoint].session.clone();
        retire_session(&Arc::downgrade(&harness.registry.state), &session, LockPoison::Propagate)
            .unwrap();
        harness.scripts[0].0.gate.notify_one();
        let error = pending.await.unwrap_err();
        assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
        let outcome = crate::ipc::classify_graph_date_map_read(Err(error)).unwrap();
        assert!(matches!(
            outcome,
            GraphDateMapOutcome::Unavailable {
                reason: GraphInsightUnavailableReason::RemoteSession
            }
        ));
        let observed = harness.observed(0);
        assert_eq!(observed.len(), 1, "expected vs actual host insight reads");
        assert_eq!(observed, ["get_graph_date_map"]);
        session.request_stop();
    }
    harness.finish().await;
}

#[tokio::test]
async fn read_job_returns_the_fence_error_after_the_host_response() {
    let harness = Harness::new(1).await;
    {
        let script = &harness.scripts[0].0;
        let route = harness.route(MAIN);
        let endpoint = harness.endpoint.as_str();
        let job = job_id(FENCED_KEY, 1);
        let operation = ReadOperation::CommitIndexProgress { snapshot: SNAPSHOT.to_owned() };
        let pending = read_job(route, endpoint, operation, Some(job.clone()));
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("index read finished before the host: {result:?}"),
        }
        recover(&harness.registry.state).closed = true;
        script.gate.notify_one();

        assert_eq!(pending.await.unwrap_err(), IpcError::from(Error::RemotePeerClosed));
        assert_eq!(
            poll_job(route, &job).unwrap().phase,
            cancelled_phase(JobCancellationReason::SchedulerShutdown)
        );
        assert_eq!(harness.observed(0), [PROGRESS_COMMAND]);

        recover(&harness.registry.state).closed = false;
    }
    harness.finish().await;
}

#[tokio::test]
async fn read_jobs_refuse_effectful_operations_before_registration() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let job = job_id(ADMISSION_KEY, 1);
    let stage = MutationOperation::StageFile { path: CHANGED_FILE.to_owned() };
    let refused = [
        RepositoryOperation::Mutation(stage),
        RepositoryOperation::LeaseControl(LeaseControlOperation::List {}),
    ];
    assert_eq!(refused.len(), 2);
    for operation in refused {
        let service = &harness.service;
        let error = service.request_job(&harness.main, endpoint, job.clone(), operation).await;
        assert_eq!(IpcError::from(error.unwrap_err()), validation_error(READ_JOB_ONLY));
    }
    assert!(harness.service.poll_job(Some(&harness.main), &job).unwrap().is_none());
    assert!(harness.observed(0).is_empty(), "{:?}", harness.observed(0));

    let operation = ReadOperation::Branches {};
    let branches = read_job(route, endpoint, operation, Some(job.clone())).await.unwrap();
    assert_eq!(branches.into_branches().unwrap().len(), 1);
    assert_eq!(poll_job(route, &job).unwrap().phase, JobPhase::Succeeded);
    assert_eq!(harness.observed(0), [BRANCHES_COMMAND]);
    harness.finish().await;
}

#[tokio::test]
async fn remote_transports_reach_the_host_without_desktop_credentials() {
    let harness = Harness::new(1).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let credentials = Arc::new(CountingCredentials::default());
    let job = job_id(PULL_KEY, 1);

    let fetched = transported(route, endpoint, fetch(), &credentials, None).await.unwrap();
    let fetched = fetched.into_fetch_remote().unwrap();
    assert_eq!(fetched.updates.len(), 1);
    assert_eq!(fetched.updates[0].new_oid, ADVANCED_SHA);
    let operation = pull(PullPolicy::FastForwardOnly);
    let pulled = transported(route, endpoint, operation, &credentials, Some(job.clone())).await;
    assert_eq!(pulled.unwrap().into_pull_branch().unwrap().status, PullStatus::FastForwarded);
    assert_eq!(poll_job(route, &job).unwrap().phase, JobPhase::Succeeded);
    let pushed = transported(route, endpoint, push(), &credentials, None).await.unwrap();
    assert_eq!(pushed.into_push_branch().unwrap().local_oid, ADVANCED_SHA);
    let deleted = transported(route, endpoint, delete_remote(), &credentials, None).await.unwrap();
    assert_eq!(deleted.into_delete_remote_branch().unwrap().deleted_remote_oid, ADVANCED_SHA);

    let observed = harness.observed(0);
    assert_eq!(observed.len(), 4, "expected vs actual host transports");
    assert_eq!(observed, [FETCH_COMMAND, PULL_COMMAND, PUSH_COMMAND, DELETE_REMOTE_COMMAND]);
    assert_eq!(credentials.prompts(), 0, "expected vs actual desktop credential prompts");
    harness.finish().await;
}

#[tokio::test]
async fn remote_transports_refuse_job_shapes_and_foreign_routes_without_local_fallback() {
    let harness = Harness::new(1).await;
    register(&harness.service, &harness.windows, SIDE).await;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let credentials = Arc::new(CountingCredentials::default());
    let job = job_id(SHAPE_KEY, 1);

    let shapes = [
        (pull(PullPolicy::FastForwardOnly), None),
        (fetch(), Some(job.clone())),
        (push(), Some(job.clone())),
    ];
    assert_eq!(shapes.len(), 3);
    for (operation, job) in shapes {
        let error = transported(route, endpoint, operation, &credentials, job).await.unwrap_err();
        assert_eq!(error, validation_error(TRANSPORT_JOB));
    }
    let direct = repository_transport(route, endpoint, fetch(), Some(job.clone())).await;
    assert_eq!(direct.unwrap_err(), validation_error(TRANSPORT_JOB));
    assert!(harness.service.poll_job(Some(&harness.main), &job).unwrap().is_none());

    let refusals = [
        (harness.route(GHOST), transport_error(WINDOW_UNREGISTERED)),
        (harness.route(SIDE), IpcError::from(Error::RepositoryNotInSession { path: None })),
        (None, IpcError::from(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME })),
    ];
    assert_eq!(refusals.len(), 3);
    for (foreign, expected) in &refusals {
        let calls = [
            (fetch(), None),
            (pull(PullPolicy::FastForwardOnly), Some(job.clone())),
            (push(), None),
        ];
        assert_eq!(calls.len(), 3);
        for (operation, job) in calls {
            let error = transported(*foreign, endpoint, operation, &credentials, job).await;
            assert_eq!(&error.unwrap_err(), expected);
        }
    }
    assert!(harness.service.poll_job(Some(&harness.main), &job).unwrap().is_none());
    assert!(harness.observed(0).is_empty(), "{:?}", harness.observed(0));
    assert_eq!(credentials.prompts(), 0, "expected vs actual desktop credential prompts");
    harness.finish().await;
}

#[tokio::test]
async fn remote_pull_jobs_are_owned_exclusive_and_cancel_as_unknown_outcomes() {
    let harness = Harness::new(1).await;
    register(&harness.service, &harness.windows, SIDE).await;
    let script = &harness.scripts[0].0;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let credentials = Arc::new(CountingCredentials::default());
    let local = tempfile::NamedTempFile::new().unwrap();
    let local = local.path().to_str().unwrap().to_owned();
    let job = job_id(PULL_KEY, 2);
    let user = JobCancellationReason::RequestedByUser;
    {
        let operation = pull(PullPolicy::Rebase);
        let pending = transported(route, endpoint, operation, &credentials, Some(job.clone()));
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("blocking pull finished before the host: {result:?}"),
        }
        let request = JobCancelRequest { job: job.clone(), reason: user };
        for label in [SIDE, GHOST] {
            let foreign = harness.route(label);
            assert_eq!(poll_job(foreign, &job).unwrap_err(), transport_error(FOREIGN_JOB));
            assert_eq!(cancel_job(foreign, &request).unwrap_err(), transport_error(FOREIGN_JOB));
        }
        let superseded = JobCancellationReason::SupersededByNewerRequest;
        let internal = JobCancelRequest { job: job.clone(), reason: superseded };
        assert_eq!(cancel_job(route, &internal).unwrap_err(), validation_error(USER_CANCEL_ONLY));

        let newer = Some(job_id(PULL_KEY, 3));
        let operation = pull(PullPolicy::FastForwardOnly);
        let error = transported(route, endpoint, operation, &credentials, newer).await;
        assert_eq!(error.unwrap_err(), validation_error(TRANSPORT_RUNNING));
        let newer = Some(job_id(PULL_KEY, 4));
        let error = read_job(route, endpoint, ReadOperation::Branches {}, newer).await;
        assert_eq!(error.unwrap_err(), validation_error(TRANSPORT_RUNNING));
        assert_eq!(refusal(reserve_local(route, Some(&job))), validation_error(REMOTE_COLLISION));
        let operation = pull(PullPolicy::FastForwardOnly);
        let error = transported(route, &local, operation, &credentials, Some(job.clone())).await;
        assert_eq!(error.unwrap_err(), validation_error(REMOTE_COLLISION));
        assert_eq!(poll_job(route, &job).unwrap().phase, JobPhase::Running);

        assert_eq!(cancel_job(route, &request).unwrap().phase, JobPhase::Running);
        assert_eq!(pending.await.unwrap_err(), unknown_outcome());
    }
    assert_eq!(poll_job(route, &job).unwrap().phase, unknown_phase());
    host_cancels(script, 1).await;

    let stale = Some(job_id(PULL_KEY, 1));
    let operation = pull(PullPolicy::FastForwardOnly);
    let error = transported(route, endpoint, operation, &credentials, stale).await;
    assert_eq!(error.unwrap_err(), validation_error(STALE_TRANSPORT_SEQUENCE));
    let operation = pull(PullPolicy::FastForwardOnly);
    let error = transported(route, endpoint, operation, &credentials, Some(job.clone())).await;
    assert_eq!(error.unwrap_err(), validation_error(DUPLICATE_JOB));
    let held = job_id(LOCAL_PULL_KEY, 1);
    let reservation = match reserve_local(route, Some(&held)) {
        Ok(Some(reservation)) => reservation,
        Ok(None) => panic!("a routed local job must be reserved"),
        Err(error) => panic!("local reservation refused: {error}"),
    };
    let operation = pull(PullPolicy::FastForwardOnly);
    let error = transported(route, endpoint, operation, &credentials, Some(held)).await;
    assert_eq!(error.unwrap_err(), validation_error(LOCAL_COLLISION));
    drop(reservation);

    let next = job_id(PULL_KEY, 5);
    let operation = pull(PullPolicy::FastForwardOnly);
    let pulled = transported(route, endpoint, operation, &credentials, Some(next.clone())).await;
    assert_eq!(pulled.unwrap().into_pull_branch().unwrap().status, PullStatus::FastForwarded);
    assert_eq!(poll_job(route, &next).unwrap().phase, JobPhase::Succeeded);
    assert_eq!(poll_job(route, &job).unwrap().phase, unknown_phase());

    let observed = harness.observed(0);
    assert_eq!(observed.len(), 2, "expected vs actual host pulls");
    assert_eq!(observed, [PULL_COMMAND; 2]);
    assert_eq!(credentials.prompts(), 0, "expected vs actual desktop credential prompts");
    harness.finish().await;
}

#[tokio::test]
async fn closing_the_window_during_a_remote_pull_reports_an_unknown_outcome() {
    let harness = Harness::new(1).await;
    let script = &harness.scripts[0].0;
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.clone();
    let credentials = Arc::new(CountingCredentials::default());
    let job = job_id(CLOSED_PULL_KEY, 1);
    let result = {
        let operation = pull(PullPolicy::Rebase);
        let pending = transported(route, &endpoint, operation, &credentials, Some(job.clone()));
        tokio::pin!(pending);
        tokio::select! {
            () = script.blocked.notified() => {}
            result = &mut pending => panic!("blocking pull finished before the host: {result:?}"),
        }
        let (closed, result) = tokio::join!(harness.service.close_window(&harness.main), pending);
        closed.unwrap();
        result
    };
    assert_eq!(result.unwrap_err(), unknown_outcome());
    assert_eq!(poll_job(route, &job).unwrap().phase, unknown_phase());
    let error = transported(route, &endpoint, fetch(), &credentials, None).await.unwrap_err();
    assert_eq!(error, IpcError::from(Error::RemoteSessionUnavailable));

    assert_eq!(harness.observed(0), [PULL_COMMAND]);
    assert_eq!(credentials.prompts(), 0, "expected vs actual desktop credential prompts");
    harness.finish().await;
}

#[tokio::test]
async fn mismatched_transport_successes_report_unknown_outcomes() {
    let harness = Harness::new(1).await;
    register(&harness.service, &harness.windows, SIDE).await;
    let script = &harness.scripts[0].0;
    script.swapped.store(true, Ordering::SeqCst);
    let route = harness.route(MAIN);
    let endpoint = harness.endpoint.as_str();
    let credentials = Arc::new(CountingCredentials::default());
    let job = job_id(SWAPPED_KEY, 1);

    let calls =
        [(fetch(), None), (pull(PullPolicy::FastForwardOnly), Some(job.clone())), (push(), None)];
    assert_eq!(calls.len(), 3);
    for (operation, job) in calls {
        let error = transported(route, endpoint, operation, &credentials, job).await;
        assert_eq!(error.unwrap_err(), unknown_outcome());
    }
    assert_eq!(poll_job(route, &job).unwrap().phase, unknown_phase());

    let shape = Some(job_id(SWAPPED_KEY, 2));
    let error = transported(route, endpoint, fetch(), &credentials, shape).await;
    assert_eq!(error.unwrap_err(), validation_error(TRANSPORT_JOB));
    let foreign = harness.route(SIDE);
    let error = transported(foreign, endpoint, push(), &credentials, None).await;
    assert_eq!(error.unwrap_err(), IpcError::from(Error::RepositoryNotInSession { path: None }));

    let observed = harness.observed(0);
    assert_eq!(observed.len(), 3, "expected vs actual host transports");
    assert_eq!(observed, [FETCH_COMMAND, PULL_COMMAND, PUSH_COMMAND]);
    assert_eq!(credentials.prompts(), 0, "expected vs actual desktop credential prompts");
    harness.finish().await;
}

#[test]
fn host_credential_refusals_become_a_static_credential_error() {
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::HostCredentialUnavailable,
            message: ProtocolText::try_from(HOST_SECRET.to_owned()).unwrap(),
            data: None,
            git_exit: None,
            typed: None,
        },
    };
    let error = rpc_failure_ipc_error(failure);
    let expected = IpcError {
        code: IpcErrorCode::Credential,
        message: HOST_CREDENTIAL_UNAVAILABLE.to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
        source: None,
    };
    assert_eq!(error, expected);
    assert!(!error.message.contains(HOST_SECRET));
}

#[test]
fn unauthorized_grant_refusal_becomes_repository_scope_error() {
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::Unauthorized,
            message: ProtocolText::try_from("grant revoked".to_owned()).unwrap(),
            data: None,
            git_exit: None,
            typed: None,
        },
    };
    let error = rpc_failure_ipc_error(failure);
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn typed_daemon_codes_round_trip_to_exact_desktop_codes() {
    let cases = [
        ("model_provider_login_unavailable", IpcErrorCode::ModelProviderLoginUnavailable),
        ("model_provider_login_failed", IpcErrorCode::ModelProviderLoginFailed),
        ("model_provider_login_busy", IpcErrorCode::ModelProviderLoginBusy),
        ("provider_job_log_unavailable", IpcErrorCode::ProviderJobLogUnavailable),
        ("scheduler_parallelism_unavailable", IpcErrorCode::Ipc),
        ("signing", IpcErrorCode::Signing),
        ("review_analysis_stale", IpcErrorCode::ReviewAnalysisStale),
        ("flow_version", IpcErrorCode::FlowVersion),
        ("flow_identity", IpcErrorCode::FlowIdentity),
        ("flow_limits", IpcErrorCode::FlowLimits),
        ("flow_size", IpcErrorCode::FlowSize),
        ("flow_node_id", IpcErrorCode::FlowNodeId),
        ("flow_node_shape", IpcErrorCode::FlowNodeShape),
        ("flow_settings", IpcErrorCode::FlowSettings),
        ("flow_trigger", IpcErrorCode::FlowTrigger),
        ("flow_worker", IpcErrorCode::FlowWorker),
        ("flow_unknown_node", IpcErrorCode::FlowUnknownNode),
        ("flow_unknown_outcome", IpcErrorCode::FlowUnknownOutcome),
        ("flow_duplicate_outcome", IpcErrorCode::FlowDuplicateOutcome),
        ("flow_unwired_outcome", IpcErrorCode::FlowUnwiredOutcome),
        ("flow_unreachable", IpcErrorCode::FlowUnreachable),
        ("flow_unbounded_cycle", IpcErrorCode::FlowUnboundedCycle),
        ("flow_yaml", IpcErrorCode::FlowYaml),
        ("flow_simulation_choice", IpcErrorCode::FlowSimulationChoice),
        ("flow_simulation_limit", IpcErrorCode::FlowSimulationLimit),
        ("flow_not_found", IpcErrorCode::FlowNotFound),
        ("flow_version_not_found", IpcErrorCode::FlowVersionNotFound),
        ("flow_duplicate_id", IpcErrorCode::FlowDuplicateId),
        ("flow_package", IpcErrorCode::FlowPackage),
        ("flow_execution_not_found", IpcErrorCode::FlowExecutionNotFound),
        ("flow_checkpoint", IpcErrorCode::FlowCheckpoint),
        ("flow_execution_changed", IpcErrorCode::FlowExecutionChanged),
        ("flow_execution_unavailable", IpcErrorCode::FlowExecutionUnavailable),
        ("flow_agent_run_failed", IpcErrorCode::FlowAgentRunFailed),
        ("flow_id_unavailable", IpcErrorCode::FlowIdUnavailable),
        ("flow_file_unreadable", IpcErrorCode::FlowFileUnreadable),
        ("multiplan_not_found", IpcErrorCode::MultiplanNotFound),
        ("multiplan_stale_revision", IpcErrorCode::MultiplanRevisionStale),
        ("multiplan_pr_not_found", IpcErrorCode::MultiplanPrNotFound),
        ("multiplan_stale", IpcErrorCode::MultiplanStale),
        ("multiplan_questions_open", IpcErrorCode::MultiplanQuestionsOpen),
        ("multiplan_approval_required", IpcErrorCode::MultiplanApprovalRequired),
        ("multiplan_build_blocked", IpcErrorCode::MultiplanBuildBlocked),
        ("multiplan_dependency_cycle", IpcErrorCode::MultiplanDependencyCycle),
        ("multiplan_cross_repository_stack", IpcErrorCode::MultiplanCrossRepositoryStack),
        ("multiplan_invalid_dependency", IpcErrorCode::MultiplanInvalidDependency),
        ("multiplan_already_merged", IpcErrorCode::MultiplanAlreadyMerged),
        ("multiplan_repository_unavailable", IpcErrorCode::MultiplanRepositoryUnavailable),
        ("multiplan_build_unavailable", IpcErrorCode::MultiplanBuildUnavailable),
        ("multiplan_timestamp_unavailable", IpcErrorCode::MultiplanTimestampUnavailable),
        ("microvm_refused", IpcErrorCode::MicroVmRefused),
        ("microvm_host_rejected", IpcErrorCode::MicroVmHostRejected),
        ("microvm_guest_layer_unavailable", IpcErrorCode::MicroVmGuestLayerUnavailable),
        ("microvm_guest_image_missing", IpcErrorCode::MicroVmGuestImageMissing),
        ("microvm_user_layer_base_incompatible", IpcErrorCode::MicroVmUserLayerBaseIncompatible),
        ("microvm_guest_layer_in_use", IpcErrorCode::MicroVmGuestLayerInUse),
        ("microvm_guest_base_view_in_use", IpcErrorCode::MicroVmGuestBaseViewInUse),
        ("microvm_egress_socket_stalled", IpcErrorCode::MicroVmEgressSocketStalled),
        ("microvm_egress_dns_timed_out", IpcErrorCode::MicroVmEgressDnsTimedOut),
        (
            "agent_environment_configuration_invalid",
            IpcErrorCode::AgentEnvironmentConfigurationInvalid,
        ),
        (
            "agent_environment_configuration_version",
            IpcErrorCode::AgentEnvironmentConfigurationVersion,
        ),
        (
            "agent_environment_repository_unavailable",
            IpcErrorCode::AgentEnvironmentRepositoryUnavailable,
        ),
        ("agent_environment_setup_unsupported", IpcErrorCode::AgentEnvironmentSetupUnsupported),
        ("agent_environment_setup_failed", IpcErrorCode::AgentEnvironmentSetupFailed),
        ("agent_environment_setup_timed_out", IpcErrorCode::AgentEnvironmentSetupTimedOut),
        ("agent_environment_network_unavailable", IpcErrorCode::AgentEnvironmentNetworkUnavailable),
        (
            "agent_environment_network_approval_mismatch",
            IpcErrorCode::AgentEnvironmentNetworkApprovalMismatch,
        ),
        ("agent_environment_layer_unavailable", IpcErrorCode::AgentEnvironmentLayerUnavailable),
        ("agent_environment_restore_unavailable", IpcErrorCode::AgentEnvironmentRestoreUnavailable),
        ("agent_environment_overlay_unavailable", IpcErrorCode::AgentEnvironmentOverlayUnavailable),
        ("microvm_failed", IpcErrorCode::MicroVmFailed),
        ("microvm_teardown", IpcErrorCode::MicroVmTeardown),
        ("agent_bus_unknown_principal", IpcErrorCode::AgentBusUnknownPrincipal),
        ("agent_bus_unknown_thread", IpcErrorCode::AgentBusUnknownThread),
        ("agent_bus_grant_denied", IpcErrorCode::AgentBusGrantDenied),
        ("agent_bus_mailbox_refused", IpcErrorCode::AgentBusMailboxRefused),
        ("agent_bus_mailbox_held", IpcErrorCode::AgentBusMailboxHeld),
        ("agent_bus_queue_full", IpcErrorCode::AgentBusQueueFull),
        ("agent_bus_subscription_capacity", IpcErrorCode::AgentBusSubscriptionCapacity),
        ("agent_bus_duplicate_key_conflict", IpcErrorCode::AgentBusDuplicateKeyConflict),
        ("agent_bus_body_too_large", IpcErrorCode::AgentBusBodyTooLarge),
        ("agent_bus_invalid_body", IpcErrorCode::AgentBusInvalidBody),
        ("agent_bus_invalid_reference", IpcErrorCode::AgentBusInvalidReference),
        ("agent_bus_rate_limited", IpcErrorCode::AgentBusRateLimited),
        ("agent_bus_hop_limit", IpcErrorCode::AgentBusHopLimit),
        ("agent_bus_lease_lost", IpcErrorCode::AgentBusLeaseLost),
        ("agent_bus_claim_expired", IpcErrorCode::AgentBusClaimExpired),
        ("agent_bus_clock_regression", IpcErrorCode::AgentBusClockRegression),
        ("agent_bus_cursor_expired", IpcErrorCode::AgentBusCursorExpired),
        ("agent_bus_storage_unavailable", IpcErrorCode::AgentBusStorageUnavailable),
        ("agent_bus_network_mount_refused", IpcErrorCode::AgentBusNetworkMountRefused),
        ("agent_bus_gui_owner_busy", IpcErrorCode::AgentBusGuiOwnerBusy),
        ("agent_run_invalid_request", IpcErrorCode::AgentRunInvalidRequest),
        ("agent_run_invalid_request_field", IpcErrorCode::AgentRunInvalidRequestField),
        ("agent_run_model_required", IpcErrorCode::AgentRunModelRequired),
        ("agent_run_not_found", IpcErrorCode::AgentRunNotFound),
        ("agent_run_invalid_transition", IpcErrorCode::AgentRunInvalidTransition),
        ("agent_run_revision_conflict", IpcErrorCode::AgentRunRevisionConflict),
        ("agent_run_already_admitted", IpcErrorCode::AgentRunAlreadyAdmitted),
        ("agent_run_step_conflict", IpcErrorCode::AgentRunStepConflict),
        ("agent_run_capacity", IpcErrorCode::AgentRunCapacity),
        ("agent_run_limit_attempts_exhausted", IpcErrorCode::AgentRunLimitAttemptsExhausted),
        ("agent_run_pool_cooling", IpcErrorCode::AgentRunPoolCooling),
        ("agent_run_pool_no_accounts", IpcErrorCode::AgentRunPoolNoAccounts),
        ("agent_run_pool_binding_cap_exceeded", IpcErrorCode::AgentRunPoolBindingCapExceeded),
        ("agent_run_isolation_unavailable", IpcErrorCode::AgentRunIsolationUnavailable),
        (
            "agent_run_filtered_worktree_unavailable",
            IpcErrorCode::AgentRunFilteredWorktreeUnavailable,
        ),
        ("agent_run_session_unavailable", IpcErrorCode::AgentRunSessionUnavailable),
        ("agent_run_subscription_refresh_failed", IpcErrorCode::AgentRunSubscriptionRefreshFailed),
        ("agent_run_host_busy", IpcErrorCode::AgentRunHostBusy),
        ("agent_run_host_starting", IpcErrorCode::AgentRunHostStarting),
        ("agent_run_host_unavailable", IpcErrorCode::AgentRunHostUnavailable),
        ("agent_run_lease_occupied", IpcErrorCode::AgentRunLeaseOccupied),
        ("agent_run_lease_fenced", IpcErrorCode::AgentRunLeaseFenced),
        ("agent_run_worktree_changed", IpcErrorCode::AgentRunWorktreeChanged),
        ("agent_run_runner_lost", IpcErrorCode::AgentRunRunnerLost),
        ("agent_run_failed", IpcErrorCode::AgentRunFailed),
        ("agent_run_input_unavailable", IpcErrorCode::AgentRunInputUnavailable),
        ("agent_run_artifact_reference_required", IpcErrorCode::AgentRunArtifactReferenceRequired),
        ("agent_run_output_terminal_missing", IpcErrorCode::AgentRunOutputTerminalMissing),
        ("agent_run_no_output", IpcErrorCode::AgentRunNoOutput),
        ("agent_run_output_invalid", IpcErrorCode::AgentRunOutputInvalid),
        ("agent_run_output_unread", IpcErrorCode::AgentRunOutputUnread),
        ("agent_run_output_retention_capacity", IpcErrorCode::AgentRunOutputRetentionCapacity),
        ("agent_run_stop_unconfirmed", IpcErrorCode::AgentRunStopUnconfirmed),
        ("agent_run_persistence", IpcErrorCode::AgentRunPersistence),
        ("agent_history_invalid_request", IpcErrorCode::AgentHistoryInvalidRequest),
        (
            "agent_history_invalid_retention_settings",
            IpcErrorCode::AgentHistoryInvalidRetentionSettings,
        ),
        ("agent_history_artifact_missing", IpcErrorCode::AgentHistoryArtifactMissing),
        (
            "agent_history_artifact_digest_mismatch",
            IpcErrorCode::AgentHistoryArtifactDigestMismatch,
        ),
        ("agent_history_artifact_capacity", IpcErrorCode::AgentHistoryArtifactCapacity),
        ("agent_history_storage_unavailable", IpcErrorCode::AgentHistoryStorageUnavailable),
        ("agent_run_random_unavailable", IpcErrorCode::AgentRunRandomUnavailable),
        (
            "agent_run_account_credential_unavailable",
            IpcErrorCode::AgentRunAccountCredentialUnavailable,
        ),
        ("conflict_agent_refused", IpcErrorCode::ConflictAgentRefused),
        ("agent_tooling_denied", IpcErrorCode::AgentToolingDenied),
        ("agent_tooling_stale_grant", IpcErrorCode::AgentToolingStaleGrant),
        ("agent_tooling_timed_out", IpcErrorCode::AgentToolingTimedOut),
        ("agent_tooling_cancelled", IpcErrorCode::AgentToolingCancelled),
        ("agent_tooling_rejected_result", IpcErrorCode::AgentToolingRejectedResult),
        ("agent_tooling_path_rejected", IpcErrorCode::AgentToolingPathRejected),
        ("agent_tooling_model_rejected", IpcErrorCode::AgentToolingModelRejected),
        ("agent_tooling_model_unavailable", IpcErrorCode::AgentToolingModelUnavailable),
        ("agent_tooling_limit_exceeded", IpcErrorCode::AgentToolingLimitExceeded),
        ("agent_tooling_protocol_rejected", IpcErrorCode::AgentToolingProtocolRejected),
        ("agent_tooling_stream_rejected", IpcErrorCode::AgentToolingStreamRejected),
        (
            "agent_tooling_server_activation_rejected",
            IpcErrorCode::AgentToolingServerActivationRejected,
        ),
        ("agent_tooling_server_launch_rejected", IpcErrorCode::AgentToolingServerLaunchRejected),
        ("branch_integration", IpcErrorCode::BranchIntegration),
        ("authentication", IpcErrorCode::Credential),
        ("transport_dns", IpcErrorCode::Transport),
        ("transport_unreachable", IpcErrorCode::Transport),
        ("transport_connection_refused", IpcErrorCode::Transport),
        ("transport_timeout", IpcErrorCode::Transport),
        ("transport_host_key", IpcErrorCode::Transport),
        ("transport_repository_not_found", IpcErrorCode::Transport),
        ("transport_protocol", IpcErrorCode::Transport),
        ("transport", IpcErrorCode::Transport),
        ("validation", IpcErrorCode::Validation),
        ("preview_draft_stale", IpcErrorCode::PreviewDraftStale),
        ("preview_proposal_stale", IpcErrorCode::PreviewProposalStale),
        ("multiplan_duplicate_pr", IpcErrorCode::MultiplanRejected),
        ("multiplan_duplicate_group", IpcErrorCode::MultiplanRejected),
        ("multiplan_unknown_group", IpcErrorCode::MultiplanRejected),
        ("multiplan_unknown_endpoint", IpcErrorCode::MultiplanRejected),
        ("multiplan_self_edge", IpcErrorCode::MultiplanRejected),
        ("multiplan_duplicate_dependency_id", IpcErrorCode::MultiplanRejected),
        ("multiplan_invalid_stack_relation", IpcErrorCode::MultiplanRejected),
        ("multiplan_unknown_work_context", IpcErrorCode::MultiplanRejected),
        ("multiplan_invalid_estimated_minutes", IpcErrorCode::MultiplanRejected),
        ("multiplan_critical_path_overflow", IpcErrorCode::MultiplanRejected),
        ("multiplan_pr_key_ambiguous", IpcErrorCode::MultiplanPrKeyAmbiguous),
        ("multiplan_question_not_found", IpcErrorCode::MultiplanQuestionNotFound),
        ("multiplan_stale_question_hash", IpcErrorCode::MultiplanStaleQuestionHash),
        ("multiplan_invalid_question", IpcErrorCode::MultiplanInvalidQuestion),
        ("multiplan_invalid_option", IpcErrorCode::MultiplanInvalidOption),
        ("multiplan_invalid_state", IpcErrorCode::MultiplanInvalidState),
        ("multiplan_agent_suggestions_disabled", IpcErrorCode::MultiplanAgentSuggestionsDisabled),
        ("multiplan_duplicate_question", IpcErrorCode::MultiplanDuplicateQuestion),
        ("multiplan_random_unavailable", IpcErrorCode::MultiplanRandomUnavailable),
        ("multiplan_invalid_clock", IpcErrorCode::MultiplanInvalidClock),
        ("multiplan_revision_stale", IpcErrorCode::MultiplanRevisionStale),
        ("history_index_retry", IpcErrorCode::Busy),
        ("history_index_references_changed", IpcErrorCode::RepositoryMetadataChanged),
        ("revision_not_found", IpcErrorCode::NotFound),
        ("revision_file_not_found", IpcErrorCode::NotFound),
        ("revision_invalid", IpcErrorCode::RevisionInvalid),
        ("revision_ambiguous", IpcErrorCode::Validation),
        ("revision_not_commit", IpcErrorCode::Validation),
        ("hunk_id_invalid", IpcErrorCode::Validation),
        ("hunk_id_stale", IpcErrorCode::Conflict),
        ("rate_limited", IpcErrorCode::Provider),
        ("provider_response", IpcErrorCode::Provider),
        ("provider_issue_is_pull_request", IpcErrorCode::Provider),
        ("provider_refused", IpcErrorCode::Provider),
        ("provider_not_found", IpcErrorCode::Provider),
        ("provider_version_below_minimum", IpcErrorCode::Provider),
        ("provider_response_field", IpcErrorCode::Provider),
        ("provider_permission_denied", IpcErrorCode::Provider),
        ("provider_repository_identity_changed", IpcErrorCode::Provider),
        ("provider_account_mismatch", IpcErrorCode::Credential),
        ("provider_repository_not_admitted", IpcErrorCode::RepositoryNotInSession),
        ("provider_account_in_use", IpcErrorCode::AccountRegistry),
        ("provider", IpcErrorCode::Provider),
        ("worktree_occupied_by_agent", IpcErrorCode::WorktreeOccupiedByAgent),
        ("repository_checkout_coordination_busy", IpcErrorCode::RepositoryCheckoutCoordinationBusy),
        ("repository_lease_busy", IpcErrorCode::Busy),
        ("owned_remote_data_busy", IpcErrorCode::Busy),
        ("repository_lease_handoff_refused", IpcErrorCode::RepositoryLeaseHandoffRefused),
        ("agent_lease_not_found", IpcErrorCode::AgentLeaseNotFound),
        ("agent_lease_advisory_busy", IpcErrorCode::AgentLeaseAdvisoryBusy),
        ("agent_lease_advisory_invalid_file", IpcErrorCode::AgentLeaseAdvisoryInvalidFile),
        ("agent_lease_owner_stale", IpcErrorCode::AgentLeaseOwnerStale),
        ("remote_grant_revoked", IpcErrorCode::RemoteGrantRevoked),
        ("remote_transport", IpcErrorCode::Transport),
        ("remote_peer_closed", IpcErrorCode::RemotePeerClosed),
        ("remote_session_unavailable", IpcErrorCode::RemoteSessionUnavailable),
        ("oauth_session_unavailable", IpcErrorCode::Transport),
        ("remote_connect", IpcErrorCode::RemoteConnect),
        ("remote_host_specs", IpcErrorCode::RemoteConnect),
        ("remote_connect_invalid_intent", IpcErrorCode::RemoteConnect),
        ("remote_connect_input_too_large", IpcErrorCode::RemoteConnect),
        ("remote_connect_unsupported_host", IpcErrorCode::RemoteConnect),
        ("remote_connect_apparmor_profile_unavailable", IpcErrorCode::RemoteConnect),
        ("remote_connect_resource_directory_unavailable", IpcErrorCode::RemoteConnect),
        ("remote_connect_consent_missing", IpcErrorCode::RemoteConnect),
        ("remote_connect_consent_artifact_unapproved", IpcErrorCode::RemoteConnect),
        ("remote_connect_consent_unreadable", IpcErrorCode::RemoteConnect),
        ("remote_connect_resource_bundle_unavailable", IpcErrorCode::RemoteConnect),
        ("remote_connect_resource_bundle_failed_verification", IpcErrorCode::RemoteConnect),
        ("remote_connect_invalid_ssh_port", IpcErrorCode::RemoteConnect),
        ("remote_connect_artifact_rejected", IpcErrorCode::RemoteConnect),
        ("remote_connect_preparation_failed", IpcErrorCode::RemoteConnect),
        ("remote_connect_tunnel_failed", IpcErrorCode::RemoteConnect),
        ("remote_connect_version_mismatch", IpcErrorCode::RemoteConnect),
        ("remote_connect_invalid_catalog", IpcErrorCode::RemoteConnect),
        ("remote_connect_invalid_event", IpcErrorCode::RemoteConnect),
        ("remote_connect_io_failed", IpcErrorCode::RemoteConnect),
        ("remote_connect_timed_out", IpcErrorCode::RemoteConnect),
        ("remote_connect_output_too_large", IpcErrorCode::RemoteConnect),
        ("remote_connect_process_exited", IpcErrorCode::RemoteConnect),
        ("remote_connect_launcher_exited", IpcErrorCode::RemoteConnect),
        ("remote_connect_host_key_changed", IpcErrorCode::RemoteConnect),
        ("remote_connect_host_key_unverified", IpcErrorCode::RemoteConnect),
        ("remote_connect_authentication_refused", IpcErrorCode::RemoteConnect),
        ("remote_connect_host_unreachable", IpcErrorCode::RemoteConnect),
        ("remote_connect_cancelled", IpcErrorCode::RemoteConnect),
        ("remote_connect_supervisor_stopped", IpcErrorCode::RemoteConnect),
        ("remote_connect_cleanup_retention_limit_reached", IpcErrorCode::RemoteConnect),
        ("remote_invalid_request", IpcErrorCode::Validation),
        ("remote_method_not_found", IpcErrorCode::RemoteProtocol),
        ("remote_invalid_parameters", IpcErrorCode::Validation),
        ("remote_execution_failed", IpcErrorCode::Internal),
        ("remote_unauthorized", IpcErrorCode::Credential),
        ("remote_outcome_unknown", IpcErrorCode::RemoteProtocol),
        ("remote_worktree_occupied_by_agent", IpcErrorCode::WorktreeOccupiedByAgent),
        ("remote_host_credential_unavailable", IpcErrorCode::Credential),
        ("remote_protocol", IpcErrorCode::RemoteProtocol),
        ("remote_protocol_version_mismatch", IpcErrorCode::RemoteProtocolVersionMismatch),
        ("remote_watch_retries_exhausted", IpcErrorCode::RemoteProtocol),
        ("remote_cleanup_lock_poisoned", IpcErrorCode::RemoteProtocol),
        ("remote_reopen_guard_poisoned", IpcErrorCode::RemoteProtocol),
        ("remote_clone", IpcErrorCode::RemoteClone),
        // see NGG-1974
        ("remote_clone_invalid_destination", IpcErrorCode::RemoteClone),
        ("account_registry", IpcErrorCode::AccountRegistry),
        ("remote_daemon_artifact_unavailable", IpcErrorCode::RemoteDaemonArtifactUnavailable),
        ("remote_daemon_artifact_incompatible", IpcErrorCode::RemoteDaemonArtifactIncompatible),
        ("repo", IpcErrorCode::Repo),
        ("repository_not_found", IpcErrorCode::RepositoryNotFound),
        ("merge_cleanup_validation", IpcErrorCode::MergeCleanupValidation),
        ("merge_cleanup_recovery", IpcErrorCode::MergeCleanupRecovery),
        ("git", IpcErrorCode::Git),
        ("output_limit_exceeded", IpcErrorCode::Git),
        ("git_subprocess_timeout", IpcErrorCode::Git),
        ("operation_timed_out", IpcErrorCode::Ipc),
        ("watch_budget_exceeded", IpcErrorCode::Ipc),
        ("tag_count_limit_exceeded", IpcErrorCode::Git),
        ("structural_helper_unavailable", IpcErrorCode::StructuralHelperUnavailable),
        ("diff", IpcErrorCode::Diff),
        ("worktree_wip_unrelated_histories", IpcErrorCode::Diff),
        ("staging", IpcErrorCode::Staging),
        ("rebase", IpcErrorCode::Rebase),
        ("rebase_in_progress", IpcErrorCode::Rebase),
        ("rebase_plan_empty", IpcErrorCode::RebasePlanEmpty),
        ("rebase_plan_commit_outside_range", IpcErrorCode::RebasePlanCommitOutsideRange),
        ("rebase_plan_duplicate_commit", IpcErrorCode::RebasePlanDuplicateCommit),
        ("rebase_plan_missing_commit", IpcErrorCode::RebasePlanMissingCommit),
        ("rebase_plan_illegal_reorder", IpcErrorCode::RebasePlanIllegalReorder),
        ("rebase_range_empty", IpcErrorCode::RebaseRangeEmpty),
        ("rebase_range_contains_merge", IpcErrorCode::RebaseRangeContainsMerge),
        ("rebase_conflict", IpcErrorCode::RebaseConflict),
        ("merge_conflict", IpcErrorCode::Conflict),
        ("merge_recovery_refused", IpcErrorCode::Conflict),
        ("stack_restack_conflict", IpcErrorCode::Conflict),
        ("conflict", IpcErrorCode::Conflict),
        ("worktree", IpcErrorCode::Worktree),
        ("worktree_locked_by_agent", IpcErrorCode::WorktreeLockedByAgent),
        ("store", IpcErrorCode::Store),
        ("store_busy", IpcErrorCode::StoreBusy),
        ("store_write_conflict", IpcErrorCode::Conflict),
        ("pull_request_sync_revision_fenced", IpcErrorCode::Conflict),
        ("pull_request_sync_superseded", IpcErrorCode::Conflict),
        ("store_network_filesystem", IpcErrorCode::Store),
        ("store_reserved_keyspace", IpcErrorCode::Store),
        ("record_not_found", IpcErrorCode::NotFound),
        ("migration", IpcErrorCode::Migration),
        ("peer_database_newer", IpcErrorCode::Migration),
        ("agent", IpcErrorCode::Agent),
        ("ipc", IpcErrorCode::Ipc),
        ("checkout_refused", IpcErrorCode::Checkout),
        ("commit", IpcErrorCode::Commit),
        ("push_non_fast_forward", IpcErrorCode::PushNonFastForward),
        ("push_rejected", IpcErrorCode::PushRejected),
        ("push_hook_rejected", IpcErrorCode::PushHookRejected),
        ("remote_branch_delete_refused", IpcErrorCode::RemoteBranchDeleteRefused),
        ("missing_credential", IpcErrorCode::Credential),
        ("credential_store_unavailable", IpcErrorCode::CredentialStoreUnavailable),
        ("credential_file", IpcErrorCode::CredentialFileRefused),
        ("repository_uri_invalid", IpcErrorCode::RepositoryUriInvalid),
        ("repository_endpoint_unsupported", IpcErrorCode::RepositoryEndpointUnsupported),
        ("repository_not_in_session", IpcErrorCode::RepositoryNotInSession),
        ("repository_identity_changed", IpcErrorCode::RepositoryIdentityChanged),
        ("repository_metadata_changed", IpcErrorCode::RepositoryMetadataChanged),
        ("repository_path_unavailable", IpcErrorCode::RepositoryPathUnavailable),
        ("git_directory_access_refused", IpcErrorCode::GitDirectoryAccessRefused),
        ("non_regular_file_access_refused", IpcErrorCode::NonRegularFileAccessRefused),
        ("executable_file_access_refused", IpcErrorCode::ExecutableFileAccessRefused),
        ("workdir_file_replaced", IpcErrorCode::WorkdirFileReplaced),
        ("graph_cursor_rejected", IpcErrorCode::GraphCursor),
        ("graph_cursor_expired", IpcErrorCode::GraphCursor),
        ("job_cancelled", IpcErrorCode::JobCancelled),
        ("job_superseded", IpcErrorCode::JobSuperseded),
        ("review_analysis_cancelled", IpcErrorCode::JobCancelled),
        ("review_analysis_inventory_limit_exceeded", IpcErrorCode::Refused),
        ("job_not_found", IpcErrorCode::JobNotFound),
        ("process_state_unavailable", IpcErrorCode::Refused),
        ("release_launcher_unavailable", IpcErrorCode::Ipc),
        ("release_lease_timed_out", IpcErrorCode::Ipc),
        ("scheduler_saturated", IpcErrorCode::SchedulerSaturated),
        ("job_queue_deadline_exceeded", IpcErrorCode::JobQueueDeadlineExceeded),
        ("job_run_deadline_exceeded", IpcErrorCode::JobRunDeadlineExceeded),
        ("remote_request_capacity_busy", IpcErrorCode::RemoteRequestCapacityBusy),
        ("review_precompute_capacity_busy", IpcErrorCode::ReviewPrecomputeCapacityBusy),
        ("review_precompute_runtime_unavailable", IpcErrorCode::ReviewPrecomputeRuntimeUnavailable),
        ("view_state_recovery", IpcErrorCode::ViewStateRecovery),
        ("working_file_stale", IpcErrorCode::WorkingFileStale),
        ("working_file_unsupported", IpcErrorCode::WorkingFileUnsupported),
        ("working_file_published", IpcErrorCode::WorkingFilePublished),
        ("working_file", IpcErrorCode::WorkingFile),
        ("file_inspection_refused", IpcErrorCode::FileInspectionRefused),
        ("reset_refused", IpcErrorCode::ResetRefused),
        ("branch_upstream_refused", IpcErrorCode::BranchUpstreamRefused),
        ("branch_rename_refused", IpcErrorCode::BranchRenameRefused),
        ("branch_fast_forward_refused", IpcErrorCode::BranchFastForwardRefused),
        ("branch_mutation_refused", IpcErrorCode::BranchMutationRefused),
        ("tag_exists", IpcErrorCode::TagExists),
        ("ref_write_protected", IpcErrorCode::RefWriteProtected),
        ("ref_old_value_mismatch", IpcErrorCode::RefOldValueMismatch),
        ("tag_target_invalid", IpcErrorCode::TagTargetInvalid),
        ("patch_rejected", IpcErrorCode::PatchRejected),
        ("patch_path_refused", IpcErrorCode::PatchPathRefused),
        ("patch_conflict", IpcErrorCode::PatchConflict),
        ("stage_path_ignored", IpcErrorCode::Staging),
        ("stage_pathspec_unmatched", IpcErrorCode::StagePathspecUnmatched),
        ("stale_hunk_selection", IpcErrorCode::StaleHunkSelection),
        ("worktree_lock_refused", IpcErrorCode::WorktreeLockRefused),
        ("worktree_remove_dirty", IpcErrorCode::WorktreeRemoveDirty),
        ("worktree_remove_ignored", IpcErrorCode::WorktreeRemoveIgnored),
        ("worktree_not_a_working_tree", IpcErrorCode::WorktreeNotAWorkingTree),
        ("worktree_remove_locked", IpcErrorCode::WorktreeRemoveLocked),
        ("worktree_remove_symlink", IpcErrorCode::WorktreeRemoveSymlink),
        ("worktree_staged_deletion_failed", IpcErrorCode::WorktreeStagedDeletionFailed),
        ("worktree_branch_checked_out", IpcErrorCode::Worktree),
        ("revert_refused", IpcErrorCode::RevertRefused),
        ("revert_mainline_required", IpcErrorCode::RevertMainlineRequired),
        ("revert_conflict", IpcErrorCode::RevertConflict),
        ("revert_mainline_invalid", IpcErrorCode::RevertMainlineInvalid),
        ("history_edit_refused", IpcErrorCode::HistoryEditRefused),
        ("history_purge_refused", IpcErrorCode::HistoryPurgeRefused),
        ("history_purge_ref_moved", IpcErrorCode::HistoryPurgeRefMoved),
        ("history_purge_plan_changed", IpcErrorCode::HistoryPurgePlanChanged),
        ("history_purge_malformed_remote_ref", IpcErrorCode::HistoryPurgeMalformedRemoteRef),
        ("review_partially_submitted", IpcErrorCode::ReviewPartiallySubmitted),
        ("review_draft_cleanup_incomplete", IpcErrorCode::ReviewPartiallySubmitted),
        ("branch_removal_backup_ref_malformed", IpcErrorCode::BranchRemovalBackupRefMalformed),
        ("worktree_rollback_failed", IpcErrorCode::WorktreeRollbackFailed),
        ("local_check_cleanup_failed", IpcErrorCode::Worktree),
        ("youtrack_rate_limited", IpcErrorCode::YouTrackRateLimited),
        ("worktree_removal_partially_succeeded", IpcErrorCode::WorktreeRemovalPartiallySucceeded),
        ("review_anchor", IpcErrorCode::ReviewAnchorRejected),
        ("review_capture", IpcErrorCode::ReviewCaptureRejected),
        ("review_repository", IpcErrorCode::ReviewRepositoryRejected),
        ("local_review_refused", IpcErrorCode::LocalReviewRefused),
        ("pull_request_start", IpcErrorCode::PullRequestStartRefused),
        ("review_order_rules", IpcErrorCode::ReviewOrderRulesRejected),
        ("dependency_insights", IpcErrorCode::DependencyInsightsRejected),
        ("stack", IpcErrorCode::Stack),
        ("structural_identity", IpcErrorCode::Validation),
        ("stack_checkout_refresh_failed", IpcErrorCode::Stack),
        ("branch_hygiene", IpcErrorCode::BranchHygiene),
        ("branch_removal", IpcErrorCode::BranchRemoval),
        ("saved_pr_view", IpcErrorCode::SavedPrView),
        ("lease_settlement", IpcErrorCode::LeaseSettlement),
        ("repository_configuration", IpcErrorCode::RepositoryConfiguration),
        ("submodule_url_unusable", IpcErrorCode::SubmoduleUrlUnusable),
        ("subtree_trailer_malformed", IpcErrorCode::SubtreeTrailerMalformed),
        ("subtree_mutation_refused", IpcErrorCode::SubtreeMutationRefused),
        ("subtree_upstream_shared", IpcErrorCode::Conflict),
        ("subtree_merge_conflict", IpcErrorCode::Conflict),
        ("credential_publication_preserved", IpcErrorCode::Conflict),
        ("git_ref_not_found", IpcErrorCode::GitRefNotFound),
        ("submodule_removal_refused", IpcErrorCode::SubmoduleRemovalRefused),
        ("stash_mutation_refused", IpcErrorCode::StashMutationRefused),
        ("subtree_rollback_failed", IpcErrorCode::SubtreeRollbackFailed),
        ("repository_scope_busy", IpcErrorCode::RepositoryScopeBusy),
        ("advisory_corpus_sync_busy", IpcErrorCode::AdvisoryCorpusSyncBusy),
        ("repository_lease_state_unavailable", IpcErrorCode::RepositoryLeaseStateUnavailable),
        ("repository_lease_closed", IpcErrorCode::RepositoryLeaseClosed),
        ("repository_lease_pending", IpcErrorCode::RepositoryLeasePending),
        ("repository_lease_fenced", IpcErrorCode::RepositoryLeaseFenced),
        (
            "repository_lease_malformed_control_record",
            IpcErrorCode::RepositoryLeaseMalformedControlRecord,
        ),
        (
            "repository_lease_foreign_control_record",
            IpcErrorCode::RepositoryLeaseForeignControlRecord,
        ),
        ("repository_lease_not_found", IpcErrorCode::RepositoryLeaseNotFound),
        ("repository_lease_foreign_owner", IpcErrorCode::RepositoryLeaseForeignOwner),
        ("repository_lease_capacity", IpcErrorCode::RepositoryLeaseCapacity),
        ("repository_lease_invalid_input", IpcErrorCode::RepositoryLeaseInvalidInput),
        ("repository_lease_invalid_clock", IpcErrorCode::RepositoryLeaseInvalidClock),
        ("repository_lease_generation_exhausted", IpcErrorCode::RepositoryLeaseGenerationExhausted),
        ("repository_lease_random_unavailable", IpcErrorCode::RepositoryLeaseRandomUnavailable),
        ("feedback_attachment_invalid", IpcErrorCode::FeedbackAttachmentInvalid),
        ("feedback_attachment_limit", IpcErrorCode::FeedbackAttachmentLimit),
        ("feedback_unsupported", IpcErrorCode::FeedbackUnsupported),
        ("feedback_log_unavailable", IpcErrorCode::FeedbackLogUnavailable),
        ("feedback_snapshot_failed", IpcErrorCode::FeedbackSnapshotFailed),
        ("git_exit", IpcErrorCode::Git),
        ("cli_output_closed", IpcErrorCode::CliOutputClosed),
        ("store_closed", IpcErrorCode::StoreClosed),
        ("review_precompute_failed", IpcErrorCode::ReviewPrecomputeFailed),
        ("history_pin_retirement_overflow", IpcErrorCode::HistoryPinRetirementOverflow),
        ("structural_helper_cleanup", IpcErrorCode::StructuralHelperCleanup),
    ];
    assert!(!cases.is_empty());
    assert!(!shared_errors::ERROR_CODES.is_empty());
    assert!(cases.len() >= shared_errors::ERROR_CODES.len());
    assert_eq!(cases.len(), shared_errors::ERROR_CODES.len());
    for code in shared_errors::ERROR_CODES {
        assert_eq!(cases.iter().filter(|(candidate, _)| candidate == code).count(), 1);
    }
    for (code, expected) in cases {
        let class = shared_errors::error_class_for_code(code).unwrap();
        let failure = RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
            id: RequestId::new(1).unwrap(),
            grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(code.to_owned()).unwrap(),
                data: None,
                typed: Some(Box::new(RpcTypedFailure::new(code, class).unwrap())),
                git_exit: None,
            },
        };
        let result = rpc_failure_ipc_error(failure);
        assert_eq!(result.code, expected, "{code}");
        assert_eq!(result.message, code);
    }
}

#[test]
fn agent_history_failures_keep_their_typed_desktop_codes() {
    let cases = [
        ("agent_history_invalid_request", IpcErrorCode::AgentHistoryInvalidRequest),
        (
            "agent_history_invalid_retention_settings",
            IpcErrorCode::AgentHistoryInvalidRetentionSettings,
        ),
        ("agent_history_artifact_missing", IpcErrorCode::AgentHistoryArtifactMissing),
        (
            "agent_history_artifact_digest_mismatch",
            IpcErrorCode::AgentHistoryArtifactDigestMismatch,
        ),
        ("agent_history_artifact_capacity", IpcErrorCode::AgentHistoryArtifactCapacity),
        ("agent_history_storage_unavailable", IpcErrorCode::AgentHistoryStorageUnavailable),
    ];
    for (code, expected) in cases {
        let class = shared_errors::error_class_for_code(code).expect("known history error");
        let failure = RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
            incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned())
                .expect("incarnation"),
            id: RequestId::new(TYPED_FAILURE_REQUEST_ID).expect("request"),
            grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).expect("grant"),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(code.to_owned()).expect("message"),
                data: None,
                typed: Some(Box::new(
                    RpcTypedFailure::new(code, class).expect("typed history error"),
                )),
                git_exit: None,
            },
        };
        assert_eq!(rpc_failure_ipc_error(failure).code, expected, "{code}");
    }
}

#[test]
fn every_agent_tooling_rejection_round_trips_to_its_desktop_code() {
    use shared_errors::{AgentStreamRejection, AgentToolingRejection, Error};
    use shared_types::ipc_refusal::{IpcAgentToolingRefusal, IpcRefusal};

    let reasons = [
        AgentToolingRejection::Denied,
        AgentToolingRejection::StaleGrant,
        AgentToolingRejection::TimedOut,
        AgentToolingRejection::Cancelled,
        AgentToolingRejection::RejectedResult,
        AgentToolingRejection::PathRejected,
        AgentToolingRejection::ModelRejected,
        AgentToolingRejection::ModelUnavailable,
        AgentToolingRejection::LimitExceeded,
        AgentToolingRejection::ProtocolRejected,
        AgentToolingRejection::StreamRejected { cause: AgentStreamRejection::RecordNotJson },
        AgentToolingRejection::ServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected,
    ];
    let code_count =
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("agent_tooling_")).count();
    assert!(code_count > 0);
    assert_eq!(reasons.len(), code_count);
    for reason in reasons {
        let expected = match reason {
            AgentToolingRejection::Denied => IpcErrorCode::AgentToolingDenied,
            AgentToolingRejection::StaleGrant => IpcErrorCode::AgentToolingStaleGrant,
            AgentToolingRejection::TimedOut => IpcErrorCode::AgentToolingTimedOut,
            AgentToolingRejection::Cancelled => IpcErrorCode::AgentToolingCancelled,
            AgentToolingRejection::RejectedResult => IpcErrorCode::AgentToolingRejectedResult,
            AgentToolingRejection::PathRejected => IpcErrorCode::AgentToolingPathRejected,
            AgentToolingRejection::ModelRejected => IpcErrorCode::AgentToolingModelRejected,
            AgentToolingRejection::ModelUnavailable => IpcErrorCode::AgentToolingModelUnavailable,
            AgentToolingRejection::LimitExceeded => IpcErrorCode::AgentToolingLimitExceeded,
            AgentToolingRejection::ProtocolRejected => IpcErrorCode::AgentToolingProtocolRejected,
            AgentToolingRejection::StreamRejected { .. } => {
                IpcErrorCode::AgentToolingStreamRejected
            }
            AgentToolingRejection::ServerActivationRejected => {
                IpcErrorCode::AgentToolingServerActivationRejected
            }
            AgentToolingRejection::ServerLaunchRejected => {
                IpcErrorCode::AgentToolingServerLaunchRejected
            }
        };
        let error = Error::AgentTooling { reason };
        let code = error.code();
        let failure = RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
            id: RequestId::new(TYPED_FAILURE_REQUEST_ID).unwrap(),
            grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(code.to_owned()).unwrap(),
                data: None,
                typed: Some(Box::new(RpcTypedFailure::from_error(&error).unwrap())),
                git_exit: None,
            },
        };
        let wire = serde_json::to_value(failure).unwrap();
        let decoded = serde_json::from_value(wire).unwrap();
        let result = rpc_failure_ipc_error(decoded);
        assert_eq!(result.code, expected, "{code}");
        assert_eq!(
            result.refusal,
            Some(IpcRefusal::AgentTooling { reason: IpcAgentToolingRefusal::from(&reason) })
        );
    }
}

#[test]
fn typed_daemon_refusals_round_trip_each_payload_kind() {
    let cases = [
        (
            "conflict_agent_refused",
            serde_json::json!({"kind": "conflictAgent", "reason": "unavailable"}),
        ),
        (
            "agent_bus_unknown_principal",
            serde_json::json!({"kind": "agentBus", "reason": "unknownPrincipal"}),
        ),
        (
            "agent_run_invalid_request",
            serde_json::json!({"kind": "agentRun", "reason": "invalidRequest"}),
        ),
        ("agent_tooling_denied", serde_json::json!({"kind": "agentTooling", "reason": "denied"})),
        ("flow_agent_run_failed", serde_json::json!({"kind": "flowAgentRunFailed"})),
        ("stash_mutation_refused", serde_json::json!({"kind": "stash", "reason": "entryMoved"})),
        (
            "submodule_url_unusable",
            serde_json::json!({"kind": "submoduleUrl", "reason": "missing"}),
        ),
        (
            "submodule_removal_refused",
            serde_json::json!({"kind": "submoduleRemoval", "reason": "gitmodulesSectionMissing"}),
        ),
        (
            "subtree_mutation_refused",
            serde_json::json!({"kind": "subtreeMutation", "reason": "prefixAbsolute"}),
        ),
        (
            "subtree_trailer_malformed",
            serde_json::json!({"kind": "subtreeTrailer", "reason": "prefixEmpty"}),
        ),
        ("worktree_lock_refused", serde_json::json!({"kind": "worktree", "reason": "lockRefused"})),
        (
            "saved_pr_view",
            serde_json::json!({"kind": "savedPrView", "reason": "notOwnedByAccount"}),
        ),
        ("stack", serde_json::json!({"kind": "stack", "reason": "schemaVersionUnsupported"})),
        (
            "stack_checkout_refresh_failed",
            serde_json::json!({"kind": "stackCheckoutRefreshFailed", "completedPaths": ["done"], "failedPath": "failed", "untouchedPaths": ["pending"]}),
        ),
        (
            "branch_hygiene",
            serde_json::json!({"kind": "branchHygiene", "reason": "baseRefMalformed"}),
        ),
        (
            "branch_upstream_refused",
            serde_json::json!({"kind": "branchUpstream", "reason": "invalidLocalBranch"}),
        ),
        (
            "branch_integration",
            serde_json::json!({"kind": "branchIntegration", "reason": "invalidPair"}),
        ),
        (
            "review_capture",
            serde_json::json!({"kind": "reviewCapture", "reason": "connectionAccountChanged"}),
        ),
        (
            "review_repository",
            serde_json::json!({"kind": "reviewRepository", "reason": {"kind": "offline"}}),
        ),
        (
            "pull_request_start",
            serde_json::json!({"kind": "pullRequestStart", "reason": "disconnectedAccount"}),
        ),
        (
            "review_order_rules",
            serde_json::json!({"kind": "reviewOrderRules", "tableSource": "global", "reason": "unsupportedVersion"}),
        ),
        (
            "dependency_insights",
            serde_json::json!({"kind": "dependencyInsights", "reason": "bundleOverBudget"}),
        ),
        ("repository_lease_busy", serde_json::json!({"kind": "busy", "reason": "repositoryLease"})),
    ];
    let source = syn::parse_file(include_str!("../../../crates/shared-types/src/ipc_refusal.rs"))
        .expect("valid refusal source");
    let population = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "IpcRefusal" => Some(item.variants.len()),
            _ => None,
        })
        .expect("IpcRefusal is declared");
    assert!(population > 1);
    assert_eq!(cases.len(), population);
    for (code, refusal) in cases {
        let class = shared_errors::error_class_for_code(code).expect("known error code");
        let failure = RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
            id: RequestId::new(1).unwrap(),
            grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(code.to_owned()).unwrap(),
                data: None,
                git_exit: None,
                typed: Some(Box::new(RpcTypedFailure::new(code, class).unwrap())),
            },
        };
        let mut wire = serde_json::to_value(failure).unwrap();
        wire["error"]["typed"]["refusal"] = refusal.clone();
        let mut mismatch = wire.clone();
        mismatch["error"]["typed"]["code"] = serde_json::json!("validation");
        mismatch["error"]["typed"]["class"] = serde_json::json!("invalid_input");
        assert!(serde_json::from_value::<RpcErrorResponse>(mismatch).is_err());
        let decoded: RpcErrorResponse = serde_json::from_value(wire).unwrap();
        let desktop = rpc_failure_ipc_error(decoded);
        assert_eq!(desktop.message, code);
        assert_eq!(serde_json::to_value(desktop.refusal).unwrap(), refusal);
    }
}

#[test]
fn daemon_stash_entry_moved_refusal_reaches_the_desktop() {
    let error = Error::StashMutationRefused {
        operation: "apply",
        reason: shared_errors::StashMutationRefusal::EntryMoved {
            index: 0,
            expected_oid: COMMIT_SHA.to_owned(),
            actual_oid: GHOST.to_owned(),
        },
    };
    let typed = RpcTypedFailure::from_error(&error).unwrap();
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(error.to_string()).unwrap(),
            data: None,
            git_exit: None,
            typed: Some(Box::new(typed)),
        },
    };
    let wire = serde_json::to_value(failure).unwrap();
    let refusal = serde_json::json!({"kind": "stash", "reason": "entryMoved"});
    assert_eq!(wire["error"]["typed"]["refusal"], refusal);
    let decoded: RpcErrorResponse = serde_json::from_value(wire).unwrap();
    let desktop = rpc_failure_ipc_error(decoded);
    assert_eq!(serde_json::to_value(desktop.refusal).unwrap(), refusal);
}

#[test]
fn remote_revert_mainline_rpc_codes_keep_desktop_codes() {
    let cases = [
        (RpcFailureCode::RevertMainlineRequired, IpcErrorCode::RevertMainlineRequired),
        (RpcFailureCode::RevertMainlineInvalid, IpcErrorCode::RevertMainlineInvalid),
    ];
    for (code, expected) in cases {
        let failure = RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
            id: RequestId::new(1).unwrap(),
            grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
            error: RpcFailure {
                code,
                message: ProtocolText::try_from("revert mainline failure".to_owned()).unwrap(),
                data: None,
                typed: None,
                git_exit: None,
            },
        };
        let result = rpc_failure_ipc_error(failure);
        assert_eq!(result.code, expected);
        assert_eq!(result.message, "revert mainline failure");
    }
}

#[test]
fn typed_daemon_published_working_file_keeps_its_desktop_error_code() {
    let message = "working file write was published but unconfirmed";
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(message.to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new("working_file_published", shared_errors::ErrorClass::Refused)
                    .unwrap(),
            )),
            git_exit: None,
        },
    };
    let error = rpc_failure_ipc_error(failure);
    assert_eq!(error.code, IpcErrorCode::WorkingFilePublished);
    assert_eq!(error.message, message);
}

#[test]
fn typed_daemon_validation_keeps_its_desktop_error_class() {
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from("validation rejected input".to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new("validation", shared_errors::ErrorClass::InvalidInput)
                    .unwrap(),
            )),
            git_exit: None,
        },
    };
    let error = rpc_failure_ipc_error(failure);
    assert_eq!(error.code, IpcErrorCode::Validation);
    assert_eq!(error.message, "validation rejected input");
}

#[test]
fn typed_daemon_stale_working_file_keeps_its_desktop_error_code() {
    let message = "working file changed on disk";
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(message.to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new("working_file_stale", shared_errors::ErrorClass::Refused)
                    .unwrap(),
            )),
            git_exit: None,
        },
    };
    let error = rpc_failure_ipc_error(failure);
    assert_eq!(error.code, IpcErrorCode::WorkingFileStale);
    assert_eq!(error.message, message);
}

#[test]
fn pre_dispatch_transport_errors_fail_without_claiming_unknown_outcomes() {
    let operation = RepositoryOperation::Transport(pull(PullPolicy::Rebase));
    let lost = transport_reply(Err(transport(CONNECTION_CLOSED)), &operation);
    assert!(matches!(lost, Err(Error::RemoteTransport { .. })));
    assert!(
        matches!(transport_settlement(&lost), Ok(TransportSettlement::Failed { code, .. }) if code == "remote_transport")
    );
    let invalid = Error::Validation { reason: TRANSPORT_JOB.to_owned() };
    let refused = transport_reply(Err(invalid), &operation);
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert!(
        matches!(transport_settlement(&refused), Ok(TransportSettlement::Failed { code, .. }) if code == "validation")
    );
}

#[test]
fn peer_close_before_dispatch_remains_typed() {
    let operation = RepositoryOperation::Transport(pull(PullPolicy::Rebase));
    let reply = transport_reply(Err(Error::RemotePeerClosed), &operation);
    assert!(matches!(reply, Err(Error::RemotePeerClosed)));
    assert!(
        matches!(transport_settlement(&reply), Ok(TransportSettlement::Failed { code, .. }) if code == "remote_peer_closed")
    );
}

#[test]
fn transport_jobs_never_overlap_and_settle_or_abandon_truthfully() {
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let user = JobCancellationReason::RequestedByUser;
    let phase = |jobs: &ReadJobs, job: &JobId| jobs.poll(job, Some(&owner)).unwrap().unwrap().phase;

    let first = job_id(EXCLUSIVE_KEY, 1);
    let (stop, registration) =
        jobs.register(&first, &owner, Weak::new(), false, JobKind::Transport).unwrap();
    let kinds = [JobKind::Read, JobKind::Transport];
    assert_eq!(kinds.len(), 2);
    for kind in kinds {
        let newer = job_id(EXCLUSIVE_KEY, 2);
        let error = refusal(jobs.register(&newer, &owner, Weak::new(), false, kind));
        assert_eq!(error, validation_error(TRANSPORT_RUNNING));
    }
    assert!(!stop.requested());
    assert_eq!(phase(&jobs, &first), JobPhase::Running);
    jobs.settle_transport(&first, registration, TransportSettlement::Succeeded).unwrap();
    assert_eq!(phase(&jobs, &first), JobPhase::Succeeded);
    let again = jobs.settle_transport(&first, registration, TransportSettlement::Succeeded);
    assert_eq!(refusal(again), validation_error(INCONSISTENT));

    let read = job_id(EXCLUSIVE_KEY, 2);
    let (read_stop, read_registration) =
        jobs.register(&read, &owner, Weak::new(), false, JobKind::Read).unwrap();
    let blocked = job_id(EXCLUSIVE_KEY, 3);
    let error = refusal(jobs.register(&blocked, &owner, Weak::new(), false, JobKind::Transport));
    assert_eq!(error, validation_error(TRANSPORT_RUNNING));
    assert!(!read_stop.requested());
    let misuse = jobs.settle_transport(&read, read_registration, TransportSettlement::Succeeded);
    assert_eq!(refusal(misuse), validation_error(INCONSISTENT));
    jobs.complete(&read, read_registration, true, None).unwrap();

    let abandoned = job_id(EXCLUSIVE_KEY, 3);
    let (stop, registration) =
        jobs.register(&abandoned, &owner, Weak::new(), false, JobKind::Transport).unwrap();
    jobs.abandon(&abandoned, registration);
    assert!(stop.requested());
    assert_eq!(phase(&jobs, &abandoned), unknown_phase());

    let cancelled = job_id(EXCLUSIVE_KEY, 4);
    let (stop, registration) =
        jobs.register(&cancelled, &owner, Weak::new(), false, JobKind::Transport).unwrap();
    let request = JobCancelRequest { job: cancelled.clone(), reason: user };
    assert_eq!(jobs.cancel(&request, Some(&owner)).unwrap().unwrap().phase, JobPhase::Running);
    assert!(stop.requested());
    jobs.settle_transport(&cancelled, registration, TransportSettlement::HostCancelled).unwrap();
    assert_eq!(phase(&jobs, &cancelled), cancelled_phase(user));

    let failed = job_id(EXCLUSIVE_KEY, 5);
    let (_, registration) =
        jobs.register(&failed, &owner, Weak::new(), false, JobKind::Transport).unwrap();
    let settlement = TransportSettlement::Failed {
        detail: HOST_BUSY.to_owned(),
        code: "scheduler_saturated".to_owned(),
    };
    jobs.settle_transport(&failed, registration, settlement).unwrap();
    assert_eq!(
        phase(&jobs, &failed),
        JobPhase::Failed {
            detail: HOST_BUSY.to_owned(),
            code: Some("scheduler_saturated".to_owned())
        }
    );
}

#[test]
fn remote_busy_failures_keep_their_pollable_codes() {
    let failure = RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(HOST_BUSY.to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new("scheduler_saturated", shared_errors::ErrorClass::Busy)
                    .unwrap(),
            )),
            git_exit: None,
        },
    };
    let mut jobs = ReadJobs::default();
    let owner = Arc::new(());
    let phase = |jobs: &ReadJobs, job: &JobId| jobs.poll(job, Some(&owner)).unwrap().unwrap().phase;
    let read = job_id(EXCLUSIVE_KEY, 1);
    let (_, read_registration) =
        jobs.register(&read, &owner, Weak::new(), false, JobKind::Read).unwrap();
    jobs.complete(&read, read_registration, true, Some(job_failure(&failure).unwrap())).unwrap();
    assert_eq!(
        phase(&jobs, &read),
        JobPhase::Failed {
            detail: HOST_BUSY.to_owned(),
            code: Some("scheduler_saturated".to_owned())
        }
    );

    let transport = job_id(EXCLUSIVE_KEY, 2);
    let (_, transport_registration) =
        jobs.register(&transport, &owner, Weak::new(), false, JobKind::Transport).unwrap();
    let reply = Ok(TransportReply::Settled(Box::new(RpcResponse::Failure(failure))));
    let settlement = transport_settlement(&reply).unwrap();
    jobs.settle_transport(&transport, transport_registration, settlement).unwrap();
    assert_eq!(
        phase(&jobs, &transport),
        JobPhase::Failed {
            detail: HOST_BUSY.to_owned(),
            code: Some("scheduler_saturated".to_owned())
        }
    );
}
