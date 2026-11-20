pub use git_engine::{CredentialSource, RepositoryCredentials};
pub mod dependency_insights;
mod jobs;
pub mod managed_review;
use crate::error::IpcError;
use crate::remote_connections::routing::{self as remote_routing, RemoteRoute};
pub use jobs::{GitScheduler, JobContext, MutationInterruption, SchedulerLimits};
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_types::endpoint::{REMOTE_SCHEME, parse_repository_endpoint};
use shared_types::{JobCancelRequest, JobId, JobProgress, RepositoryEndpoint, RepositoryIdentity};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tauri::Emitter;
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::credential_settlement::{
    settle_credentials, settle_credentials_off_runtime,
};
use workspace_runtime::repository_scope::RepositoryAdmission;
pub use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, RestoredGrant, ScopeEntry, repository_identity_from_directory,
};

const CUSTOM_MUTATION_PUBLICATION_MISSING_RESULT: &str =
    "custom mutation publication returned no result";
const CUSTOM_MUTATION_OPERATION_REPEATED: &str = "custom mutation operation invoked more than once";
const CREDENTIAL_HELPER_WARNING: &str = "git credential helper warning";
const CREDENTIAL_WARNING_EVENT: &str = "git-credential-warning";
const CREDENTIAL_WARNING_ALREADY_INITIALIZED: &str =
    "git credential warning channel is already initialized";
const REVIEW_FETCH_PATH_NOT_UTF8: &str = "review repository path is not valid UTF-8";
const SCHEDULER_ALREADY_INITIALIZED: &str = "Git command dispatcher is already initialized";

static CREDENTIAL_WARNING_APP: OnceLock<tauri::AppHandle> = OnceLock::new();
static SCHEDULER: OnceLock<Result<GitScheduler, shared_errors::Error>> = OnceLock::new();

pub fn initialize_credential_warnings(app: tauri::AppHandle) -> shared_errors::Result<()> {
    CREDENTIAL_WARNING_APP.set(app).map_err(|_| shared_errors::Error::Validation {
        reason: CREDENTIAL_WARNING_ALREADY_INITIALIZED.to_owned(),
    })
}

fn shared_repository_scope() -> &'static Arc<RepositoryScope> {
    static SCOPE: OnceLock<Arc<RepositoryScope>> = OnceLock::new();
    SCOPE.get_or_init(|| Arc::new(RepositoryScope::default()))
}

pub fn repository_scope() -> &'static RepositoryScope {
    shared_repository_scope().as_ref()
}

pub fn repository_scope_handle() -> Arc<RepositoryScope> {
    Arc::clone(shared_repository_scope())
}

pub fn require_repository_available(repo_path: &str) -> shared_errors::Result<()> {
    git_engine::repository_metadata(repo_path).map(|_| ()).map_err(|_| {
        shared_errors::Error::RepositoryPathUnavailable { path: PathBuf::from(repo_path) }
    })
}

pub fn grant_repository_to_scope(
    identity: RepositoryIdentity,
    canonical: &Path,
    granted: GrantSource,
) -> shared_errors::Result<()> {
    repository_scope().grant_repository_identity(identity, canonical, granted)
}
pub fn restore_recorded_repository_grant(
    store: &store::SqlStore,
    recorded_identity: &str,
    canonical: &Path,
) -> shared_errors::Result<RestoredGrant> {
    workspace_runtime::operational_repository::restore_repository_grant_with_store(
        store,
        repository_scope(),
        recorded_identity,
        canonical,
    )
}
pub fn remove_repository_grant(identity: &str) -> shared_errors::Result<bool> {
    repository_scope().remove_repository_grant(identity)
}
pub fn granted_repository_identities() -> shared_errors::Result<Vec<String>> {
    repository_scope().granted_repository_identities()
}

pub(crate) fn admitted_worktree_for_common_directory(
    common_directory: &Path,
) -> shared_errors::Result<PathBuf> {
    repository_scope().admitted_worktree_for_common_directory(common_directory)
}

