use crate::GlobalArgs;
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::interrupted;
use crate::reply::{Failure, expect_read, result_mismatch};
use agents::{LeaseService, SystemLeaseClock};
use gitvane_core::conflict_host::{HostClient, HostDispatchError, HostFailure};
use gitvane_core::remote_consent::{ConsentEnvironment, DeploymentConsentService};
use gitvane_core::remote_routing::settle_read;
use gitvane_core::run_host::{self, RunHost, client_hello, read_token};
use providers::git_config_credentials::{CredentialOperationGuard, GitConfigCredentialSource};
use providers_remote::{AuthSecret, ClientInvalidations, RemoteClient, TransportLimits};
use shared_errors::{Error, RemoteConnectError, RemoteProtocolRefusal};
use shared_types::agent_runtime::AgentRun;
use shared_types::endpoint::REMOTE_SCHEME;
use shared_types::preview::{PreviewMappingOutcome, PreviewMappingUnavailable};
use shared_types::remote_connect::SSH_CONFIG_PORT;
use shared_types::remote_consent::RemoteDeploymentTarget;
use shared_types::remote_events::InvalidationKind;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseId};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RequestId, RpcOperation, RpcRequest,
    RpcResponse,
};
use shared_types::remote_workers::WorkerControlOperation;
use shared_types::repository_insights::{OwnershipGaps, RepositoryActivity};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::{
    AgentWorktreeLease, JobCancelRequest, JobId, JobPhase, JobProgress, RepositorySettings,
};
use shared_types::{RepositoryEndpoint, parse_repository_endpoint, repository_endpoint_uri};
use std::collections::HashMap;
use std::io::{ErrorKind, IsTerminal};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::sync::watch;
use workspace_runtime::release_local::ReleaseJobs;
use workspace_runtime::{
    agent_leases::parse_agent_lease_id,
    agent_run_remote::{AgentRunOperation, AgentRunResult},
    code_index::CodeIndexService,
    credential_settlement::settle_credentials_off_runtime,
    daemon_runtime::{
        self, DISCOVERY_TIMEOUT, RUNTIME_INSPECTION_OPERATION, RuntimeBase, RuntimeFault,
        SOCKET_CONNECT_OPERATION, SOCKET_NAME, SocketProbe, TOKEN_NAME, explicit_runtime,
        probe_socket, run_host_directory, runtime_base, runtime_candidates, socket_absent,
    },
    file_hotspots::FileHotspots,
    flow_remote::{FlowOperation, FlowResult},
    graph_cache::GraphCacheService,
    history_index::HistoryIndexService,
    jobs::{
        GitScheduler, JobContext, MutationInterruption, mutation_submission_job,
        named_job_for_request, named_job_for_scope,
    },
    lease_gate::LeaseMutationAdmission,
    live_control::LiveOperation,
    local_check_remote::{LocalCheckOperation, LocalCheckResult},
    mutations::{
        MutationAdmission, MutationOperation, MutationResult, execute_admitted_guarded_mutation,
        execute_guarded_mutation,
    },
    pull_request_snapshot_remote::{PullRequestSnapshotOperation, PullRequestSnapshotResult},
    reads::{ReadOperation, ReadResult, ReadServices, execute_read},
    repository_leases::RepositoryLeaseHandoff,
    repository_operation::{
        REMOTE_JOB_KEY_PREFIX, RepositoryOperation, RepositoryResult, remote_job_id,
    },
    repository_scope::{
        GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
    },
    stack_mutation::execute_guarded_stack_mutation,
    team_document_sync::{PeerDocumentReplica, TeamDocumentSyncOutcome, TeamDocumentSyncRequest},
    transport::{TransportOperation, TransportResult, execute_guarded_transport},
};

const LEASE_CAPACITY: usize = 1;
const CURRENT_DIRECTORY_OPERATION: &str = "cli_current_directory";
const REPOSITORY_SELECTION_OPERATION: &str = "cli_repository_selection";
const PATH_ARGUMENT_OPERATION: &str = "cli_path_argument";
const FORWARDED_START_REFUSED: &str = "gv starts an agent over a forwarded --remote socket only with a consent for that computer: grant it with `gv remote-host consent grant` and pass --ssh-host [USER@]HOST[:PORT]";
const REMOTE_REQUEST_EXCEEDS_LIMIT: &str = "remote request exceeds the negotiated transfer limit";
const LOCAL_ONLY: &str = "this command runs only against a local repository";
const LFS_SSH_HOST_REQUIRED: &str =
    "Git LFS downloads for a repository on another computer require --ssh-host";
const THIS_COMPUTER: &str = "localhost";
const SSH_HOST_REQUIRED: &str = "issue tracker commands on a remote repository require --ssh-host";
const SSH_USER_SEPARATOR: char = '@';
const SSH_HOST_INVALID: &str = "--ssh-host takes a host with an optional user and port";
const HOST_ONLY_PATH: &str = "/";
const MUTATION_COMMAND: &str = "mutation";
const READ_COMMAND: &str = "read";
const REMOTE_INVALIDATION_STATE: &str = "remote invalidation state is unavailable";
const REMOTE_RECOVERY_TIMEOUT: Duration = Duration::from_secs(1);
const REMOTE_RECOVERY_TIMED_OUT: &str = "remote invalidation snapshot timed out";
const REMOTE_RECOVERY_WARNING: &str = "warning: remote invalidation recovery failed";
const REMOTE_RECOVERY_CLOSE_WARNING: &str = "warning: remote recovery connection cleanup failed";
const SETTINGS_COMMAND: &str = "repo.settings";
const TRANSPORT_COMMAND: &str = "transport";
const AGENT_RUN_COMMAND: &str = "agent run";
const FLOW_COMMAND: &str = "flow";
const CHECKS_COMMAND: &str = "checks";
const PR_SNAPSHOT_COMMAND: &str = "pr.snapshot";
const CONFLICT_DISPATCH_COMMAND: &str = "agent conflict dispatch";
const JOB_PROGRESS_COMMAND: &str = "job.progress";
const JOB_NOT_FOUND_CODE: &str = "job_not_found";
const JOB_CANCEL_COMMAND: &str = "job.cancel";
const TOKEN_REMOTE_UNSUPPORTED: &str = "token flags require a local gv process";
const LOCAL_REMOTE: &str = ".";
const DEFAULT_FETCH_REMOTE: &str = "origin";
const FETCH_REMOTE_UNSUPPORTED: &str = "fetch without REMOTE requires a local gv process";
const TOKEN_UPSTREAM_MISSING: &str = "token flags require a branch with a remote upstream";
pub(crate) const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const PATH_OUTSIDE_REPOSITORY: &str = "path must be inside the selected repository";
const PATH_ARGUMENT_HOLDS_SEVERAL: &str =
    "path argument contains whitespace and cannot be read; pass each path as its own argument";
const PATH_CONTAINS_NUL: &str = "path must not contain NUL";
const CURRENT_DIRECTORY_PATHSPEC: &str = ".";
const CURRENT_DIRECTORY_PREFIX: &str = "./";
const AGENT_LEASE_REGISTRY: &str = "agent lease registry";
const HISTORY_SNAPSHOT_CHANGED: &str =
    "history snapshot no longer matches the repository and filter";
const HISTORY_FILTER_UNSUPPORTED: &str =
    "remote history snapshot reads do not support --solo-ref or --hidden-ref";
const HISTORY_SERVICE_MISSING: &str = "local history index service is unavailable";
const HISTORY_SHUTDOWN_OPERATION: &str = "cli_history_shutdown";
const HISTORY_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const DIFF_PROGRESS_POLL: Duration = Duration::from_millis(25);
const DIFF_QUERY_OPERATION: &str = "get_diff";
const DIFF_PROGRESS_LABEL: &str = "Diff progress";
const HISTORY_INDEX_STATE: &str = "commit index progress";
const UNTRUSTED_GUI_HOST: &str = "a GitVane GUI host in a directory that is not private";
const UNREADABLE_GUI_HOST: &str = "a GitVane GUI host that did not answer";
const UNTRUSTED_DAEMON_RUNTIME: &str = "a gitvane-daemon runtime that is not private";
const RUN_HOST_WAITING: &str =
    "Waiting for the older agent run host to end; press Ctrl-C to stop waiting.";
const UNREADABLE_DAEMON: &str = "a gitvane-daemon that did not answer";
const REPOSITORY_LEASE_COMMAND: &str = "agent.lease.repository";
const JOB_STATE: &str = "live job registry";
const JOB_OWNER: &str =
    "the GitVane GUI or a reachable gitvane-daemon; select its runtime with --daemon";
const PREVIEW_MAPPING_COMMAND: &str = "preview.mapping";
const REMOTE_GRANT_UNAVAILABLE_CODE: &str = "repository_not_in_session";

pub(crate) type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

fn print_diff_progress(displayed: &mut Option<(u32, u32)>, progress: &JobProgress) {
    if let Some(total) = progress.total_units
        && std::io::stderr().is_terminal()
    {
        let current = (progress.completed_units, total);
        if *displayed != Some(current) {
            eprintln!("{DIFF_PROGRESS_LABEL}: {}/{}", current.0, current.1);
            *displayed = Some(current);
        }
    }
}

pub enum Target {
    Local(Box<Local>),
    Remote(Box<Remote>),
}

pub struct Local {
    scope: Arc<RepositoryScope>,
    job_admission: RepositoryAdmission,
    common_directory: PathBuf,
    scheduler: GitScheduler,
    services: ReadServices,
    path: PathBuf,
    invocation_directory: PathBuf,
    display_directory: PathBuf,
    owner_runtime: Option<PathBuf>,
    gate: Arc<dyn MutationAdmission>,
    credential_source: Arc<GitConfigCredentialSource>,
    _credential_guard: CredentialOperationGuard,
    keep_markers: bool,
}

pub struct Remote {
    client: Client,
    invalidations: Mutex<ClientInvalidations>,
    recovery_failed: AtomicBool,
    has_changed: AtomicBool,
    grant: RemoteGrantId,
    repository_path: String,
    origin: Origin,
    keep_markers: bool,
}

enum Origin {
    ThisComputer,
    Forwarded { ssh_host: Option<String> },
}

pub struct TransportResponse {
    pub result: TransportResult,
    pub warning: Option<String>,
}

pub enum PathDisplay {
    RootRelative,
    CurrentDirectory { root: PathBuf, directory: PathBuf },
}

impl PathDisplay {
    pub fn path(&self, value: &str) -> Result<String, Failure> {
        match git_engine::readable_path(value) {
            Some(name) => Ok(git_engine::marked_name(value, &self.relative(&name)?)),
            None => self.relative(value),
        }
    }

