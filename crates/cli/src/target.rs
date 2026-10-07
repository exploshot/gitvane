use crate::GlobalArgs;
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, result_mismatch};
use agents::{LeaseService, SystemLeaseClock};
use providers::git_config_credentials::{CredentialOperationGuard, GitConfigCredentialSource};
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use shared_errors::Error;
use shared_types::remote_leases::{LeaseControlOperation, LeaseControlResult, RemoteLeaseId};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RpcResponse,
};
use shared_types::{AgentWorktreeLease, JobCancelRequest, JobId, JobProgress};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixStream;
use workspace_runtime::{
    credential_settlement::settle_credentials_off_runtime,
    graph_cache::GraphCacheService,
    history_index::HistoryIndexService,
    jobs::{GitScheduler, JobContext, MutationInterruption},
    lease_gate::LeaseMutationAdmission,
    mutations::{MutationAdmission, MutationOperation, MutationResult, execute_guarded_mutation},
    reads::{ReadOperation, ReadResult, ReadServices, execute_read},
    repository_leases::RepositoryLeaseHandoff,
    repository_operation::{RepositoryOperation, RepositoryResult},
    repository_scope::{
        GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
    },
    stack_mutation::execute_guarded_stack_mutation,
    transport::{TransportOperation, TransportResult, execute_guarded_transport},
};

const LEASE_CAPACITY: usize = 1;
const SOCKET_NAME: &str = "gitvane.sock";
const TOKEN_NAME: &str = "token";
const TOKEN_BYTES: usize = 32;
const NONCE_BYTES: usize = 16;
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CURRENT_DIRECTORY_OPERATION: &str = "cli_current_directory";
const PATH_ARGUMENT_OPERATION: &str = "cli_path_argument";
const DAEMON_UNREACHABLE: &str = "gitvane-daemon runtime directory is unreachable";
const NONCE_OPERATION: &str = "cli_handshake_nonce";
const REPOSITORY_UNREADABLE: &str = "repository directory is not accessible";
const TOKEN_INVALID: &str = "daemon token must be exactly 32 bytes";
const GRANT_MISSING: &str = "the daemon grants no repository with this label";
const GRANT_AMBIGUOUS: &str = "the daemon grants several repositories with this label";
const LOCAL_ONLY: &str = "this command runs only against a local repository";
const MUTATION_COMMAND: &str = "mutation";
const READ_COMMAND: &str = "read";
const TRANSPORT_COMMAND: &str = "transport";
const TOKEN_REMOTE_UNSUPPORTED: &str = "token flags require a local gv process";
const TOKEN_UPSTREAM_MISSING: &str = "token flags require a branch with a remote upstream";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const PATH_OUTSIDE_REPOSITORY: &str = "path must be inside the selected repository";
const CURRENT_DIRECTORY_PATHSPEC: &str = ".";
const CURRENT_DIRECTORY_PREFIX: &str = "./";
const AGENT_LEASE_REGISTRY: &str = "agent lease registry";
const JOB_REGISTRY: &str = "job registry";
const HISTORY_SNAPSHOT_CHANGED: &str =
    "history snapshot no longer matches the repository and filter";
const HISTORY_FILTER_UNSUPPORTED: &str =
    "remote history snapshot reads do not support --solo-ref or --hidden-ref";
const HISTORY_SERVICE_MISSING: &str = "local history index service is unavailable";
const HISTORY_SHUTDOWN_OPERATION: &str = "cli_history_shutdown";
const HISTORY_PROGRESS_POLL: Duration = Duration::from_millis(25);
const HISTORY_PROGRESS_STATE: &str = "history index progress";
const HISTORY_PROGRESS_OWNER: &str =
    "the process that started the history index (GUI or another gv process)";
const GUI_PROCESS: &str = "the GitVane GUI process";
const JOB_OWNER: &str = "the process that started the job (GUI or another gv process)";
const REMOTE_JOB_OWNER: &str = "the gitvane-daemon process";