fn log_scope_result<T>(path: &Path, result: shared_errors::Result<T>) -> shared_errors::Result<T> {
    #[cfg(debug_assertions)]
    if matches!(&result, Err(shared_errors::Error::RepositoryNotInSession { .. })) {
        eprintln!("repository scope refused (grant validation failed): {}", path.display());
    }
    #[cfg(not(debug_assertions))]
    let _ = path;
    result
}

pub use workspace_runtime::jobs::GitOperationKind;
use workspace_runtime::jobs::{named_job, named_job_for_request, named_job_for_scope};

#[track_caller]
pub fn repository_operation_job(name: &str, scope: &Path) -> Result<JobId, IpcError> {
    let caller = std::panic::Location::caller();
    let identity = format!("{name}:{}:{}", caller.file(), caller.line());
    let operation = name.split(':').next().ok_or_else(|| {
        IpcError::from(shared_errors::Error::Validation {
            reason: "repository operation name is empty".to_owned(),
        })
    })?;
    named_job_for_scope(&format!("{operation}:{:x}", Sha256::digest(identity)), scope)
        .map_err(IpcError::from)
}

pub fn repository_request_job<T: Serialize>(
    name: &str,
    scope: &Path,
    request: &T,
) -> Result<JobId, IpcError> {
    named_job_for_request(name, scope, request).map_err(IpcError::from)
}

#[track_caller]
pub fn unique_repository_operation_job(name: &str, scope: &Path) -> Result<JobId, IpcError> {
    let mut job = repository_operation_job(name, scope)?;
    job.query_key = format!("{}:{}", job.query_key, job.sequence);
    Ok(job)
}

fn stack_mutation_job(job: Option<JobId>, scope: &Path) -> Result<JobId, IpcError> {
    match job {
        Some(job) => Ok(job),
        None => unique_repository_operation_job("stack-mutation", scope),
    }
}

#[track_caller]
fn global_operation_job(name: &str) -> Result<JobId, IpcError> {
    let caller = std::panic::Location::caller();
    let callsite = format!("{}:{}", caller.file(), caller.line());
    let mut job = named_job(&format!("{name}:{:x}", Sha256::digest(callsite)))?;
    job.query_key = format!("{}:{}", job.query_key, job.sequence);
    Ok(job)
}

pub fn scheduler() -> Result<&'static GitScheduler, shared_errors::Error> {
    SCHEDULER
        .get_or_init(|| GitScheduler::new(SchedulerLimits::default()))
        .as_ref()
        .map_err(Clone::clone)
}

pub fn initialize_scheduler(app_data_dir: &Path) -> shared_errors::Result<()> {
    let scheduler = GitScheduler::new_persistent(SchedulerLimits::default(), app_data_dir)?;
    SCHEDULER.set(Ok(scheduler)).map_err(|_| shared_errors::Error::Validation {
        reason: SCHEDULER_ALREADY_INITIALIZED.to_owned(),
    })
}

pub async fn run_git_operation<T, F>(kind: GitOperationKind, operation: F) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    require_read_kind(kind)?;
    scheduler()?
        .run(kind, None, Some(global_operation_job("git-operation")?), move |_| operation())
        .await
}

pub async fn run_persistence_write<T>(
    operation: impl Future<Output = shared_errors::Result<T>>,
) -> Result<T, IpcError> {
    operation.await.map_err(IpcError::from)
}

#[derive(Clone, Serialize)]
struct AdmissionIdentity {
    local: PathBuf,
    canonical: PathBuf,
    common: PathBuf,
    #[serde(skip)]
    admission: RepositoryAdmission,
}

async fn identity(repo_path: String) -> Result<AdmissionIdentity, IpcError> {
    identity_on(scheduler()?, repo_path, GitOperationKind::Read).await
}