    fn relative(&self, value: &str) -> Result<String, Failure> {
        let Self::CurrentDirectory { root, directory } = self else {
            return Ok(value.to_owned());
        };
        let target = root.join(value);
        let directory_components: Vec<_> = directory.components().collect();
        let target_components: Vec<_> = target.components().collect();
        let common = directory_components
            .iter()
            .zip(&target_components)
            .take_while(|(left, right)| left == right)
            .count();
        if common == 0 {
            return Err(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() }.into());
        }
        let mut relative = PathBuf::new();
        for _ in &directory_components[common..] {
            relative.push("..");
        }
        for component in &target_components[common..] {
            relative.push(component.as_os_str());
        }
        owned_path_string(&relative)
    }
}

fn announce_reach(operation: &TransportOperation) {
    match operation {
        TransportOperation::Push { .. }
        | TransportOperation::PushRefspec { .. }
        | TransportOperation::PushSubtree { .. }
        | TransportOperation::DeleteRemoteBranch { .. } => interrupted::reaching(interrupted::PUSH),
        TransportOperation::Fetch { .. }
        | TransportOperation::Pull { .. }
        | TransportOperation::PullWithChanges { .. }
        | TransportOperation::PullAbortingConflicts { .. }
        | TransportOperation::Unshallow { .. }
        | TransportOperation::FetchMissing { .. }
        | TransportOperation::PullSubtree { .. }
        | TransportOperation::AddSubtree { .. }
        | TransportOperation::UpdateSubmodule { .. }
        | TransportOperation::AddSubmodule { .. } => interrupted::reaching(interrupted::FETCH),
        TransportOperation::RemoteTip { .. }
        | TransportOperation::RemoteRefs { .. }
        | TransportOperation::TeamDocumentSync { .. } => {}
    }
}

macro_rules! remote_operation {
    ($name:ident($operation:ident: $operation_type:ty) -> $result_type:ty;
        $variant:ident($request:expr); $command:expr;
        |$remote:ident, $result:ident| $valid:expr
    ) => {
        pub async fn $name(&self, $operation: $operation_type) -> Result<$result_type, Failure> {
            let Self::Remote($remote) = self else {
                return Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into());
            };
            match $remote.request(RepositoryOperation::$variant($request)).await? {
                RepositoryResult::$variant($result) if $valid => Ok($result),
                _ => Err(result_mismatch($command)),
            }
        }
    };
}

impl Target {
    pub(crate) async fn conflicted_paths(&self) -> Result<Vec<String>, Failure> {
        let status = self.read(ReadOperation::Status {}).await?.into_status()?;
        Ok(status
            .entries
            .iter()
            .filter(|entry| entry.is_conflicted())
            .map(|entry| crate::views::sanitize(&entry.path))
            .collect())
    }

    pub(crate) fn request_limit(&self) -> usize {
        match self {
            Self::Local(_) => shared_types::remote_protocol::MAX_REQUEST_BYTES,
            Self::Remote(remote) => remote.client.welcome().request_bytes,
        }
    }

    pub(crate) fn request_frame_len(
        &self,
        operation: &RepositoryOperation,
    ) -> Result<Option<usize>, Failure> {
        let Self::Remote(remote) = self else {
            return Ok(None);
        };
        let welcome = remote.client.welcome();
        let request = RpcRequest {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            id: RequestId::new(u64::MAX)?,
            grant_id: remote.grant.clone(),
            method: operation.method(),
            params: operation,
        };
        let bytes = serde_json::to_vec(&request).map_err(|error| Error::Validation {
            reason: format!("log request serialization failed: {error}"),
        })?;
        Ok(Some(bytes.len()))
    }

    pub async fn preview_mapping(&self) -> Result<PreviewMappingOutcome, Failure> {
        match self {
            Self::Local(local) => {
                let data_dir = data_dir::app_data_dir()?;
                let store = store::open_peer_sql_store(&data_dir)?;
                Ok(workspace_runtime::preview_mapping::read_repository(&store, local.path()))
            }
            Self::Remote(remote) => match remote.request(RepositoryOperation::PreviewMapping).await
            {
                Ok(RepositoryResult::PreviewMapping(outcome)) => Ok(outcome),
                Ok(_) => Err(result_mismatch(PREVIEW_MAPPING_COMMAND)),
                Err(error) => match preview_mapping_unavailable(&error) {
                    Some(reason) => Ok(PreviewMappingOutcome::Unavailable(reason)),
                    None => Err(error),
                },
            },
        }
    }

    pub async fn open(global: &GlobalArgs) -> Result<Self, Failure> {
        Self::open_leased(global, None).await
    }