type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

pub enum Target {
    Local(Local),
    Remote(Box<Remote>),
}

pub struct Local {
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    services: ReadServices,
    path: PathBuf,
    invocation_directory: PathBuf,
    display_directory: PathBuf,
    gate: Arc<dyn MutationAdmission>,
    credential_source: Arc<GitConfigCredentialSource>,
    _credential_guard: CredentialOperationGuard,
}

pub struct Remote {
    client: Client,
    grant: RemoteGrantId,
    repository_path: String,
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
        relative.to_str().map(str::to_owned).ok_or_else(|| {
            Failure::Local(Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })
        })
    }
}

impl Target {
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
                Ok(Self::Remote(Box::new(Remote::open(runtime, label).await?)))
            }
            (_, _, lease) => {
                let (repository, invocation_directory, display_directory) =
                    repository_directory(global)?;
                Ok(Self::Local(Local::open(
                    repository,
                    invocation_directory,
                    display_directory,
                    global.interactive_credentials,
                    global.repo.is_none(),
                    lease,
                )?))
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
            Self::Local(local) => local.path.to_str().ok_or_else(|| {
                Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }.into()
            }),
            Self::Remote(remote) => Ok(&remote.repository_path),
        }
    }

    pub fn path_argument(&self, value: &str) -> Result<String, Failure> {
        match self {
            Self::Local(local) => local.path_argument(value),
            Self::Remote(_) => Ok(normalized_remote_pathspec(value)),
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
                canonical.to_str().map(str::to_owned).ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }.into()
                })
            }
            Self::Remote(remote) => {
                let supplied = Path::new(value);
                let path = if supplied.is_absolute() {
                    supplied.to_path_buf()
                } else {
                    Path::new(&remote.repository_path).join(supplied)
                };
                path.to_str().map(str::to_owned).ok_or_else(|| {
                    Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }.into()
                })
            }
        }
    }

    pub fn path_display(&self) -> Result<PathDisplay, Failure> {
        match self {
            Self::Remote(_) => Ok(PathDisplay::RootRelative),
            Self::Local(local) => {
                let path = local.path.to_str().ok_or_else(|| Error::Validation {
                    reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
                })?;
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

    pub async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Failure> {
        match self {
            Self::Local(local) => local.read(operation).await,
            Self::Remote(remote) => {
                match remote.request(RepositoryOperation::Read(operation)).await? {
                    RepositoryResult::Read(result) => Ok(result),
                    _ => Err(result_mismatch(READ_COMMAND)),
                }
            }
        }
    }

    pub async fn indexed_read(
        &self,
        operation: ReadOperation,
        seed_filter: Option<shared_types::GraphSeedFilter>,
    ) -> Result<ReadResult, Failure> {
        match self {
            Self::Local(local) => local.indexed_read(operation, seed_filter).await,
            Self::Remote(_) => {
                if seed_filter.is_some() {
                    return Err(Error::Validation {
                        reason: HISTORY_FILTER_UNSUPPORTED.to_owned(),
                    }
                    .into());
                }
                self.read(operation).await
            }
        }
    }

    pub async fn agent_leases(&self) -> Result<Vec<AgentWorktreeLease>, Failure> {
        match self {
            Self::Local(_) => Err(Error::ProcessStateUnavailable {
                state: AGENT_LEASE_REGISTRY,
                owner: GUI_PROCESS,
            }
            .into()),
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

    pub async fn break_agent_lease(&self, lease_id: &str) -> Result<(), Failure> {
        match self {
            Self::Local(_) => Err(Error::ProcessStateUnavailable {
                state: AGENT_LEASE_REGISTRY,
                owner: GUI_PROCESS,
            }
            .into()),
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

    pub fn job_progress(&self, _job: &JobId) -> Result<JobProgress, Failure> {
        let owner = match self {
            Self::Local(_) => JOB_OWNER,
            Self::Remote(_) => REMOTE_JOB_OWNER,
        };
        Err(Error::ProcessStateUnavailable { state: JOB_REGISTRY, owner }.into())
    }

    pub fn cancel_job(&self, _request: &JobCancelRequest) -> Result<JobProgress, Failure> {
        let owner = match self {
            Self::Local(_) => JOB_OWNER,
            Self::Remote(_) => REMOTE_JOB_OWNER,
        };
        Err(Error::ProcessStateUnavailable { state: JOB_REGISTRY, owner }.into())
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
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

    pub async fn transport(
        &self,
        operation: TransportOperation,
        token: &TokenArgs,
    ) -> Result<TransportResponse, Failure> {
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

    pub async fn close(self) -> Result<(), shared_errors::Error> {
        match self {
            Self::Local(local) => {
                let history = local
                    .services
                    .history_index
                    .as_ref()
                    .ok_or_else(|| Error::Ipc { detail: HISTORY_SERVICE_MISSING.to_owned() })?;
                let history = Arc::clone(history);
                tokio::task::spawn_blocking(move || history.shutdown()).await.map_err(|error| {
                    Error::Repo {
                        operation: HISTORY_SHUTDOWN_OPERATION,
                        path: Some(local.path.clone()),
                        detail: error.to_string(),
                    }
                })?
            }
            Self::Remote(remote) => remote.client.shutdown().await,
        }
    }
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
            let selected = path.canonicalize().map_err(|error| Error::Validation {
                reason: format!("{REPOSITORY_UNREADABLE}: {error}"),
            })?;
            let root = git_engine::discover_repository_root(&selected, false)?;
            Ok((root, selected, current))
        }
        None => {
            let root = git_engine::discover_repository_root(&current, true)?;
            let invocation =
                if current.starts_with(&root) { current.clone() } else { root.clone() };
            Ok((root, invocation, current))
        }
    }
}

impl Local {
    pub fn open(
        repository: PathBuf,
        invocation_directory: PathBuf,
        display_directory: PathBuf,
        interactive_credentials: bool,
        honor_repository_environment: bool,
        lease: Option<Arc<RepositoryLeaseHandoff>>,
    ) -> Result<Self, Failure> {
        let canonical = std::fs::canonicalize(&repository).map_err(|error| Error::Validation {
            reason: format!("{REPOSITORY_UNREADABLE}: {error}"),
        })?;
        git_engine::configure_repository_selection(&canonical, honor_repository_environment)?;
        let identity = repository_identity_from_directory(&canonical)?;
        let scope = Arc::new(RepositoryScope::default());
        scope.grant_repository_identity(identity, &canonical, GrantSource::HostConfiguration)?;
        let leases = LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock::default()))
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
        let scheduler = GitScheduler::default();
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let history_index = HistoryIndexService::new(
            cache,
            Arc::clone(&scope),
            scheduler.clone(),
            runtime,
            Arc::new(|_| Ok(())),
        );
        let services = ReadServices {
            graph_cache: Some(Arc::new(graph_cache)),
            graph_pages: Some(Arc::new(Mutex::new(pages))),
            history_index: Some(Arc::new(history_index)),
        };
        let credential_source = Arc::new(GitConfigCredentialSource::with_interaction(
            canonical.clone(),
            interactive_credentials,
        ));
        let credential_guard = credential_source.operation_guard();
        Ok(Self {
            scope,
            scheduler,
            services,
            path: canonical,
            invocation_directory,
            display_directory,
            gate,
            credential_source,
            _credential_guard: credential_guard,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn path_argument(&self, value: &str) -> Result<String, Failure> {
        let supplied = Path::new(value);
        let absolute = if supplied.is_absolute() {
            supplied.to_path_buf()
        } else {
            self.invocation_directory.join(supplied)
        };
        let canonical = canonicalize_argument_path(&absolute)?;
        let relative = canonical.strip_prefix(&self.path).map_err(|_| {
            Failure::Local(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() })
        })?;
        relative.to_str().map(str::to_owned).ok_or_else(|| {
            Failure::Local(Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })
        })
    }

    fn worktree_path_argument(&self, value: &str) -> Result<String, Failure> {
        let supplied = Path::new(value);
        let absolute = if supplied.is_absolute() {
            supplied.to_path_buf()
        } else {
            self.invocation_directory.join(supplied)
        };
        let canonical = canonicalize_argument_path(&absolute)?;
        canonical.to_str().map(str::to_owned).ok_or_else(|| {
            Failure::Local(Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() })
        })
    }

    pub fn scope(&self) -> Arc<RepositoryScope> {
        Arc::clone(&self.scope)
    }

    pub fn admission(&self) -> Result<Arc<RepositoryAdmission>, Failure> {
        Ok(Arc::new(self.scope.admit(&self.path)?))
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

    async fn indexed_read(
        &self,
        operation: ReadOperation,
        seed_filter: Option<shared_types::GraphSeedFilter>,
    ) -> Result<ReadResult, Failure> {
        operation.validate_indexed_history()?;
        if matches!(&operation, ReadOperation::CommitIndexProgress { .. }) {
            return Err(Error::ProcessStateUnavailable {
                state: HISTORY_PROGRESS_STATE,
                owner: HISTORY_PROGRESS_OWNER,
            }
            .into());
        }
        if matches!(&operation, ReadOperation::CommitIndexStatus { .. }) {
            let ReadResult::CommitIndexStatus(started) = self.read(operation).await? else {
                return Err(result_mismatch(READ_COMMAND));
            };
            let completed = self.wait_history(&started.snapshot).await?;
            return Ok(ReadResult::CommitIndexStatus(completed));
        }
        let snapshot = match &operation {
            ReadOperation::CommitRange { snapshot, .. }
            | ReadOperation::CommitPosition { snapshot, .. } => snapshot,
            _ => return Err(result_mismatch(READ_COMMAND)),
        };
        let started = self
            .read(ReadOperation::CommitIndexStatus { seed_filter, retry_failed: false })
            .await?;
        let ReadResult::CommitIndexStatus(started) = started else {
            return Err(result_mismatch(READ_COMMAND));
        };
        if started.snapshot != *snapshot {
            return Err(Error::Validation { reason: HISTORY_SNAPSHOT_CHANGED.to_owned() }.into());
        }
        self.wait_history(snapshot).await?;
        self.read(operation).await
    }

    async fn wait_history(
        &self,
        snapshot: &str,
    ) -> Result<shared_types::HistoryIndexStatus, Failure> {
        loop {
            let result = self
                .read(ReadOperation::CommitIndexProgress { snapshot: snapshot.to_owned() })
                .await?;
            let ReadResult::CommitIndexProgress(progress) = result else {
                return Err(result_mismatch(READ_COMMAND));
            };
            if progress.is_complete {
                return Ok(progress);
            }
            tokio::time::sleep(HISTORY_PROGRESS_POLL).await;
        }
    }

    pub async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Failure> {
        Ok(execute_guarded_mutation(
            self.scope(),
            &self.scheduler,
            self.path.clone(),
            operation,
            None,
            Arc::clone(&self.gate),
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )
        .await?)
    }

    pub async fn stack_mutation<T, F>(
        &self,
        interruption: MutationInterruption,
        operation: F,
    ) -> Result<T, Failure>
    where
        T: serde::Serialize + Send + 'static,
        F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
    {
        Ok(execute_guarded_stack_mutation(
            &self.scheduler,
            self.scope(),
            self.admission()?,
            Arc::clone(&self.gate),
            interruption,
            None,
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
        let source = Arc::clone(&self.credential_source);
        let result = self.execute_transport(operation, source.clone()).await;
        settle_transport_result(source, result).await
    }

    async fn execute_transport(
        &self,
        operation: TransportOperation,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> shared_errors::Result<TransportResult> {
        execute_guarded_transport(
            self.scope(),
            &self.scheduler,
            self.path.clone(),
            operation,
            credentials,
            None,
            Arc::clone(&self.gate),
            git_engine::GitEnvironmentPolicy::HonourCaller,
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
            TransportOperation::Fetch { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Fetch)
            }
            TransportOperation::Pull { .. } | TransportOperation::PullAbortingConflicts { .. } => (
                git_engine::pull_remote_name(path, git_engine::GitEnvironmentPolicy::HonourCaller)?,
                git_engine::RemoteIntent::Fetch,
            ),
            TransportOperation::Push { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::PushRefspec { request } => {
                (Some(request.remote_name.clone()), git_engine::RemoteIntent::Push)
            }
            TransportOperation::DeleteRemoteBranch { request } => {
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
                            canonical = canonical.canonicalize().map_err(|error| Error::Repo {
                                operation: PATH_ARGUMENT_OPERATION,
                                path: Some(canonical.clone()),
                                detail: error.to_string(),
                            })?;
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::NotFound | ErrorKind::NotADirectory
                            ) => {}
                        Err(error) => {
                            return Err(Error::Repo {
                                operation: PATH_ARGUMENT_OPERATION,
                                path: Some(canonical),
                                detail: error.to_string(),
                            }
                            .into());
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
    source: Arc<GitConfigCredentialSource>,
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
    async fn open(runtime: &Path, label: &str) -> Result<Self, Failure> {
        let secret = AuthSecret::from_bytes(read_token(&runtime.join(TOKEN_NAME))?);
        let stream =
            UnixStream::connect(runtime.join(SOCKET_NAME)).await.map_err(|_| daemon_error())?;
        let client =
            Client::connect_private_stream(stream, &secret, hello()?, TransportLimits::default())
                .await?;
        let mut matches = client
            .repository_grants()
            .repositories
            .iter()
            .filter(|entry| entry.label.as_str() == label)
            .map(|entry| (entry.grant_id.clone(), entry.repository_path.clone()));
        let (grant, repository_path) = match (matches.next(), matches.next()) {
            (Some(grant), None) => grant,
            (None, _) => return Err(Error::Validation { reason: GRANT_MISSING.to_owned() }.into()),
            (Some(_), Some(_)) => {
                return Err(Error::Validation { reason: GRANT_AMBIGUOUS.to_owned() }.into());
            }
        };
        Ok(Self { client, grant, repository_path })
    }

    async fn request(&self, operation: RepositoryOperation) -> Result<RepositoryResult, Failure> {
        match self.client.request(self.grant.clone(), operation).await? {
            RpcResponse::Success(success) => Ok(success.result),
            RpcResponse::Failure(failure) => Err(Failure::from_rpc(failure)),
        }
    }
}

fn read_token(path: &Path) -> Result<[u8; TOKEN_BYTES], Failure> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take((TOKEN_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|_| daemon_error())?;
    <[u8; TOKEN_BYTES]>::try_from(bytes.as_slice())
        .map_err(|_| Failure::Local(Error::Validation { reason: TOKEN_INVALID.to_owned() }))
}

fn daemon_error() -> Failure {
    Failure::Local(Error::RemoteTransport { reason: DAEMON_UNREACHABLE })
}

fn hello() -> Result<ClientHello, Failure> {
    let mut bytes = [0; NONCE_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| {
        Failure::Local(Error::Repo {
            operation: NONCE_OPERATION,
            path: None,
            detail: error.to_string(),
        })
    })?;
    let nonce: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from(nonce)?,
        client_version: ProtocolText::try_from(CLIENT_VERSION.to_owned())?,
    })
}