pub async fn admit_conflict_agent_repository(
    repo_path: String,
) -> Result<ConflictAgentAdmission, IpcError> {
    let AdmissionIdentity { admission, .. } = identity(repo_path).await?;
    ConflictAgentAdmission::new(repository_scope_handle(), admission).map_err(IpcError::from)
}

async fn identity_on(
    scheduler: &GitScheduler,
    repo_path: String,
    kind: GitOperationKind,
) -> Result<AdmissionIdentity, IpcError> {
    let endpoint = parse_repository_endpoint(&repo_path)?;
    let job = unique_repository_operation_job("repository-identity", Path::new(&repo_path))?;
    scheduler
        .run(kind, None, Some(job), move |_| {
            let local = match endpoint {
                RepositoryEndpoint::Local { path } => path,
                RepositoryEndpoint::Remote { .. } => {
                    return Err(shared_errors::Error::RepositoryEndpointUnsupported {
                        scheme: REMOTE_SCHEME,
                    });
                }
            };
            let admission = log_scope_result(&local, repository_scope().admit(&local))?;
            Ok(AdmissionIdentity {
                local: admission.local().to_path_buf(),
                canonical: admission.canonical().to_path_buf(),
                common: admission.common().to_path_buf(),
                admission,
            })
        })
        .await
}

pub async fn run_repository_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    repository_operation_on(scheduler()?, repo_path, kind, None, move |_| operation()).await
}

pub async fn run_repository_request_operation<T, F, R>(
    repo_path: String,
    kind: GitOperationKind,
    name: &str,
    request: &R,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
    R: Serialize,
{
    let mut job = repository_request_job(name, Path::new(&repo_path), request)?;
    job.query_key = format!("{}:{}", job.query_key, job.sequence);
    repository_operation_on(scheduler()?, repo_path, kind, Some(job), move |_| operation()).await
}

// see NGG-344: the admitted common dir is the repository identity a caller
// may persist; a second canonicalize would key a worktree, not its repository.
pub async fn run_repository_identity_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf) -> shared_errors::Result<T> + Send + 'static,
{
    repository_operation_on(scheduler()?, repo_path, kind, None, operation).await
}

pub async fn run_repository_identity_job_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    job: JobId,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf) -> shared_errors::Result<T> + Send + 'static,
{
    repository_operation_on(scheduler()?, repo_path, kind, Some(job), operation).await
}

pub async fn run_repository_workdir_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf) -> shared_errors::Result<T> + Send + 'static,
{
    run_repository_workdir_job_operation(repo_path, kind, None, operation).await
}

pub async fn run_repository_workdir_job_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    job: Option<JobId>,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf) -> shared_errors::Result<T> + Send + 'static,
{
    require_read_kind(kind)?;
    let admission_kind =
        if matches!(kind, GitOperationKind::BackgroundRead | GitOperationKind::DiffFiles) {
            kind
        } else {
            GitOperationKind::Read
        };
    let AdmissionIdentity { common, admission, .. } =
        identity_on(scheduler()?, repo_path, admission_kind).await?;
    let job = match job {
        Some(job) => job,
        None => unique_repository_operation_job("repository-workdir", &common)?,
    };
    scheduler()?
        .run(kind, Some(common), Some(job), move |_| {
            log_scope_result(
                admission.local(),
                repository_scope().validate_repository_admission(&admission),
            )?;
            admission.with_workdir_binding(operation)
        })
        .await
}

async fn repository_operation_on<T, F>(
    scheduler: &GitScheduler,
    repo_path: String,
    kind: GitOperationKind,
    job: Option<JobId>,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf) -> shared_errors::Result<T> + Send + 'static,
{
    require_read_kind(kind)?;
    let admission_kind = match kind {
        GitOperationKind::IndexedRead => GitOperationKind::IndexedRead,
        GitOperationKind::BackgroundRead | GitOperationKind::DiffFiles => kind,
        _ => GitOperationKind::Read,
    };
    let AdmissionIdentity { common: identity, admission, .. } =
        identity_on(scheduler, repo_path, admission_kind).await?;
    let job = match job {
        Some(job) => job,
        None => unique_repository_operation_job("repository-operation", &identity)?,
    };
    let repository_identity = identity.clone();
    scheduler
        .run(kind, Some(identity), Some(job), move |_| {
            log_scope_result(
                admission.local(),
                repository_scope().validate_repository_admission(&admission),
            )?;
            admission.with_binding(|| operation(repository_identity))
        })
        .await
}