    pub async fn open_leased(
        global: &GlobalArgs,
        lease: Option<Arc<RepositoryLeaseHandoff>>,
    ) -> Result<Self, Failure> {
        match (&global.remote, &global.grant, lease) {
            (Some(_), Some(_), Some(_)) => {
                Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into())
            }
            (Some(runtime), Some(label), None) => {
                let mut remote =
                    Box::pin(Remote::open(runtime, label, global.ssh_host.as_deref())).await?;
                remote.keep_markers = global.keep_markers;
                Ok(Self::Remote(Box::new(remote)))
            }
            (_, _, lease) => {
                let (repository, invocation_directory, display_directory) =
                    repository_directory(global)?;
                let mut local = Local::open(
                    repository,
                    invocation_directory,
                    display_directory,
                    global.interactive_credentials,
                    global.repo.is_none(),
                    lease,
                )?;
                local.owner_runtime = global.daemon.clone();
                local.keep_markers = global.keep_markers;
                Ok(Self::Local(Box::new(local)))
            }
        }
    }

    pub fn local(&self) -> Result<&Local, Failure> {
        match self {
            Self::Local(local) => Ok(local),
            Self::Remote(_) => Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into()),
        }
    }

    pub fn repository_path(&self) -> Result<&str, Failure> {
        match self {
            Self::Local(local) => local.repository_path(),
            Self::Remote(remote) => Ok(&remote.repository_path),
        }
    }

    pub fn tracker_repository(&self, ssh_host: Option<&str>) -> Result<String, Failure> {
        match self {
            Self::Local(local) => Ok(local.repository_path()?.to_owned()),
            Self::Remote(remote) => {
                let ssh_host = ssh_host
                    .ok_or_else(|| Error::Validation { reason: SSH_HOST_REQUIRED.to_owned() })?;
                let (_, host) = split_ssh_user(ssh_host);
                Ok(remote_tracker_repository(host, &remote.repository_path)?)
            }
        }
    }

    pub fn has_changed_remote(&self) -> bool {
        match self {
            Self::Local(_) => false,
            Self::Remote(remote) => remote.has_changed.load(Ordering::Acquire),
        }
    }

    pub fn remote_workspace(&self) -> Result<String, Failure> {
        let Self::Remote(remote) = self else {
            return Err(Error::RepositoryNotInSession { path: None }.into());
        };
        let host = match &remote.origin {
            Origin::ThisComputer => THIS_COMPUTER,
            Origin::Forwarded { ssh_host } => {
                let ssh_host = ssh_host.as_deref().ok_or_else(|| Error::Validation {
                    reason: LFS_SSH_HOST_REQUIRED.to_owned(),
                })?;
                split_ssh_user(ssh_host).1
            }
        };
        Ok(remote_tracker_repository(host, &remote.repository_path)?)
    }

    pub fn path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => local.path_argument(value),
            Self::Remote(_) => Ok(normalized_remote_pathspec(value)),
        }
    }

    pub async fn path_exists(&self, value: &str) -> Result<bool, Failure> {
        match self {
            Self::Local(local) => match local.path.join(value).symlink_metadata() {
                Ok(_) => Ok(true),
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
                {
                    Ok(false)
                }
                Err(error) => Err(path_argument_failure(value, local.path.join(value), &error)),
            },
            Self::Remote(_) => {
                let mut current = PathBuf::new();
                let mut components = Path::new(value).components().peekable();
                while let Some(component) = components.next() {
                    current.push(component.as_os_str());
                    let path = current.to_str().ok_or_else(|| Error::Validation {
                        reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                    })?;
                    let is_leaf = components.peek().is_none();
                    let requires_directory = !is_leaf || value.ends_with('/');
                    match self.read(ReadOperation::WorkingFile { path: path.to_owned() }).await? {
                        ReadResult::WorkingFile(shared_types::WorkingFileRead::Unavailable {
                            reason: shared_types::WorkingFileUnavailable::Missing,
                            ..
                        }) => return Ok(false),
                        ReadResult::WorkingFile(shared_types::WorkingFileRead::Unavailable {
                            reason: shared_types::WorkingFileUnavailable::NotRegularFile,
                            ..
                        }) => {
                            let result = self
                                .read(ReadOperation::StatusSnapshot {
                                    paths: vec![path.to_owned()],
                                })
                                .await?;
                            expect_read!(result, StatusSnapshot(snapshot), PATH_ARGUMENT_OPERATION);
                            let identity = snapshot
                                .identities
                                .into_iter()
                                .find(|entry| entry.path == path)
                                .ok_or_else(|| result_mismatch(PATH_ARGUMENT_OPERATION))?;
                            if identity.workdir_oid.is_some() {
                                return Ok(is_leaf && !requires_directory);
                            }
                            if is_leaf {
                                return Ok(true);
                            }
                        }
                        ReadResult::WorkingFile(_) => return Ok(is_leaf && !requires_directory),
                        _ => return Err(result_mismatch(PATH_ARGUMENT_OPERATION)),
                    }
                }
                Ok(false)
            }
        }
    }

    pub fn conflict_path_argument(&self, value: &str) -> Result<String, Failure> {
        match (self, self.path_display()?) {
            (Self::Local(local), PathDisplay::CurrentDirectory { directory, .. }) => {
                local.path_argument_from(&directory, value)
            }
            _ => self.repository_path_argument(value),
        }
    }

    pub fn subproject_path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => local.subproject_path_argument(value),
            Self::Remote(_) => Ok(normalized_remote_pathspec(value)),
        }
    }

    pub fn repository_path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => local.repository_path_argument(value),
            Self::Remote(_) => Ok(normalized_remote_pathspec(value)),
        }
    }

    pub fn repository_tree_path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => lexical_repository_path(&local.path, value),
            Self::Remote(remote) => {
                lexical_repository_path(Path::new(&remote.repository_path), value)
            }
        }
    }

    pub fn worktree_path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => local.worktree_path_argument(value),
            Self::Remote(_) => Ok(value.to_owned()),
        }
    }

    pub fn worktree_read_path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => {
                let supplied = Path::new(value);
                let path = if supplied.is_absolute() {
                    supplied.to_path_buf()
                } else {
                    local.invocation_directory.join(supplied)
                };
                let canonical = match path.canonicalize() {
                    Ok(canonical) => canonical,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::NotFound | ErrorKind::NotADirectory
                        ) =>
                    {
                        canonicalize_argument_path(&path)?
                    }
                    Err(error) if error.kind() == ErrorKind::PermissionDenied => path,
                    Err(_) => return Err(Error::RepositoryPathUnavailable { path }.into()),
                };
                owned_path_string(&canonical)
            }
            Self::Remote(_) => Ok(value.to_owned()),
        }
    }

    pub fn path_display(&self) -> Result<PathDisplay, Failure> {
        match self {
            Self::Remote(_) => Ok(PathDisplay::RootRelative),
            Self::Local(local) => {
                let path = local.repository_path()?;
                if local.display_directory.starts_with(&local.path)
                    && git_engine::status_relative_paths(path)?
                {
                    Ok(PathDisplay::CurrentDirectory {
                        root: local.path.clone(),
                        directory: local.display_directory.clone(),
                    })
                } else {
                    Ok(PathDisplay::RootRelative)
                }
            }
        }
    }

    pub async fn read_code(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        let Self::Local(local) = self else {
            return self.read(operation).await;
        };
        if let Some(app) = running_app().await? {
            match app.read(local.path.clone(), operation.clone()).await {
                Ok(result) => {
                    result.validate_indexed_history(&operation)?;
                    return Ok(result);
                }
                Err(error) if error.repository_not_open() => {}
                Err(HostDispatchError::Unavailable(_)) => {}
                Err(HostDispatchError::Failure(failure)) => return Err(host_failure(failure)),
            }
        }
        let daemon =
            Remote::discover_for_repository_at(&local.path, local.owner_runtime.as_deref()).await?;
        let Some(daemon) = daemon else {
            return local.read(operation).await;
        };
        let daemon = Self::Remote(Box::new(daemon));
        let read = daemon.read(operation).await;
        let closed = daemon.close().await;
        Failure::settle(read, closed)
    }

    pub async fn rejected_push(
        &self,
        request: shared_types::PushRefspecRequest,
        token: &TokenArgs,
    ) -> Result<ReadResult, Failure> {
        let operation = ReadOperation::RejectedPush {
            request: request.clone(),
            list_limit: git_engine::PUSH_LOSS_LIST_LIMIT,
        };
        let Self::Local(local) = self else { return self.read(operation).await };
        let transport = TransportOperation::PushRefspec { request };
        let credentials =
            if token.selected() { local.credentials(&transport, token)? } else { None };
        let mut services = local.services.clone();
        services.remote_credentials = Some(match credentials {
            Some(source) => source,
            None => local.default_credentials(),
        });
        Ok(execute_read(
            local.scope(),
            &local.scheduler,
            services,
            local.path.clone(),
            operation,
            None,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .await?)
    }

    pub async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        match self {
            Self::Local(local) => local.read(operation).await,
            Self::Remote(remote) => {
                let request = operation.remote_history_request()?;
                Ok(settle_read(
                    remote.request(RepositoryOperation::Read(request)).await?,
                    &operation,
                )?)
            }
        }
    }

    pub async fn read_diff_with_progress(
        &self,
        operation: ReadOperation,
    ) -> Result<ReadResult, Failure> {
        match self {
            Self::Local(local) => local.read_diff_with_progress(operation).await,
            Self::Remote(remote) => {
                let request = operation.remote_history_request()?;
                let (sender, receiver) = tokio::sync::oneshot::channel();
                let read = remote.request_with_id(RepositoryOperation::Read(request), sender);
                tokio::pin!(read);
                let job = tokio::select! {
                    id = receiver => match id {
                        Ok(id) => remote_job_id(
                            &remote.client.welcome().session_id,
                            &id.value().to_string(),
                        ),
                        Err(_) => return Ok(settle_read((&mut read).await?, &operation)?),
                    },
                    result = &mut read => return Ok(settle_read(result?, &operation)?),
                };
                let mut interval = tokio::time::interval(DIFF_PROGRESS_POLL);
                let mut displayed = None;
                loop {
                    tokio::select! {
                        result = &mut read => {
                            self.report_remote_diff_progress(&job, &mut displayed).await?;
                            return Ok(settle_read(result?, &operation)?);
                        }
                        _ = interval.tick() => {
                            self.report_remote_diff_progress(&job, &mut displayed).await?;
                        }
                    }
                }
            }
        }
    }

    async fn report_remote_diff_progress(
        &self,
        job: &JobId,
        displayed: &mut Option<(u32, u32)>,
    ) -> Result<(), Failure> {
        match self.job_progress(job).await {
            Ok(progress) => print_diff_progress(displayed, &progress),
            Err(error) if error.code() == JOB_NOT_FOUND_CODE => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub async fn repository_settings(
        &self,
        operation: RepositorySettingsOperation,
    ) -> Result<RepositorySettings, Failure> {
        let result = match self {
            Self::Local(local) => {
                let remote =
                    Remote::discover_for_repository_at(&local.path, local.owner_runtime.as_deref())
                        .await?
                        .ok_or(Error::RemoteSessionUnavailable)?;
                let output = remote.request(RepositoryOperation::Settings(operation)).await;
                let closed = remote.close().await;
                Failure::settle(output, closed)?
            }
            Self::Remote(remote) => {
                remote.request(RepositoryOperation::Settings(operation)).await?
            }
        };
        match result {
            RepositoryResult::Settings(settings) => Ok(settings),
            _ => Err(result_mismatch(SETTINGS_COMMAND)),
        }
    }

    pub fn daemon_runtime(&self) -> Option<&Path> {
        match self {
            Self::Local(local) => local.owner_runtime.as_deref(),
            Self::Remote(_) => None,
        }
    }

    pub fn remote_settings_target(&self) -> bool {
        match self {
            Self::Local(local) => local.owner_runtime.is_some(),
            Self::Remote(_) => true,
        }
    }

    remote_operation! {
        agent_run(operation: AgentRunOperation) -> AgentRunResult;
        AgentRun(operation); AGENT_RUN_COMMAND;
        |remote, result| true
    }

    remote_operation! {
        flow(operation: FlowOperation) -> FlowResult;
        Flow(operation.clone()); FLOW_COMMAND;
        |remote, result| result.matches(&operation, &remote.repository_path)
    }

    remote_operation! {
        local_check(operation: LocalCheckOperation) -> LocalCheckResult;
        LocalCheck(operation.clone()); CHECKS_COMMAND;
        |remote, result| result.matches(&operation)
    }

    remote_operation! {
        pull_request_snapshot(operation: PullRequestSnapshotOperation) -> PullRequestSnapshotResult;
        PullRequestSnapshot(operation.clone()); PR_SNAPSHOT_COMMAND;
        |remote, result| result.matches(&operation)
    }

    pub async fn indexed_read(
        &self,
        operation: ReadOperation,
        seed_filter: Option<shared_types::GraphSeedFilter>,
    ) -> Result<ReadResult, Failure> {
        operation.validate_indexed_history()?;
        if matches!(
            &operation,
            ReadOperation::CurrentFileHotspots { .. }
                | ReadOperation::CurrentOwnershipGaps { .. }
                | ReadOperation::RepositoryActivity { .. }
        ) {
            let mut changes = self.index_changes()?;
            loop {
                let result = self.read(operation.clone()).await?;
                if !awaits_history(&result) {
                    return Ok(result);
                }
                changes.changed_within(HISTORY_RETRY_INTERVAL).await?;
            }
        }
        let local = match self {
            Self::Local(local) => local,
            Self::Remote(_) if seed_filter.is_some() => {
                return Err(
                    Error::Validation { reason: HISTORY_FILTER_UNSUPPORTED.to_owned() }.into()
                );
            }
            Self::Remote(_) => return self.read(operation).await,
        };
        let snapshot = match &operation {
            ReadOperation::CommitIndexProgress { snapshot } => {
                return local.host_index_progress(snapshot, seed_filter.as_ref()).await;
            }
            ReadOperation::CommitIndexStatus { .. } => {
                expect_read!(self.read(operation).await?, CommitIndexStatus(started), READ_COMMAND);
                return Ok(ReadResult::CommitIndexStatus(
                    self.wait_history(&started.snapshot).await?,
                ));
            }
            ReadOperation::CommitRange { snapshot, .. }
            | ReadOperation::CommitPosition { snapshot, .. }
            | ReadOperation::FileHotspots { snapshot, .. }
            | ReadOperation::GraphDateMap { snapshot }
            | ReadOperation::GraphDateSelection { snapshot, .. }
            | ReadOperation::GraphHeatRange { snapshot, .. } => snapshot,
            _ => return Err(result_mismatch(READ_COMMAND)),
        };
        let started = self
            .read(ReadOperation::CommitIndexStatus { seed_filter, retry_failed: false })
            .await?;
        expect_read!(started, CommitIndexStatus(started), READ_COMMAND);
        if started.snapshot != *snapshot {
            return Err(Error::Validation { reason: HISTORY_SNAPSHOT_CHANGED.to_owned() }.into());
        }
        self.wait_history(snapshot).await?;
        self.read(operation).await
    }

    pub async fn wait_history(
        &self,
        snapshot: &str,
    ) -> Result<shared_types::HistoryIndexStatus, Failure> {
        let mut changes = self.index_changes()?;
        loop {
            let result = self
                .read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
                .await?;
            expect_read!(result, CommitIndexProgress(progress), READ_COMMAND);
            if progress.is_complete {
                return Ok(progress);
            }
            changes.changed_within(HISTORY_RETRY_INTERVAL).await?;
        }
    }

    pub fn index_changes(&self) -> Result<IndexChanges<'_>, Error> {
        Ok(match self {
            Self::Local(local) => IndexChanges::Local(local.history_index()?.subscribe_progress()),
            Self::Remote(remote) => IndexChanges::Remote { remote, seen: None },
        })
    }

    pub async fn agent_leases(&self) -> Result<Vec<AgentWorktreeLease>, Failure> {
        match self {
            Self::Local(local) => local.repository_leases().await,
            Self::Remote(remote) => {
                match remote
                    .request(RepositoryOperation::LeaseControl(LeaseControlOperation::List {}))
                    .await?
                {
                    RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
                        Ok(leases.leases().to_vec())
                    }
                    _ => Err(result_mismatch("agent.lease.list")),
                }
            }
        }
    }

    pub async fn repository_leases(&self) -> Result<Vec<AgentWorktreeLease>, Failure> {
        match self {
            Self::Local(local) => local.repository_leases().await,
            Self::Remote(remote) => remote.repository_leases().await,
        }
    }

    pub async fn break_agent_lease(&self, lease_id: &str) -> Result<(), Failure> {
        match self {
            Self::Local(local) => {
                parse_agent_lease_id(lease_id)?;
                let host = local_agent_lease_host().await?;
                host.break_agent_lease(local.path().to_path_buf(), lease_id.to_owned())
                    .await
                    .map_err(agent_lease_host_error)
            }
            Self::Remote(remote) => {
                let lease_id = RemoteLeaseId::try_from(lease_id.to_owned())?;
                match remote
                    .request(RepositoryOperation::LeaseControl(LeaseControlOperation::Break {
                        lease_id,
                    }))
                    .await?
                {
                    RepositoryResult::LeaseControl(LeaseControlResult::BreakRequested {
                        ..
                    }) => Ok(()),
                    _ => Err(result_mismatch("agent.lease.break")),
                }
            }
        }
    }

    pub async fn job_progress(&self, job: &JobId) -> Result<JobProgress, Failure> {
        let result = match self {
            Self::Local(local) => {
                match local.scope.with_valid_admission(&local.job_admission, || {
                    local.scheduler.poll_for_repository(job, local.job_admission.common())
                }) {
                    Ok(progress) => return Ok(progress),
                    Err(Error::JobNotFound { .. }) => {}
                    Err(error) => return Err(error.into()),
                }
                let remote = local.job_owner(job).await?;
                remote.request(RepositoryOperation::JobProgress(job.clone())).await?
            }
            Self::Remote(remote) => {
                remote.request(RepositoryOperation::JobProgress(job.clone())).await?
            }
        };
        match result {
            RepositoryResult::JobProgress(progress) if &progress.job == job => Ok(progress),
            _ => Err(result_mismatch(JOB_PROGRESS_COMMAND)),
        }
    }

    pub async fn cancel_job(&self, request: &JobCancelRequest) -> Result<JobProgress, Failure> {
        let current = self.job_progress(&request.job).await?;
        if !matches!(&current.phase, JobPhase::Queued | JobPhase::Running) {
            return Ok(current);
        }
        let result = match self {
            Self::Local(local) => {
                if !request.job.query_key.starts_with(REMOTE_JOB_KEY_PREFIX) {
                    return local
                        .scope
                        .with_valid_admission(&local.job_admission, || {
                            local
                                .scheduler
                                .cancel_for_repository(request, local.job_admission.common())
                        })
                        .map_err(Into::into);
                }
                let remote = local.job_owner(&request.job).await?;
                remote.request(RepositoryOperation::JobCancel(request.clone())).await?
            }
            Self::Remote(remote) => {
                remote.request(RepositoryOperation::JobCancel(request.clone())).await?
            }
        };
        match result {
            RepositoryResult::JobCancel(progress) if progress.job == request.job => Ok(progress),
            _ => Err(result_mismatch(JOB_CANCEL_COMMAND)),
        }
    }

    fn keeps_markers(&self) -> bool {
        match self {
            Self::Local(local) => local.keep_markers,
            Self::Remote(remote) => remote.keep_markers,
        }
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        let operation = if self.keeps_markers() { operation.keeping_markers() } else { operation };
        match self {
            Self::Local(local) => local.mutate(operation).await,
            Self::Remote(remote) => {
                match remote.request(RepositoryOperation::Mutation(operation)).await? {
                    RepositoryResult::Mutation(result) => Ok(result),
                    _ => Err(result_mismatch(MUTATION_COMMAND)),
                }
            }
        }
    }

    pub async fn update_mcp_submodule(
        &self,
        submodule_path: String,
    ) -> Result<MutationResult, Failure> {
        let operation = MutationOperation::UpdateSubmoduleToRecordedCommit {
            submodule_path: submodule_path.clone(),
        };
        let Self::Local(local) = self else {
            return self.mutate(operation).await;
        };
        let repository = local
            .path
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: local.path.clone() })?;
        let source = git_engine::submodule_update_source(repository, &submodule_path)?
            .ok_or(Error::RepositoryNotInSession { path: None })?;
        let endpoint = parse_repository_endpoint(&source)
            .map_err(|_| Error::RepositoryNotInSession { path: None })?;
        let path = endpoint
            .local_path()
            .filter(|path| path.is_absolute())
            .ok_or(Error::RepositoryNotInSession { path: None })?;
        let canonical = path
            .canonicalize()
            .map_err(|_| Error::RepositoryPathUnavailable { path: path.to_path_buf() })?;
        let source_admission = Arc::new(local.scope.admit(&canonical)?);
        local.scope.validate_repository_admission(&source_admission)?;
        let bound_source = canonical
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: canonical.clone() })?
            .to_owned();
        let source_scope = local.scope();
        Ok(execute_admitted_guarded_mutation(
            local.scope(),
            &local.scheduler,
            local.admission()?,
            Arc::clone(&local.gate),
            workspace_runtime::mutations::AdmittedMutationRequest {
                operation,
                job: None,
                environment: git_engine::GitEnvironmentPolicy::HonourCaller,
                submodule_source: Some(bound_source),
                data_dir: data_dir::app_data_dir()?,
            },
            move || source_scope.validate_repository_admission(&source_admission),
        )
        .await?)
    }

    fn local_path(&self, unsupported: &str) -> Result<&str, Failure> {
        match self {
            Self::Local(local) => local.repository_path(),
            Self::Remote(_) => Err(Error::Validation { reason: unsupported.to_owned() }.into()),
        }
    }

    pub fn push_identity(
        &self,
        remote_name: &str,
    ) -> Result<Option<git_engine::RemoteIdentity>, Failure> {
        let path = self.local_path(TOKEN_REMOTE_UNSUPPORTED)?;
        Ok(git_engine::configured_remote_credential_identity(
            path,
            remote_name,
            git_engine::RemoteIntent::Push,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )?)
    }

    pub fn configured_fetch_remote(&self) -> Result<String, Failure> {
        let path = self.local_path(FETCH_REMOTE_UNSUPPORTED)?;
        let remote =
            git_engine::pull_remote_name(path, git_engine::GitEnvironmentPolicy::HonourCaller)?;
        Ok(match remote {
            Some(remote) if remote != LOCAL_REMOTE => remote,
            _ => DEFAULT_FETCH_REMOTE.to_owned(),
        })
    }

    pub async fn transport(
        &self,
        operation: TransportOperation,
        token: &TokenArgs,
    ) -> Result<TransportResponse, Failure> {
        announce_reach(&operation);
        match self {
            Self::Local(local) => local.transport(operation, token).await,
            Self::Remote(remote) => {
                if token.selected() {
                    return Err(
                        Error::Validation { reason: TOKEN_REMOTE_UNSUPPORTED.to_owned() }.into()
                    );
                }
                match remote.request(RepositoryOperation::Transport(operation)).await? {
                    RepositoryResult::Transport(result) => {
                        Ok(TransportResponse { result, warning: None })
                    }
                    _ => Err(result_mismatch(TRANSPORT_COMMAND)),
                }
            }
        }
    }

    pub async fn conflict_dispatch(
        &self,
        operation_id: String,
        branch_name: String,
        account_id: String,
        model_id: String,
    ) -> Result<AgentRun, Failure> {
        let Self::Remote(remote) = self else {
            return Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into());
        };
        remote.conflict_dispatch(operation_id, branch_name, account_id, model_id).await
    }

    pub async fn close(self) -> Result<(), shared_errors::Error> {
        match self {
            Self::Local(local) => {
                let history = Arc::clone(local.history_index()?);
                tokio::task::spawn_blocking(move || history.shutdown()).await.map_err(|error| {
                    Error::Repo {
                        operation: HISTORY_SHUTDOWN_OPERATION,
                        path: Some(local.path.clone()),
                        detail: error.to_string(),
                    }
                })?
            }
            Self::Remote(remote) => remote.close().await,
        }
    }
}