pub async fn run_repository_job<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    job: JobId,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    require_read_kind(kind)?;
    let AdmissionIdentity { common: identity, admission, .. } = identity(repo_path).await?;
    scheduler()?
        .run(kind, Some(identity.clone()), Some(job), move |context| {
            log_scope_result(
                admission.local(),
                repository_scope().validate_repository_admission(&admission),
            )?;
            admission.with_binding(|| operation(context))
        })
        .await
}

pub fn poll_job(job: &JobId) -> Result<JobProgress, IpcError> {
    scheduler()?.poll(job).map_err(IpcError::from)
}
pub fn cancel_job(request: &JobCancelRequest) -> Result<JobProgress, IpcError> {
    scheduler()?.cancel(request).map_err(IpcError::from)
}
pub fn shutdown_jobs() -> Result<(), IpcError> {
    scheduler()?.shutdown().map_err(IpcError::from)
}

pub async fn shutdown_jobs_and_drain() -> Result<(), IpcError> {
    scheduler()?.shutdown_and_drain().await.map_err(IpcError::from)
}

pub struct HistoryAdmission(Arc<AdmissionIdentity>);
impl HistoryAdmission {
    pub(crate) fn runtime_admission(
        &self,
    ) -> shared_errors::Result<workspace_runtime::history_index::HistoryAdmission> {
        workspace_runtime::history_index::HistoryAdmission::new(
            repository_scope_handle(),
            Arc::new(self.0.admission.clone()),
            workspace_runtime::history_index::HistoryOwner::in_process(),
        )
    }
    pub(crate) fn checkpoint(&self) -> shared_errors::Result<()> {
        let admission = &self.0.admission;
        log_scope_result(
            admission.local(),
            repository_scope().validate_repository_admission(admission),
        )
    }
}
pub async fn admit_history(repo_path: String) -> Result<HistoryAdmission, IpcError> {
    identity(repo_path).await.map(|identity| HistoryAdmission(Arc::new(identity)))
}

pub async fn run_admitted_history_status<F>(
    admission: HistoryAdmission,
    operation: F,
) -> Result<shared_types::HistoryIndexStatus, IpcError>
where
    F: FnOnce(HistoryAdmission) -> shared_errors::Result<shared_types::HistoryIndexStatus>
        + Send
        + 'static,
{
    admitted_history_status_on(scheduler()?, admission, operation).await
}

async fn admitted_history_status_on<F>(
    scheduler: &GitScheduler,
    admission: HistoryAdmission,
    operation: F,
) -> Result<shared_types::HistoryIndexStatus, IpcError>
where
    F: FnOnce(HistoryAdmission) -> shared_errors::Result<shared_types::HistoryIndexStatus>
        + Send
        + 'static,
{
    let retained = HistoryAdmission(Arc::clone(&admission.0));
    let job = unique_repository_operation_job("history-status", &admission.0.common)?;
    scheduler
        .run(GitOperationKind::Read, Some(admission.0.common.clone()), Some(job), move |context| {
            context.checkpoint()?;
            retained.checkpoint()?;
            let status = operation(admission)?;
            retained.checkpoint()?;
            context.checkpoint()?;
            Ok(status)
        })
        .await
}

pub(crate) async fn run_history_query<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(HistoryAdmission) -> shared_errors::Result<T> + Send + 'static,
{
    run_history_query_job(repo_path, kind, None, operation).await
}