pub enum IndexChanges<'a> {
    Local(watch::Receiver<HashMap<String, u64>>),
    Remote { remote: &'a Remote, seen: Option<u64> },
}

impl IndexChanges<'_> {
    pub async fn changed(&mut self) -> Result<(), Failure> {
        match self {
            Self::Local(changes) => {
                changes.changed().await.map_err(|_| Error::HistoryIndexServiceStopped.into())
            }
            Self::Remote { remote, seen } => {
                let operation = RepositoryOperation::IndexProgress { seen: *seen };
                let RepositoryResult::IndexProgress { generation } =
                    remote.request(operation).await?
                else {
                    return Err(result_mismatch(READ_COMMAND));
                };
                *seen = generation;
                Ok(())
            }
        }
    }

    pub async fn changed_within(&mut self, budget: Duration) -> Result<(), Failure> {
        match tokio::time::timeout(budget, self.changed()).await {
            Ok(outcome) => outcome,
            Err(_) => Ok(()),
        }
    }
}

fn awaits_history(result: &ReadResult) -> bool {
    matches!(
        result,
        ReadResult::FileHotspots(FileHotspots::IndexBuilding | FileHotspots::SnapshotReplaced)
            | ReadResult::OwnershipGaps(
                OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced
            )
            | ReadResult::RepositoryActivity(RepositoryActivity::Building)
    )
}

pub fn preview_mapping_unavailable(error: &Failure) -> Option<PreviewMappingUnavailable> {
    if error.code() == REMOTE_GRANT_UNAVAILABLE_CODE {
        return Some(PreviewMappingUnavailable::RemoteAuthorization);
    }
    if shared_errors::is_repository_unavailable_code(error.code()) {
        return Some(PreviewMappingUnavailable::Repository);
    }
    if error.code() == Error::RemotePeerClosed.code()
        || error.code() == Error::RemoteSessionUnavailable.code()
    {
        return Some(PreviewMappingUnavailable::RemoteSession);
    }
    None
}

async fn local_agent_lease_host() -> Result<HostClient, Failure> {
    live_agent_lease_host().await?.ok_or_else(agent_lease_registry_unavailable)
}

async fn live_agent_lease_host() -> Result<Option<HostClient>, Failure> {
    let data_dir = data_dir::app_data_dir()?;
    HostClient::discover(data_dir).await.map_err(|error| match error {
        Error::ProcessStateUnavailable { .. } | Error::AgentLeaseOwnerStale => {
            Failure::Local(error)
        }
        _ => agent_lease_registry_untrusted(),
    })
}

fn agent_lease_registry_untrusted() -> Failure {
    Error::ProcessStateUnavailable { state: AGENT_LEASE_REGISTRY, owner: UNTRUSTED_GUI_HOST }.into()
}

fn agent_lease_registry_unavailable() -> Failure {
    Error::AgentLeaseOwnerStale.into()
}

fn agent_lease_host_error(error: HostDispatchError) -> Failure {
    match error {
        HostDispatchError::Unavailable(Error::AgentLeaseOwnerStale) => {
            Error::AgentLeaseOwnerStale.into()
        }
        HostDispatchError::Unavailable(_) => Error::ProcessStateUnavailable {
            state: AGENT_LEASE_REGISTRY,
            owner: UNREADABLE_GUI_HOST,
        }
        .into(),
        HostDispatchError::Failure(failure) => host_failure(failure),
    }
}

fn host_failure(failure: HostFailure) -> Failure {
    Failure::Host { code: failure.code, class: failure.class.into(), message: failure.message }
}

async fn running_app() -> Result<Option<HostClient>, Failure> {
    match HostClient::discover(data_dir::app_data_dir()?).await {
        Err(
            Error::AgentLeaseOwnerStale
            | Error::ProcessStateUnavailable { .. }
            | Error::AgentRun { .. },
        ) => Ok(None),
        found => Ok(found?),
    }
}

fn owned_path_string(path: &Path) -> Result<String, Failure> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }.into())
}

fn normalized_remote_pathspec(value: &str) -> String {
    if value == CURRENT_DIRECTORY_PATHSPEC {
        return String::new();
    }
    match value.strip_prefix(CURRENT_DIRECTORY_PREFIX) {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => value.to_owned(),
    }
}

pub fn remote_tracker_repository(ssh_host: &str, path: &str) -> shared_errors::Result<String> {
    match parse_repository_endpoint(&format!("{REMOTE_SCHEME}://{ssh_host}{HOST_ONLY_PATH}"))? {
        RepositoryEndpoint::Remote { host, port, path: rest } if rest == HOST_ONLY_PATH => {
            repository_endpoint_uri(&RepositoryEndpoint::Remote {
                host,
                port,
                path: path.to_owned(),
            })
        }
        _ => Err(Error::Validation { reason: SSH_HOST_INVALID.to_owned() }),
    }
}

fn lexical_repository_path(root: &Path, value: &str) -> Result<String, Failure> {
    if value.contains('\0') {
        return Err(Error::Validation { reason: PATH_CONTAINS_NUL.to_owned() }.into());
    }
    let supplied = Path::new(value);
    let relative = if supplied.is_absolute() {
        supplied
            .strip_prefix(root)
            .map_err(|_| Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })?
    } else {
        supplied
    };
    let mut normalized = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if normalized.pop() => {}
            Component::Normal(segment) => normalized.push(segment),
            _ => {
                return Err(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() }.into());
            }
        }
    }
    owned_path_string(&normalized)
}

fn repository_directory(global: &GlobalArgs) -> Result<(PathBuf, PathBuf, PathBuf), Failure> {
    let current = std::env::current_dir().map_err(|error| {
        Failure::Local(Error::Repo {
            operation: CURRENT_DIRECTORY_OPERATION,
            path: None,
            detail: error.to_string(),
        })
    })?;
    let current = current.canonicalize().map_err(|error| Error::Repo {
        operation: CURRENT_DIRECTORY_OPERATION,
        path: Some(current),
        detail: error.to_string(),
    })?;
    match &global.repo {
        Some(path) => {
            let selected = canonicalized_repository_path(path, path.canonicalize())?;
            let root = git_engine::discover_repository_root(&selected, false)
                .map_err(git_engine::explain_missing_repository)?;
            Ok((root, selected, current))
        }
        None => {
            let root = git_engine::discover_repository_root(&current, true)
                .map_err(git_engine::explain_missing_repository)?;
            let invocation =
                if current.starts_with(&root) { current.clone() } else { root.clone() };
            Ok((root, invocation, current))
        }
    }
}

pub fn canonicalized_repository_path(
    path: &Path,
    canonical: std::io::Result<PathBuf>,
) -> Result<PathBuf, Failure> {
    canonical.map_err(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied => {
            Error::RepositoryPathUnavailable { path: path.to_path_buf() }.into()
        }
        _ => Error::Repo {
            operation: REPOSITORY_SELECTION_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        }
        .into(),
    })
}

impl Local {
    async fn repository_leases(&self) -> Result<Vec<AgentWorktreeLease>, Failure> {
        let mut leases = Vec::new();
        if let Some(host) = live_agent_lease_host().await? {
            match host.agent_leases(self.path.clone()).await {
                Err(error) if error.repository_not_open() => {}
                listed => leases.extend(listed.map_err(agent_lease_host_error)?),
            }
        }
        let daemon = Remote::discover_for_repository_with_lease_guard(
            &self.path,
            self.owner_runtime.as_deref(),
        )
        .await?;
        if let Some(remote) = daemon {
            let listed = remote.repository_leases().await;
            let closed = remote.close().await;
            for lease in Failure::settle(listed, closed)? {
                if !leases.iter().any(|known| known.lease_id == lease.lease_id) {
                    leases.push(lease);
                }
            }
        }
        Ok(leases)
    }

    pub fn scheduler(&self) -> &GitScheduler {
        &self.scheduler
    }