pub(crate) async fn run_history_query_job<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    job: Option<JobId>,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(HistoryAdmission) -> shared_errors::Result<T> + Send + 'static,
{
    require_read_kind(kind)?;
    let admitted = HistoryAdmission(Arc::new(identity_on(scheduler()?, repo_path, kind).await?));
    let retained = HistoryAdmission(Arc::clone(&admitted.0));
    let job = match job {
        Some(job) => job,
        None => unique_repository_operation_job("history-query", &admitted.0.common)?,
    };
    scheduler()?
        .run(kind, Some(admitted.0.common.clone()), Some(job), move |context| {
            context.checkpoint()?;
            retained.checkpoint()?;
            let result = operation(admitted)?;
            retained.checkpoint()?;
            context.checkpoint()?;
            Ok(result)
        })
        .await
}

pub async fn run_repository_read(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    operation: workspace_runtime::reads::ReadOperation,
    services: workspace_runtime::reads::ReadServices,
    job: Option<JobId>,
) -> Result<workspace_runtime::reads::ReadResult, IpcError> {
    let lane = operation.lane();
    run_repository_read_in_lane(route, repo_path, operation, services, job, lane).await
}

pub async fn run_repository_read_in_lane(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    operation: workspace_runtime::reads::ReadOperation,
    services: workspace_runtime::reads::ReadServices,
    job: Option<JobId>,
    lane: workspace_runtime::jobs::JobLane,
) -> Result<workspace_runtime::reads::ReadResult, IpcError> {
    let path = match parse_repository_endpoint(&repo_path)? {
        RepositoryEndpoint::Local { path } => path,
        RepositoryEndpoint::Remote { .. } => {
            return remote_routing::read_job_in_lane(route, &repo_path, operation, job, lane).await;
        }
    };
    let _reservation = remote_routing::reserve_local(route, job.as_ref())?;
    scheduler()?
        .run_read_in_lane(repository_scope_handle(), path, operation, services, job, lane)
        .await
}

pub async fn run_repository_mutation(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    operation: workspace_runtime::mutations::MutationOperation,
    job: Option<JobId>,
) -> Result<workspace_runtime::mutations::MutationResult, IpcError> {
    let path = match parse_repository_endpoint(&repo_path)? {
        RepositoryEndpoint::Local { path } => path,
        RepositoryEndpoint::Remote { .. } => {
            return remote_routing::mutation(route, &repo_path, operation, job).await;
        }
    };
    let _reservation = remote_routing::reserve_local(route, job.as_ref())?;
    let owner = crate::desktop_workers::current()?;
    scheduler()?.run_mutation(repository_scope_handle(), path, operation, job, owner.gate()).await
}

pub async fn run_custom_repository_mutation<T, F>(
    repo_path: String,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, &dyn Fn() -> shared_errors::Result<()>) -> shared_errors::Result<T>
        + Send
        + 'static,
{
    custom_repository_mutation_on(
        scheduler()?,
        repo_path,
        GitOperationKind::Mutation,
        "custom-repository-mutation",
        || {},
        move |path, _, checkpoint| operation(path, checkpoint),
    )
    .await
}

pub async fn run_custom_repository_identity_mutation<T, F>(
    repo_path: String,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, PathBuf, &dyn Fn() -> shared_errors::Result<()>) -> shared_errors::Result<T>
        + Send
        + 'static,
{
    custom_repository_mutation_on(
        scheduler()?,
        repo_path,
        GitOperationKind::Mutation,
        "custom-repository-identity-mutation",
        || {},
        operation,
    )
    .await
}