    pub fn open(
        repository: PathBuf,
        invocation_directory: PathBuf,
        display_directory: PathBuf,
        interactive_credentials: bool,
        honor_repository_environment: bool,
        lease: Option<Arc<RepositoryLeaseHandoff>>,
    ) -> Result<Self, Failure> {
        let canonical =
            canonicalized_repository_path(&repository, std::fs::canonicalize(&repository))?;
        git_engine::configure_repository_selection(&canonical, honor_repository_environment)?;
        let identity = repository_identity_from_directory(&canonical)?;
        let scope = Arc::new(RepositoryScope::default());
        scope.grant_repository_identity(identity, &canonical, GrantSource::HostConfiguration)?;
        let job_admission = scope.admit(&canonical)?;
        let common_directory = job_admission.common().to_path_buf();
        let leases = LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock))
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        let admission = LeaseMutationAdmission::new(Arc::clone(&scope), Arc::new(leases));
        let gate = Arc::new(match lease {
            Some(handoff) => admission.with_handoff(handoff),
            None => admission,
        });
        let pages =
            git_engine::GraphPageStore::new_portable(git_engine::GraphPageLimits::default())?;
        let cache = Arc::new(store::open_in_memory()?);
        let graph_cache = GraphCacheService::new(Arc::clone(&cache))?;
        let scheduler = GitScheduler::new(Default::default())?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let history_index = HistoryIndexService::new(
            cache,
            Arc::clone(&scope),
            scheduler.clone(),
            runtime,
            Arc::new(|_| Ok(())),
        );
        let credential_source = Arc::new(GitConfigCredentialSource::with_interaction(
            canonical.clone(),
            interactive_credentials,
        ));
        let services = ReadServices {
            remote_credentials: Some(credential_source.clone()),
            graph_cache: Some(Arc::new(graph_cache)),
            graph_pages: Some(Arc::new(Mutex::new(pages))),
            history_index: Some(Arc::new(history_index)),
            review_store: None,
            code_index: Some(Arc::new(CodeIndexService::new(
                workspace_runtime::app_data::app_data_dir(),
            ))),
            history_hits: None,
        };
        let credential_guard = credential_source.operation_guard();
        Ok(Self {
            scope,
            job_admission,
            common_directory,
            scheduler,
            services,
            path: canonical,
            invocation_directory,
            display_directory,
            owner_runtime: None,
            gate,
            credential_source,
            _credential_guard: credential_guard,
            keep_markers: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn repository_path(&self) -> Result<&str, Failure> {
        self.path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }.into())
    }

    pub fn common_directory(&self) -> &Path {
        &self.common_directory
    }

    async fn job_owner(&self, job: &JobId) -> Result<Remote, Failure> {
        if !job.query_key.starts_with(REMOTE_JOB_KEY_PREFIX) {
            return Err(job_owner_unavailable());
        }
        Remote::discover_for_repository_at(&self.path, self.owner_runtime.as_deref())
            .await?
            .ok_or_else(job_owner_unavailable)
    }

    fn path_argument(&self, value: &str) -> Result<String, Failure> {
        self.path_argument_from(&self.invocation_directory, value)
    }

    pub(crate) fn existing_file_path_argument(&self, value: &str) -> Result<String, Failure> {
        let relative = self.path_argument(value)?;
        let target = self.path.join(&relative);
        let canonical = target.canonicalize().map_err(|error| Error::Validation {
            reason: format!("path '{relative}' cannot be canonicalized: {error}"),
        })?;
        let relative = canonical
            .strip_prefix(&self.path)
            .map_err(|_| Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })?;
        owned_path_string(relative)
    }

    fn repository_path_argument(&self, value: &str) -> Result<String, Failure> {
        self.path_argument_from(&self.path, value)
    }

    fn path_argument_from(&self, directory: &Path, value: &str) -> Result<String, Failure> {
        let supplied = Path::new(value);
        let absolute =
            if supplied.is_absolute() { supplied.to_path_buf() } else { directory.join(supplied) };
        let canonical = canonicalize_argument_path(&absolute)?;
        let relative = canonical.strip_prefix(&self.path).map_err(|_| {
            Failure::Local(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })
        })?;
        owned_path_string(relative)
    }

    fn subproject_path_argument(&self, value: &str) -> Result<String, Failure> {
        let supplied = Path::new(value);
        let argument = if supplied.is_absolute() {
            supplied
                .strip_prefix(&self.path)
                .map_err(|_| Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })?
                .to_path_buf()
        } else {
            self.invocation_directory
                .strip_prefix(&self.path)
                .map_err(|_| Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })?
                .join(supplied)
        };
        let relative =
            workspace_runtime::subproject_path::validate_subproject_path(&self.path, &argument)?;
        owned_path_string(&relative)
    }

    fn worktree_path_argument(&self, value: &str) -> Result<String, Failure> {
        let supplied = Path::new(value);
        let absolute = if supplied.is_absolute() {
            supplied.to_path_buf()
        } else {
            self.invocation_directory.join(supplied)
        };
        let canonical = canonicalize_argument_path(&absolute)?;
        owned_path_string(&canonical)
    }

    pub(crate) fn release_jobs(&self) -> shared_errors::Result<ReleaseJobs> {
        Ok(ReleaseJobs {
            scope: self.scope(),
            scheduler: Arc::new(self.scheduler.clone()),
            gate: Arc::clone(&self.gate),
            vault: Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
            data_dir: workspace_runtime::app_data::app_data_dir()?,
        })
    }

    pub fn scope(&self) -> Arc<RepositoryScope> {
        Arc::clone(&self.scope)
    }

    pub fn mutation_gate(&self) -> Arc<dyn MutationAdmission> {
        Arc::clone(&self.gate)
    }

    pub fn transport_credentials(
        &self,
        operation: &TransportOperation,
        token: &TokenArgs,
    ) -> Result<Arc<dyn git_engine::CredentialSource>, Failure> {
        if token.selected()
            && let Some(credentials) = self.credentials(operation, token)?
        {
            return Ok(credentials);
        }
        Ok(self.default_credentials())
    }

    pub fn admission(&self) -> Result<Arc<RepositoryAdmission>, Failure> {
        Ok(Arc::new(self.scope.admit(&self.path)?))
    }

    pub(crate) fn with_bound_workdir<T>(
        &self,
        operation: impl FnOnce(&std::fs::File, &Path) -> Result<T, Error>,
    ) -> Result<T, Failure> {
        Ok(self.scope.with_valid_admission(&self.job_admission, || {
            self.job_admission.with_checked_directory(|directory| operation(directory, &self.path))
        })?)
    }

    pub async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        Ok(execute_read(
            self.scope(),
            &self.scheduler,
            self.services.clone(),
            self.path.clone(),
            operation,
            None,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .await?)
    }

    async fn read_diff_with_progress(
        &self,
        operation: ReadOperation,
    ) -> Result<ReadResult, Failure> {
        let job = named_job_for_request(DIFF_QUERY_OPERATION, &self.path, &operation)?;
        let read = execute_read(
            self.scope(),
            &self.scheduler,
            self.services.clone(),
            self.path.clone(),
            operation,
            Some(job.clone()),
            git_engine::GitEnvironmentPolicy::HonourCaller,
        );
        tokio::pin!(read);
        let mut interval = tokio::time::interval(DIFF_PROGRESS_POLL);
        let mut displayed = None;
        loop {
            tokio::select! {
                result = &mut read => {
                    match self.scheduler.poll(&job) {
                        Ok(progress) => print_diff_progress(&mut displayed, &progress),
                        Err(error @ Error::JobNotFound { .. }) => {
                            return match result {
                                Err(original) => Err(original.into()),
                                Ok(_) => Err(error.into()),
                            };
                        }
                        Err(error) => return Err(error.into()),
                    }
                    return result.map_err(Failure::from);
                }
                _ = interval.tick() => {
                    match self.scheduler.poll(&job) {
                        Ok(progress) => print_diff_progress(&mut displayed, &progress),
                        Err(Error::JobNotFound { .. }) => {},
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
    }

    fn history_index(&self) -> Result<&Arc<HistoryIndexService>, Error> {
        self.services
            .history_index
            .as_ref()
            .ok_or_else(|| Error::Ipc { detail: HISTORY_SERVICE_MISSING.to_owned() })
    }

    async fn host_index_progress(
        &self,
        snapshot: &str,
        seed_filter: Option<&shared_types::GraphSeedFilter>,
    ) -> Result<ReadResult, Failure> {
        let repository = self
            .path
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: self.path.clone() })?;
        let admission = self.admission()?;
        let captured =
            git_engine::capture_commit_history_snapshot(repository, seed_filter, || {
                self.scope.validate_repository_admission(&admission)
            })?;
        if captured.identity() != snapshot {
            return Err(Error::Validation { reason: HISTORY_SNAPSHOT_CHANGED.to_owned() }.into());
        }
        let data_dir = data_dir::app_data_dir()?;
        let host = HostClient::discover(data_dir)
            .await
            .map_err(|_| history_progress_unavailable())?
            .ok_or_else(history_progress_unavailable)?;
        let operation = ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() };
        let result =
            host.read(self.path.clone(), operation.clone()).await.map_err(|error| match error {
                HostDispatchError::Unavailable(_) => history_progress_unavailable(),
                HostDispatchError::Failure(failure) => host_failure(failure),
            })?;
        result.validate_indexed_history(&operation)?;
        Ok(result)
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        Ok(execute_guarded_mutation(
            self.scope(),
            &self.scheduler,
            self.path.clone(),
            operation,
            None,
            Arc::clone(&self.gate),
            workspace_runtime::mutations::GuardedMutationSettings {
                environment: git_engine::GitEnvironmentPolicy::HonourCaller,
                data_dir: workspace_runtime::app_data::app_data_dir()?,
            },
        )
        .await?)
    }

    pub async fn stack_mutation<T, F>(
        &self,
        interruption: MutationInterruption,
        operation: F,
    ) -> Result<T, Failure>
    where
        T: serde::Serialize + Clone + Send + 'static,
        F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
    {
        let caller = std::panic::Location::caller();
        let job = mutation_submission_job(named_job_for_scope(
            &format!("stack-mutation:{}:{}", caller.file(), caller.line()),
            &self.common_directory,
        )?)?;
        Ok(execute_guarded_stack_mutation(
            &self.scheduler,
            self.scope(),
            self.admission()?,
            Arc::clone(&self.gate),
            interruption,
            Some(job),
            operation,
        )
        .await?)
    }

    pub async fn transport(
        &self,
        operation: TransportOperation,
        token: &TokenArgs,
    ) -> Result<TransportResponse, Failure> {
        if token.selected()
            && let Some(credentials) = self.credentials(&operation, token)?
        {
            let result = self.execute_transport(operation, credentials).await?;
            return Ok(TransportResponse { result, warning: None });
        }
        let source = self.default_credentials();
        let result = self.execute_transport(operation, source.clone()).await;
        settle_transport_result(source, result).await
    }

    pub fn peer_document_replica(&self) -> Result<PeerDocumentReplica, Failure> {
        Ok(PeerDocumentReplica::open_in_app_data(
            self.scope(),
            self.admission()?,
            self.scheduler.clone(),
            Arc::clone(&self.gate),
            &gitvane_core::team_document_endpoint::local_key_vault(),
        )?)
    }

    pub async fn team_document_sync(
        &self,
        request: TeamDocumentSyncRequest,
    ) -> Result<(TeamDocumentSyncOutcome, Option<String>), Failure> {
        let response = self
            .transport(TransportOperation::TeamDocumentSync { request }, &TokenArgs::default())
            .await?;
        Ok((response.result.into_team_document_sync()?, response.warning))
    }

    pub(crate) fn default_credentials(&self) -> Arc<dyn git_engine::CredentialSource> {
        gitvane_core::stack_submission_session::linked_repository_source(
            Box::new(|| Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))),
            self.common_directory.clone(),
            self.credential_source.clone(),
        )
    }

    async fn execute_transport(
        &self,
        operation: TransportOperation,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> shared_errors::Result<TransportResult> {
        execute_guarded_transport(
            self.scope(),
            &self.scheduler,
            credentials,
            Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
            Arc::clone(&self.gate),
            workspace_runtime::transport::TransportRequest {
                path: self.path.clone(),
                operation,
                job: None,
                environment: git_engine::GitEnvironmentPolicy::HonourCaller,
                data_dir: workspace_runtime::app_data::app_data_dir()?,
            },
        )
        .await
    }

    fn credentials(
        &self,
        operation: &TransportOperation,
        token: &TokenArgs,
    ) -> Result<Option<Arc<dyn git_engine::CredentialSource>>, Failure> {
        let path = self
            .path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        let (name, intent) = match operation {
            TransportOperation::Fetch { request } | TransportOperation::Unshallow { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::FetchMissing { .. } => {
                (git_engine::promisor_remote_name(path)?, git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::UpdateSubmodule { submodule_path } => {
                let remote = git_engine::submodule_credential_identity(path, submodule_path)?;
                return match remote {
                    Some(remote) => {
                        Ok(Some(Arc::new(token.source(remote, git_engine::RemoteIntent::Fetch)?)))
                    }
                    None => Ok(None),
                };
            }
            TransportOperation::Pull { .. }
            | TransportOperation::PullAbortingConflicts { .. }
            | TransportOperation::PullWithChanges { .. } => (
                git_engine::pull_remote_name(path, git_engine::GitEnvironmentPolicy::HonourCaller)?,
                git_engine::RemoteIntent::Fetch,
            ),
            TransportOperation::Push { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::PushRefspec { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::PushSubtree { request } => {
                return match git_engine::subtree_push_credential_identity(
                    path,
                    request,
                    git_engine::GitEnvironmentPolicy::HonourCaller,
                )? {
                    Some(remote) => {
                        Ok(Some(Arc::new(token.source(remote, git_engine::RemoteIntent::Push)?)))
                    }
                    None => Ok(None),
                };
            }
            TransportOperation::AddSubmodule { request } => {
                let address = git_engine::submodule_address(path, &request.url)?;
                return match git_engine::remote_credential_identity(address.as_str())? {
                    Some(remote) => {
                        Ok(Some(Arc::new(token.source(remote, git_engine::RemoteIntent::Fetch)?)))
                    }
                    None => Ok(None),
                };
            }
            TransportOperation::AddSubtree { request } => {
                return subtree_fetch_credentials(path, &request.remote_url, token);
            }
            TransportOperation::PullSubtree { request } => {
                return subtree_fetch_credentials(path, &request.remote_url, token);
            }
            TransportOperation::DeleteRemoteBranch { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::RemoteTip { remote_name, .. } => {
                (Some(remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::RemoteRefs { remote_name, .. } => {
                (Some(remote_name.clone()), git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::TeamDocumentSync { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
        };
        let Some(name) = name else {
            return Err(Error::Validation { reason: TOKEN_UPSTREAM_MISSING.to_owned() }.into());
        };
        match git_engine::configured_remote_credential_identity(
            path,
            &name,
            intent,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )? {
            Some(remote) => Ok(Some(Arc::new(token.source(remote, intent)?))),
            None => Ok(None),
        }
    }
}

fn subtree_fetch_credentials(
    path: &str,
    remote_url: &str,
    token: &TokenArgs,
) -> Result<Option<Arc<dyn git_engine::CredentialSource>>, Failure> {
    let source = git_engine::subtree_source(
        path,
        remote_url,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )?;
    match git_engine::remote_credential_identity(&source.url)? {
        Some(remote) => Ok(Some(Arc::new(token.source(remote, git_engine::RemoteIntent::Fetch)?))),
        None => Ok(None),
    }
}

fn history_progress_unavailable() -> Failure {
    Error::ProcessStateUnavailable { state: HISTORY_INDEX_STATE, owner: JOB_OWNER }.into()
}

fn path_argument_failure(name: &str, path: PathBuf, error: &std::io::Error) -> Failure {
    if error.kind() == ErrorKind::InvalidFilename && name.contains(char::is_whitespace) {
        return Error::Validation { reason: PATH_ARGUMENT_HOLDS_SEVERAL.to_owned() }.into();
    }
    Error::Repo { operation: PATH_ARGUMENT_OPERATION, path: Some(path), detail: error.to_string() }
        .into()
}

fn canonicalize_argument_path(path: &Path) -> Result<PathBuf, Failure> {
    let mut canonical = PathBuf::new();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                canonical.pop();
            }
            Component::Normal(segment) => {
                canonical.push(segment);
                if components.peek().is_some() {
                    match canonical.symlink_metadata() {
                        Ok(_) => {
                            canonical = canonical.canonicalize().map_err(|error| {
                                path_argument_failure(
                                    &segment.to_string_lossy(),
                                    canonical.clone(),
                                    &error,
                                )
                            })?;
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::NotFound | ErrorKind::NotADirectory
                            ) => {}
                        Err(error) => {
                            return Err(path_argument_failure(
                                &segment.to_string_lossy(),
                                canonical,
                                &error,
                            ));
                        }
                    }
                }
            }
            component => canonical.push(component.as_os_str()),
        }
    }
    Ok(canonical)
}

pub async fn settle_transport_result(
    source: Arc<dyn git_engine::CredentialSource>,
    result: shared_errors::Result<TransportResult>,
) -> Result<TransportResponse, Failure> {
    let settlement = settle_credentials_off_runtime(source, result).await;
    match (settlement.result, settlement.warning) {
        (Ok(result), warning) => Ok(TransportResponse { result, warning }),
        (Err(error), Some(warning)) => {
            Err(Failure::LocalWithWarning { error: Box::new(error), warning })
        }
        (Err(error), None) => Err(error.into()),
    }
}

impl Remote {
    async fn repository_leases(&self) -> Result<Vec<AgentWorktreeLease>, Failure> {
        match self
            .request(RepositoryOperation::LeaseControl(LeaseControlOperation::ListRepository {}))
            .await?
        {
            RepositoryResult::LeaseControl(LeaseControlResult::Listed { leases }) => {
                Ok(leases.leases().to_vec())
            }
            _ => Err(result_mismatch(REPOSITORY_LEASE_COMMAND)),
        }
    }

    pub async fn disconnected(&self) {
        self.client.clone_progress_disconnected().await;
    }

    pub async fn conflict_dispatch(
        &self,
        operation_id: String,
        branch_name: String,
        account_id: String,
        model_id: String,
    ) -> Result<AgentRun, Failure> {
        match self
            .request(RepositoryOperation::ConflictDispatch {
                operation_id,
                branch_name,
                account_id,
                model_id,
            })
            .await?
        {
            RepositoryResult::ConflictDispatch(run) => Ok(run),
            _ => Err(result_mismatch(CONFLICT_DISPATCH_COMMAND)),
        }
    }

    pub async fn discover_for_repository(
        repository: &Path,
        wait: bool,
    ) -> Result<Option<Self>, Failure> {
        Self::discover_for_repository_checked(repository, None, false, wait).await
    }

    async fn discover_for_repository_at(
        repository: &Path,
        runtime: Option<&Path>,
    ) -> Result<Option<Self>, Failure> {
        Self::discover_for_repository_checked(repository, runtime, false, true).await
    }

    async fn discover_for_repository_with_lease_guard(
        repository: &Path,
        runtime: Option<&Path>,
    ) -> Result<Option<Self>, Failure> {
        Self::discover_for_repository_checked(repository, runtime, true, true).await
    }

    async fn discover_for_repository_checked(
        repository: &Path,
        runtime: Option<&Path>,
        guard_lease_state: bool,
        wait: bool,
    ) -> Result<Option<Self>, Failure> {
        let explicit = explicit_runtime(runtime);
        let (candidates, run_hosts) = match explicit.as_ref() {
            Some(runtime) => (vec![runtime.clone()], Vec::new()),
            None => match runtime_candidates(&runtime_base()).map_err(RuntimeFault::into_error)? {
                RuntimeBase::Absent => (Vec::new(), Vec::new()),
                RuntimeBase::NotPrivate if guard_lease_state => {
                    return Err(Error::AgentLeaseOwnerStale.into());
                }
                RuntimeBase::NotPrivate => return Ok(None),
                RuntimeBase::Candidates { daemons, run_hosts } => (daemons, run_hosts),
            },
        };
        let mut selected = None;
        let mut stale_owner = false;
        for runtime in candidates {
            let private = match private_runtime_directory(&runtime) {
                Ok(private) => private,
                Err(Failure::Local(Error::Validation { .. })) if guard_lease_state => {
                    return Err(Error::ProcessStateUnavailable {
                        state: AGENT_LEASE_REGISTRY,
                        owner: UNTRUSTED_DAEMON_RUNTIME,
                    }
                    .into());
                }
                Err(Failure::Local(Error::Validation { .. })) if explicit.is_none() => continue,
                Err(error) => return Err(error),
            };
            if !private {
                if guard_lease_state {
                    if explicit.is_some() {
                        return Err(Error::AgentLeaseOwnerStale.into());
                    }
                    stale_owner = true;
                }
                continue;
            }
            let socket = runtime.join(SOCKET_NAME);
            let stream = match probe_socket(&socket).await.map_err(RuntimeFault::into_error)? {
                SocketProbe::Live(stream) => stream,
                SocketProbe::Absent => {
                    if guard_lease_state {
                        if explicit.is_some() {
                            return Err(Error::AgentLeaseOwnerStale.into());
                        }
                        stale_owner = true;
                    }
                    continue;
                }
                SocketProbe::TimedOut if guard_lease_state => {
                    return Err(Error::ProcessStateUnavailable {
                        state: AGENT_LEASE_REGISTRY,
                        owner: UNREADABLE_DAEMON,
                    }
                    .into());
                }
                SocketProbe::TimedOut => continue,
            };
            let token_path = runtime.join(TOKEN_NAME);
            let token = match read_token(&token_path).map_err(Failure::from) {
                Ok(token) => token,
                Err(Failure::Local(Error::Validation { .. }))
                    if explicit.is_none() && !guard_lease_state =>
                {
                    continue;
                }
                Err(_)
                    if explicit.is_none() && !guard_lease_state && absent_token(&token_path)? =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let secret = AuthSecret::from_bytes(token);
            let client = match tokio::time::timeout(
                DISCOVERY_TIMEOUT,
                Client::connect_private_stream(
                    stream,
                    &secret,
                    client_hello()?,
                    TransportLimits::default(),
                ),
            )
            .await
            {
                Ok(Ok(client)) => client,
                Ok(Err(error)) if explicit.is_some() => return Err(error.into()),
                Ok(Err(error)) if guard_lease_state => return Err(error.into()),
                Err(_) if guard_lease_state => {
                    return Err(Error::ProcessStateUnavailable {
                        state: AGENT_LEASE_REGISTRY,
                        owner: UNREADABLE_DAEMON,
                    }
                    .into());
                }
                Err(_) if explicit.is_some() => return Err(daemon_error()),
                Ok(Err(_)) | Err(_) => continue,
            };
            let mut matches = client
                .repository_grants()
                .repositories
                .iter()
                .filter(|entry| Path::new(&entry.repository_path) == repository)
                .map(|entry| (entry.grant_id.clone(), entry.repository_path.clone()));
            match (matches.next(), matches.next()) {
                (Some((grant, repository_path)), None) if selected.is_none() => {
                    selected = Some(
                        Self::new(client, grant, repository_path)?
                            .reached_through(&runtime, None)?,
                    );
                }
                (Some(_), Some(_)) => {
                    return Err(Error::RepositoryNotInSession { path: None }.into());
                }
                (Some(_), None) => {
                    return Err(Error::RepositoryNotInSession { path: None }.into());
                }
                (None, _) if guard_lease_state && explicit.is_some() => {
                    return Err(Error::RepositoryNotInSession { path: None }.into());
                }
                (None, _) => {}
            }
        }
        if selected.is_none() && !run_hosts.is_empty() {
            selected = Self::own_run_host(repository, &run_hosts, wait).await?;
        }
        if selected.is_none() && stale_owner {
            return Err(Error::AgentLeaseOwnerStale.into());
        }
        Ok(selected)
    }

    async fn own_run_host(
        repository: &Path,
        run_hosts: &[PathBuf],
        wait: bool,
    ) -> Result<Option<Self>, Failure> {
        let path = repository
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })?;
        let metadata = git_engine::repository_metadata(path)?;
        if !run_hosts.contains(&run_host_directory(metadata.common())) {
            return Ok(None);
        }
        run_host::connect_settled(metadata.common(), wait)
            .await?
            .filter(|host| Path::new(&host.repository_path) == repository)
            .map(Self::from_run_host)
            .transpose()
    }

    pub async fn run_host(common: &Path) -> Result<Option<Self>, Failure> {
        run_host::find(common).await?.map(Self::from_run_host).transpose()
    }

    pub async fn launch_run_host(common: &Path) -> Result<Option<Self>, Failure> {
        if !std::io::stderr().is_terminal() {
            return Self::ensured_run_host(common).await;
        }
        let host = run_host::ensure_after_outdated(common, |outdated| {
            eprintln!(
                "{}\n{RUN_HOST_WAITING}",
                crate::output::terminal_safe_field(&outdated.to_string())
            );
        });
        host.await?.map(Self::from_run_host).transpose()
    }

    pub async fn ensured_run_host(common: &Path) -> Result<Option<Self>, Failure> {
        run_host::ensure(common).await?.map(Self::from_run_host).transpose()
    }

    pub async fn recovered_run_host(common: &Path) -> Result<Option<Self>, Failure> {
        run_host::recover(common).await?.map(Self::from_run_host).transpose()
    }

    fn from_run_host(host: RunHost) -> Result<Self, Failure> {
        Self::new(host.client, host.grant, host.repository_path)
    }

    async fn open(runtime: &Path, label: &str, ssh_host: Option<&str>) -> Result<Self, Failure> {
        let client = open_host_client(runtime, true).await?;
        let mut matches = client
            .repository_grants()
            .repositories
            .iter()
            .filter(|entry| entry.label.as_str() == label)
            .map(|entry| (entry.grant_id.clone(), entry.repository_path.clone()));
        let (Some((grant, repository_path)), None) = (matches.next(), matches.next()) else {
            return Err(Error::RepositoryNotInSession { path: None }.into());
        };
        Self::new(client, grant, repository_path)?.reached_through(runtime, ssh_host)
    }

    fn reached_through(self, runtime: &Path, ssh_host: Option<&str>) -> Result<Self, Failure> {
        let local =
            daemon_runtime::held_by_local_daemon(runtime).map_err(RuntimeFault::into_error)?;
        let origin = if local {
            Origin::ThisComputer
        } else {
            Origin::Forwarded { ssh_host: ssh_host.map(str::to_owned) }
        };
        Ok(Self { origin, ..self })
    }

    fn new(
        mut client: Client,
        grant: RemoteGrantId,
        repository_path: String,
    ) -> Result<Self, Failure> {
        let invalidations = client
            .take_invalidations()
            .ok_or_else(|| Error::Ipc { detail: REMOTE_INVALIDATION_STATE.to_owned() })?;
        Ok(Self {
            client,
            invalidations: Mutex::new(invalidations),
            recovery_failed: AtomicBool::new(false),
            has_changed: AtomicBool::new(false),
            grant,
            repository_path,
            origin: Origin::ThisComputer,
            keep_markers: false,
        })
    }

    async fn recover_invalidations(&self) -> Result<(), Failure> {
        let pending = self
            .invalidations
            .lock()
            .map_err(|_| Error::Ipc { detail: REMOTE_INVALIDATION_STATE.to_owned() })?
            .take_pending()?;
        if pending.iter().any(|event| {
            event.grant_id == self.grant
                && matches!(
                    event.kind,
                    InvalidationKind::ResyncRequired | InvalidationKind::WatchStopped
                )
        }) {
            let snapshot = Self::settle_response(
                self.client
                    .request(
                        self.grant.clone(),
                        ReadOperation::StatusSnapshot { paths: Vec::new() }.into(),
                    )
                    .await,
            )?;
            if !matches!(snapshot, RepositoryResult::Read(ReadResult::StatusSnapshot(_))) {
                return Err(result_mismatch(READ_COMMAND));
            }
        }
        Ok(())
    }

    async fn recover_after_response(&self) {
        let recovered =
            match tokio::time::timeout(REMOTE_RECOVERY_TIMEOUT, self.recover_invalidations()).await
            {
                Ok(result) => result,
                Err(_) => Err(Error::RemoteTransport { reason: REMOTE_RECOVERY_TIMED_OUT }.into()),
            };
        if let Err(error) = recovered {
            self.recovery_failed.store(true, Ordering::Release);
            eprintln!(
                "{REMOTE_RECOVERY_WARNING}: {}",
                crate::output::terminal_safe_field(&error.message())
            );
        }
    }

    async fn authorize_start(&self, operation: &RepositoryOperation) -> Result<(), Failure> {
        let Origin::Forwarded { ssh_host } = &self.origin else {
            return Ok(());
        };
        if !starts_agent(operation) {
            return Ok(());
        }
        let Some(ssh_host) = ssh_host else {
            return Err(forwarded_start_refusal(&RemoteConnectError::ConsentMissing));
        };
        let database = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
        let consent =
            DeploymentConsentService::new(database, Vec::new(), None, store::DurableGrantee::Cli);
        let environment = ConsentEnvironment::discover()?;
        Box::pin(consent.standing_consent(
            ssh_target(ssh_host)?,
            self.client.welcome().daemon_version.as_str(),
            &environment,
        ))
        .await
        .map_err(|refusal| forwarded_start_refusal(&refusal))
    }

    fn request(
        &self,
        operation: RepositoryOperation,
    ) -> Pin<Box<impl Future<Output = Result<RepositoryResult, Failure>>>> {
        Box::pin(async move {
            self.authorize_start(&operation).await?;
            if matches!(
                operation,
                RepositoryOperation::Mutation(_) | RepositoryOperation::Transport(_)
            ) {
                self.has_changed.store(true, Ordering::Release);
            }
            let result =
                Self::settle_response(self.client.request(self.grant.clone(), operation).await)?;
            self.recover_after_response().await;
            Ok(result)
        })
    }

    async fn request_with_id(
        &self,
        operation: RepositoryOperation,
        sender: tokio::sync::oneshot::Sender<RequestId>,
    ) -> Result<RepositoryResult, Failure> {
        self.authorize_start(&operation).await?;
        let result = Self::settle_response(
            self.client.request_with_id(self.grant.clone(), operation, sender).await,
        )?;
        self.recover_after_response().await;
        Ok(result)
    }

    async fn close(self) -> Result<(), Error> {
        match self.client.shutdown().await {
            Err(error) if self.recovery_failed.load(Ordering::Acquire) => {
                eprintln!(
                    "{REMOTE_RECOVERY_CLOSE_WARNING}: {}",
                    crate::output::terminal_safe_field(&error.to_string())
                );
                Ok(())
            }
            result => result,
        }
    }

    fn settle_response(
        response: Result<RpcResponse<RepositoryResult>, Error>,
    ) -> Result<RepositoryResult, Failure> {
        let response = response.map_err(|error| match error {
            Error::RemoteProtocol { reason: RemoteProtocolRefusal::FrameTooLarge } => {
                Error::Validation { reason: REMOTE_REQUEST_EXCEEDS_LIMIT.to_owned() }
            }
            error => error,
        })?;
        match response {
            RpcResponse::Success(success) => Ok(success.result),
            RpcResponse::Failure(failure) => Err(Failure::from_rpc(failure)),
        }
    }
}

fn forwarded_start_refusal(refusal: &RemoteConnectError) -> Failure {
    let (code, class) = refusal.typed_code_class();
    Failure::Remote { code, class, message: format!("{refusal}; {FORWARDED_START_REFUSED}") }
}

fn split_ssh_user(ssh_host: &str) -> (Option<&str>, &str) {
    match ssh_host.rsplit_once(SSH_USER_SEPARATOR) {
        Some((user, host)) => (Some(user), host),
        None => (None, ssh_host),
    }
}

fn ssh_target(ssh_host: &str) -> shared_errors::Result<RemoteDeploymentTarget> {
    let (user, host) = split_ssh_user(ssh_host);
    let endpoint = remote_tracker_repository(host, HOST_ONLY_PATH)?;
    let RepositoryEndpoint::Remote { host, port, .. } = parse_repository_endpoint(&endpoint)?
    else {
        return Err(Error::Validation { reason: SSH_HOST_INVALID.to_owned() });
    };
    let port = match port {
        Some(port) => port,
        None => SSH_CONFIG_PORT,
    };
    RemoteDeploymentTarget::new(host, user.map(str::to_owned), port)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

fn starts_agent(operation: &RepositoryOperation) -> bool {
    match operation {
        RepositoryOperation::AgentRun(operation) => run_starts_agent(operation),
        RepositoryOperation::Flow(operation) => flow_starts_agent(operation),
        RepositoryOperation::LiveControl(operation) => live_starts_agent(operation),
        RepositoryOperation::ConflictDispatch { .. }
        | RepositoryOperation::WorkerControl(WorkerControlOperation::Launch { .. }) => true,
        #[cfg(unix)]
        RepositoryOperation::HostClone(_) => false,
        RepositoryOperation::WorkerControl(WorkerControlOperation::ListProfiles {})
        | RepositoryOperation::Read(_)
        | RepositoryOperation::ReadInLane { .. }
        | RepositoryOperation::Settings(_)
        | RepositoryOperation::PreviewMapping
        | RepositoryOperation::RestartWatch
        | RepositoryOperation::IndexProgress { .. }
        | RepositoryOperation::JobProgress(_)
        | RepositoryOperation::JobCancel(_)
        | RepositoryOperation::Mutation(_)
        | RepositoryOperation::Transport(_)
        | RepositoryOperation::LeaseControl(_)
        | RepositoryOperation::LocalCheck(_)
        | RepositoryOperation::PullRequestSnapshot(_) => false,
    }
}

fn run_starts_agent(operation: &AgentRunOperation) -> bool {
    match operation {
        AgentRunOperation::Start(_)
        | AgentRunOperation::StartAuthor { .. }
        | AgentRunOperation::Resume { .. }
        | AgentRunOperation::Steer { .. } => true,
        AgentRunOperation::Show { .. }
        | AgentRunOperation::Detail { .. }
        | AgentRunOperation::ReadOutput { .. }
        | AgentRunOperation::Changes { .. }
        | AgentRunOperation::List { .. }
        | AgentRunOperation::Stats
        | AgentRunOperation::Replay { .. }
        | AgentRunOperation::Artifact { .. }
        | AgentRunOperation::Author { .. }
        | AgentRunOperation::Publish { .. }
        | AgentRunOperation::Session { .. }
        | AgentRunOperation::Log { .. }
        | AgentRunOperation::WaitingToolCalls
        | AgentRunOperation::CompanionWaitingToolCalls
        | AgentRunOperation::AnswerToolCall(_)
        | AgentRunOperation::Owners { .. }
        | AgentRunOperation::OwnerField { .. }
        | AgentRunOperation::Pause { .. }
        | AgentRunOperation::Cancel { .. } => false,
    }
}

fn flow_starts_agent(operation: &FlowOperation) -> bool {
    match operation {
        FlowOperation::Start { .. }
        | FlowOperation::Approve { .. }
        | FlowOperation::Reject { .. }
        | FlowOperation::Resume { .. } => true,
        FlowOperation::Get { .. }
        | FlowOperation::List { .. }
        | FlowOperation::ForRun { .. }
        | FlowOperation::Stop { .. } => false,
    }
}

fn live_starts_agent(operation: &LiveOperation) -> bool {
    match operation {
        LiveOperation::Flow { operation, .. } => flow_starts_agent(operation),
        LiveOperation::LaunchWorker { .. } => true,
        LiveOperation::StartLocal { .. }
        | LiveOperation::StartRemote { .. }
        | LiveOperation::CloneProgress { .. }
        | LiveOperation::CancelClone { .. }
        | LiveOperation::WorkerProfiles { .. }
        | LiveOperation::WorkerBlocked { .. }
        | LiveOperation::WorkerOutput { .. }
        | LiveOperation::AcknowledgeWorkerOutput { .. }
        | LiveOperation::LayerStatus
        | LiveOperation::LayerFetch { .. }
        | LiveOperation::LayerImportBegin { .. }
        | LiveOperation::LayerImportChunk { .. }
        | LiveOperation::LayerImportCommit { .. }
        | LiveOperation::LayerImportAbort { .. }
        | LiveOperation::LayerRemove { .. }
        | LiveOperation::LayerPrune
        | LiveOperation::UserLayerStatus
        | LiveOperation::UserLayerBuild { .. }
        | LiveOperation::UserLayerActivate { .. }
        | LiveOperation::UserLayerRemove { .. }
        | LiveOperation::RegisterRepository { .. }
        | LiveOperation::ReleaseRepository { .. }
        | LiveOperation::EngineCommit { .. } => false,
    }
}

fn private_runtime_directory(path: &Path) -> Result<bool, Failure> {
    Ok(daemon_runtime::private_runtime_directory(path).map_err(RuntimeFault::into_error)?)
}

const HOST_CONNECT_ATTEMPTS: u32 = 4;
const HOST_CONNECT_RETRY_DELAY: Duration = Duration::from_secs(1);

pub(crate) async fn open_host_client(runtime: &Path, forwarded: bool) -> Result<Client, Failure> {
    match std::fs::symlink_metadata(runtime) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(daemon_error()),
        Err(error) => return Err(daemon_io(RUNTIME_INSPECTION_OPERATION, runtime, error)),
    }
    let secret = AuthSecret::from_bytes(read_token(&runtime.join(TOKEN_NAME))?);
    let socket = runtime.join(SOCKET_NAME);
    let mut attempt = 1;
    let stream = loop {
        match UnixStream::connect(&socket).await {
            Ok(stream) => break stream,
            Err(error) => {
                if !daemon_socket_absent(&socket, &error)? {
                    return Err(daemon_io(SOCKET_CONNECT_OPERATION, &socket, error));
                }
                if !forwarded || attempt >= HOST_CONNECT_ATTEMPTS {
                    return Err(daemon_error());
                }
                attempt += 1;
                tokio::time::sleep(HOST_CONNECT_RETRY_DELAY).await;
            }
        }
    };
    Ok(Client::connect_private_stream(stream, &secret, client_hello()?, TransportLimits::default())
        .await?)
}

fn daemon_socket_absent(socket: &Path, error: &std::io::Error) -> Result<bool, Failure> {
    Ok(socket_absent(socket, error).map_err(RuntimeFault::into_error)?)
}

fn absent_token(path: &Path) -> Result<bool, Failure> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(daemon_io(RUNTIME_INSPECTION_OPERATION, path, error)),
    }
}

fn daemon_io(operation: &'static str, path: &Path, error: std::io::Error) -> Failure {
    Error::Repo { operation, path: Some(path.to_path_buf()), detail: error.to_string() }.into()
}

fn daemon_error() -> Failure {
    Failure::Local(Error::RemoteSessionUnavailable)
}

fn job_owner_unavailable() -> Failure {
    Error::ProcessStateUnavailable { state: JOB_STATE, owner: JOB_OWNER }.into()
}