pub async fn run_repository_review_commit_fetch(
    repo_path: String,
    request: git_engine::ReviewCommitFetch,
    credentials: Arc<dyn RepositoryCredentials>,
) -> Result<Vec<String>, IpcError> {
    let encoded = serde_json::to_vec(&request).map_err(|error| {
        IpcError::from(shared_errors::Error::Validation {
            reason: format!("review fetch identity is invalid: {error}"),
        })
    })?;
    let job_name = format!("review-commit-fetch:{:x}", Sha256::digest(encoded));
    custom_repository_mutation_on(
        scheduler()?,
        repo_path,
        GitOperationKind::BackgroundTransportMutation,
        &job_name,
        || {},
        move |path, _, checkpoint| {
            checkpoint()?;
            let repo_path = path.to_str().ok_or_else(|| shared_errors::Error::Validation {
                reason: REVIEW_FETCH_PATH_NOT_UTF8.to_owned(),
            })?;
            with_repository_credentials(credentials.as_ref(), &path, |source| {
                git_engine::fetch_missing_review_commits(repo_path, &request, source)
            })
        },
    )
    .await
}

async fn custom_repository_mutation_on<T, A, F>(
    scheduler: &GitScheduler,
    repo_path: String,
    kind: GitOperationKind,
    job_name: &str,
    admitted: A,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    A: FnOnce() + Send + 'static,
    F: FnOnce(PathBuf, PathBuf, &dyn Fn() -> shared_errors::Result<()>) -> shared_errors::Result<T>
        + Send
        + 'static,
{
    let admission_kind = if kind == GitOperationKind::BackgroundTransportMutation {
        GitOperationKind::BackgroundRead
    } else {
        GitOperationKind::Read
    };
    let AdmissionIdentity { common, admission, .. } =
        identity_on(scheduler, repo_path, admission_kind).await?;
    admitted();
    let owner = crate::desktop_workers::current()?;
    let gate = owner.gate();
    let scope = repository_scope_handle();
    let admission = Arc::new(admission);
    let job = unique_repository_operation_job(job_name, &common)?;
    scheduler
        .run(kind, Some(common), Some(job), move |context| {
            log_scope_result(admission.local(), scope.validate_repository_admission(&admission))?;
            context.checkpoint()?;
            let guard = workspace_runtime::mutations::MutationAdmission::acquire(
                gate.as_ref(),
                Arc::clone(&admission),
            )?;
            let mut outcome = None;
            let mut operation = Some(operation);
            workspace_runtime::mutations::MutationGuard::execute_with_publication(
                guard,
                &mut |publication| {
                    let checkpoint = || {
                        log_scope_result(
                            admission.local(),
                            scope.validate_repository_admission(&admission),
                        )?;
                        context.checkpoint()?;
                        publication()
                    };
                    checkpoint()?;
                    let operation =
                        operation.take().ok_or_else(|| shared_errors::Error::Validation {
                            reason: CUSTOM_MUTATION_OPERATION_REPEATED.to_owned(),
                        })?;
                    outcome = Some(admission.with_binding(|| {
                        operation(
                            admission.canonical().to_path_buf(),
                            admission.common().to_path_buf(),
                            &checkpoint,
                        )
                    })?);
                    Ok(())
                },
            )?;
            outcome.ok_or_else(|| shared_errors::Error::Validation {
                reason: CUSTOM_MUTATION_PUBLICATION_MISSING_RESULT.to_owned(),
            })
        })
        .await
}

// see NGG-374: arbitrary-closure admit/validate/gate dance, since restack
// apply/continue/skip/abort need a store-backed journal mid-mutation that
// `run_repository_mutation`'s fixed `MutationOperation` enum cannot carry.
pub async fn run_repository_stack_mutation<T, F>(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    job: Option<JobId>,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    stack_mutation(route, repo_path, job, MutationInterruption::Unsupported, operation).await
}

pub async fn run_resumable_repository_stack_mutation<T, F>(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    job: Option<JobId>,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    stack_mutation(route, repo_path, job, MutationInterruption::ResumableAtSafePoint, operation)
        .await
}

async fn stack_mutation<T, F>(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    job: Option<JobId>,
    interruption: MutationInterruption,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    let AdmissionIdentity { admission, .. } =
        identity_on(scheduler()?, repo_path, GitOperationKind::Read).await?;
    let job = Some(stack_mutation_job(job, admission.common())?);
    let _reservation = remote_routing::reserve_local(route, job.as_ref())?;
    let owner = crate::desktop_workers::current()?;
    let local = admission.local().to_path_buf();
    let outcome = workspace_runtime::stack_mutation::execute_guarded_stack_mutation(
        &scheduler()?.runtime_clone(),
        repository_scope_handle(),
        Arc::new(admission),
        owner.gate(),
        interruption,
        job,
        operation,
    )
    .await;
    log_scope_result(&local, outcome).map_err(IpcError::from)
}

pub(crate) fn local_job_known(job: &JobId) -> shared_errors::Result<bool> {
    match scheduler()?.poll(job) {
        Ok(_) => Ok(true),
        Err(shared_errors::Error::JobNotFound { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn run_repository_transport(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
    operation: workspace_runtime::transport::TransportOperation,
    credentials: std::sync::Arc<dyn RepositoryCredentials>,
    job: Option<JobId>,
) -> Result<workspace_runtime::transport::TransportResult, IpcError> {
    let path = match parse_repository_endpoint(&repo_path)? {
        RepositoryEndpoint::Local { path } => path,
        RepositoryEndpoint::Remote { .. } => {
            return remote_routing::repository_transport(route, &repo_path, operation, job).await;
        }
    };
    let _reservation = remote_routing::reserve_local(route, job.as_ref())?;
    let owner = crate::desktop_workers::current()?;
    let source = credentials.for_repository(&path);
    let result = scheduler()?
        .run_transport(
            repository_scope_handle(),
            path,
            operation,
            std::sync::Arc::clone(&source),
            job,
            owner.gate(),
        )
        .await;
    let settlement = settle_credentials_off_runtime(source, result).await;
    report_credential_warning(settlement.warning);
    settlement.result.map_err(IpcError::from)
}

pub fn with_repository_credentials<T>(
    credentials: &dyn RepositoryCredentials,
    repository: &Path,
    operation: impl FnOnce(&dyn CredentialSource) -> shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    let source = credentials.for_repository(repository);
    let result = operation(source.as_ref());
    settle_repository_credentials(source.as_ref(), result)
}

pub fn settle_repository_credentials<T>(
    source: &dyn CredentialSource,
    result: shared_errors::Result<T>,
) -> shared_errors::Result<T> {
    let settlement = settle_credentials(source, result);
    report_credential_warning(settlement.warning);
    settlement.result
}

pub(crate) fn report_credential_warning(warning: Option<String>) {
    if let Some(warning) = warning {
        if let Some(app) = CREDENTIAL_WARNING_APP.get() {
            if let Err(error) = app.emit(CREDENTIAL_WARNING_EVENT, &warning) {
                eprintln!("{CREDENTIAL_HELPER_WARNING}: {error}");
            }
            return;
        }
        eprintln!("{CREDENTIAL_HELPER_WARNING}: {warning}");
    }
}

const LEGACY_READ_ONLY: &str = "legacy repository dispatch accepts only read operations";
fn require_read_kind(kind: GitOperationKind) -> shared_errors::Result<()> {
    match kind {
        GitOperationKind::Read
        | GitOperationKind::ExclusiveRead
        | GitOperationKind::IndexedRead
        | GitOperationKind::Refresh
        | GitOperationKind::HeavyRead
        | GitOperationKind::InitialGraph
        | GitOperationKind::BackgroundRead
        | GitOperationKind::BranchDivergence
        | GitOperationKind::IndexBuild
        | GitOperationKind::DiffFiles => Ok(()),
        GitOperationKind::Mutation
        | GitOperationKind::TransportMutation
        | GitOperationKind::BackgroundTransportMutation => {
            Err(shared_errors::Error::Validation { reason: LEGACY_READ_ONLY.to_owned() })
        }
    }
}

pub(crate) fn history_scheduler() -> shared_errors::Result<workspace_runtime::jobs::GitScheduler> {
    Ok(scheduler()?.runtime_clone())
}
