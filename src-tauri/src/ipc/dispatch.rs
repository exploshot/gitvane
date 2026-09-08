mod jobs;

pub use jobs::{GitScheduler, JobContext, SchedulerLimits};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::Serialize;
use shared_types::endpoint::{parse_repository_endpoint, REMOTE_SCHEME};
use shared_types::{
    JobCancelRequest, JobId, JobProgress, RepositoryEndpoint, RepositoryIdentity,
    RepositoryIdentityError,
};

use crate::error::IpcError;

const REPOSITORY_SCOPE_LOCK_POISONED: &str = "repository scope lock is poisoned";
const REPOSITORY_GRANT_GENERATION_EXHAUSTED: &str = "repository grant generation is exhausted";

const REPOSITORY_SCOPE_IDENTITY_OPERATION: &str = "repository_scope_identity";

const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";

const REPOSITORY_IDENTITY_OPERATION: &str = "repository_identity";

const REPOSITORY_IDENTITY_CHANGED: &str =
    "repository identity changed while the Git operation was queued";

const REPOSITORY_SCOPE_REFUSAL_PREFIX: &str = "repository scope refused";

const REFUSAL_METADATA_UNAVAILABLE: &str = "path metadata is unavailable";

const REFUSAL_NOT_A_DIRECTORY: &str = "path does not identify a directory";

const REFUSAL_IDENTITY_UNAVAILABLE: &str = "path identity could not be computed";

const REFUSAL_NOT_GRANTED: &str = "repository was never enrolled in this session";

pub fn repository_identity_from_directory(
    path: &Path,
) -> shared_errors::Result<RepositoryIdentity> {
    RepositoryIdentity::from_directory(path).map_err(map_repository_identity_error)
}

fn map_repository_identity_error(error: RepositoryIdentityError) -> shared_errors::Error {
    match error {
        RepositoryIdentityError::Metadata { path, detail } => shared_errors::Error::Repo {
            operation: REPOSITORY_SCOPE_IDENTITY_OPERATION,
            path: Some(path),
            detail,
        },
        RepositoryIdentityError::NotUtf8 { .. } => {
            shared_errors::Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_string() }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantSource {
    UserDialog,
    RestoredGrant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeEntry {
    pub endpoint: RepositoryEndpoint,
    pub canonical: PathBuf,
    pub granted: GrantSource,
}

#[derive(Debug)]
struct VersionedScopeEntry {
    entry: ScopeEntry,
    generation: u64,
    #[cfg(unix)]
    pin: std::sync::Arc<std::fs::File>,
}

#[derive(Debug, Default)]
struct RepositoryScopeState {
    entries: HashMap<RepositoryIdentity, VersionedScopeEntry>,
    generation: u64,
}

#[derive(Debug, Clone)]
struct AuthorizedGrant {
    identity: RepositoryIdentity,
    generation: u64,
    // Retain the original inode even after revocation until queued admissions drop.
    #[cfg(unix)]
    pin: std::sync::Arc<std::fs::File>,
}
impl PartialEq for AuthorizedGrant {
    fn eq(&self, other: &Self) -> bool {
        let same = self.identity == other.identity && self.generation == other.generation;
        #[cfg(unix)]
        {
            same && std::sync::Arc::ptr_eq(&self.pin, &other.pin)
        }
        #[cfg(not(unix))]
        {
            same
        }
    }
}
impl Eq for AuthorizedGrant {}

#[derive(Debug, Default)]
pub struct RepositoryScope {
    entries: RwLock<RepositoryScopeState>,
}

impl RepositoryScope {
    pub fn insert(
        &self,
        identity: RepositoryIdentity,
        entry: ScopeEntry,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        #[cfg(unix)]
        let pin = {
            let (opened_identity, file) = RepositoryIdentity::open_directory(&entry.canonical)
                .map_err(map_repository_identity_error)?;
            if opened_identity != identity {
                return Err(refuse_repository(&entry.canonical, REFUSAL_NOT_GRANTED));
            }
            std::sync::Arc::new(file)
        };
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        let generation = entries.generation.checked_add(1).ok_or_else(|| {
            shared_errors::Error::Ipc { detail: REPOSITORY_GRANT_GENERATION_EXHAUSTED.to_string() }
        })?;
        entries.generation = generation;
        Ok(entries
            .entries
            .insert(
                identity,
                VersionedScopeEntry {
                    entry,
                    generation,
                    #[cfg(unix)]
                    pin,
                },
            )
            .map(|previous| previous.entry))
    }

    fn authorization(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<AuthorizedGrant>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.get(identity).map(|value| AuthorizedGrant {
            identity: identity.clone(),
            generation: value.generation,
            #[cfg(unix)]
            pin: std::sync::Arc::clone(&value.pin),
        }))
    }

    pub fn lookup(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.get(identity).map(|value| value.entry.clone()))
    }

    pub fn list(&self) -> shared_errors::Result<Vec<(RepositoryIdentity, ScopeEntry)>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries
            .entries
            .iter()
            .map(|(identity, value)| (identity.clone(), value.entry.clone()))
            .collect())
    }

    pub fn remove(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.remove(identity).map(|value| value.entry))
    }
}

fn scope_lock_poisoned() -> shared_errors::Error {
    shared_errors::Error::Ipc { detail: REPOSITORY_SCOPE_LOCK_POISONED.to_string() }
}

pub fn repository_scope() -> &'static RepositoryScope {
    static SCOPE: OnceLock<RepositoryScope> = OnceLock::new();
    SCOPE.get_or_init(RepositoryScope::default)
}

pub fn grant_repository_identity(
    identity: RepositoryIdentity,
    canonical: &Path,
    granted: GrantSource,
) -> shared_errors::Result<()> {
    let text = canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: REPOSITORY_PATH_NOT_UTF8.to_string(),
    })?;
    let endpoint = parse_repository_endpoint(text)?;
    let entry = ScopeEntry { endpoint, canonical: canonical.to_path_buf(), granted };
    repository_scope().insert(identity, entry)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoredGrant {
    Granted,
    Unavailable,
    IdentityMismatch,
}

pub fn restore_repository_grant(
    recorded_identity: &str,
    canonical: &Path,
) -> shared_errors::Result<RestoredGrant> {
    match RepositoryIdentity::from_directory(canonical) {
        Ok(identity) if identity.as_str() == recorded_identity => {
            grant_repository_identity(identity, canonical, GrantSource::RestoredGrant)?;
            Ok(RestoredGrant::Granted)
        }
        Ok(_) => Ok(RestoredGrant::IdentityMismatch),
        Err(RepositoryIdentityError::Metadata { .. }) => Ok(RestoredGrant::Unavailable),
        Err(error) => Err(map_repository_identity_error(error)),
    }
}

pub fn remove_repository_grant(identity: &str) -> shared_errors::Result<bool> {
    let scope = repository_scope();
    let matching = scope
        .list()?
        .into_iter()
        .find(|(candidate, _)| candidate.as_str() == identity)
        .map(|(candidate, _)| candidate);
    match matching {
        Some(candidate) => Ok(scope.remove(&candidate)?.is_some()),
        None => Ok(false),
    }
}

pub fn granted_repository_identities() -> shared_errors::Result<Vec<String>> {
    Ok(repository_scope()
        .list()?
        .into_iter()
        .map(|(identity, _)| identity.as_str().to_owned())
        .collect())
}

fn authorize_repository(path: &Path) -> shared_errors::Result<AuthorizedGrant> {
    let metadata =
        path.metadata().map_err(|_| refuse_repository(path, REFUSAL_METADATA_UNAVAILABLE))?;
    if !metadata.is_dir() {
        return Err(refuse_repository(path, REFUSAL_NOT_A_DIRECTORY));
    }
    let identity = RepositoryIdentity::from_directory(path)
        .map_err(|_| refuse_repository(path, REFUSAL_IDENTITY_UNAVAILABLE))?;
    match repository_scope().authorization(&identity)? {
        Some(grant) => Ok(grant),
        None => Err(refuse_repository(path, REFUSAL_NOT_GRANTED)),
    }
}

fn refuse_repository(path: &Path, reason: &'static str) -> shared_errors::Error {
    log_repository_refusal(path, reason);
    shared_errors::Error::RepositoryNotInSession { path: Some(path.to_path_buf()) }
}

#[cfg(debug_assertions)]
fn log_repository_refusal(path: &Path, reason: &'static str) {
    eprintln!("{REPOSITORY_SCOPE_REFUSAL_PREFIX} ({reason}): {}", path.display());
}

#[cfg(not(debug_assertions))]
fn log_repository_refusal(_path: &Path, _reason: &'static str) {}

pub use workspace_runtime::jobs::GitOperationKind;

fn scheduler() -> &'static GitScheduler {
    static SCHEDULER: OnceLock<GitScheduler> = OnceLock::new();
    SCHEDULER.get_or_init(GitScheduler::default)
}

pub async fn run_git_operation<T, F>(kind: GitOperationKind, operation: F) -> Result<T, IpcError>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    scheduler().run(kind, None, None, move |_| operation()).await
}

// Internal admission result. Only paths contribute to the scheduler payload budget;
// the backend-only identity remains in memory and never becomes a wire capability.
#[derive(Serialize)]
struct AdmissionIdentity {
    local: PathBuf,
    canonical: PathBuf,
    common: PathBuf,
    #[serde(skip)]
    grant: AuthorizedGrant,
}

async fn identity(repo_path: String) -> Result<AdmissionIdentity, IpcError> {
    run_git_operation(GitOperationKind::Read, move || {
        let local = match parse_repository_endpoint(&repo_path)? {
            RepositoryEndpoint::Local { path } => path,
            RepositoryEndpoint::Remote { .. } => {
                return Err(shared_errors::Error::RepositoryEndpointUnsupported {
                    scheme: REMOTE_SCHEME,
                })
            }
        };
        let path = local.as_path();
        let grant = authorize_repository(path)?;
        let canonical = path.canonicalize().map_err(|error| shared_errors::Error::Repo {
            operation: REPOSITORY_IDENTITY_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?;
        let canonical_text = canonical.to_str().ok_or_else(|| {
            shared_errors::Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_string() }
        })?;
        let common = git_engine::repository_identity(canonical_text)?;
        Ok(AdmissionIdentity { local, canonical, common, grant })
    })
    .await
}

pub async fn run_repository_operation<T, F>(
    repo_path: String,
    kind: GitOperationKind,
    operation: F,
) -> Result<T, IpcError>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    let AdmissionIdentity { local, canonical: worktree, common: identity, grant } =
        identity(repo_path).await?;
    scheduler()
        .run(kind, Some(identity.clone()), None, move |_| {
            check_identity(&local, &worktree, &identity, &grant)?;
            operation()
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
    T: Serialize + Send + 'static,
    F: FnOnce(JobContext) -> shared_errors::Result<T> + Send + 'static,
{
    let AdmissionIdentity { local, canonical: worktree, common: identity, grant } =
        identity(repo_path).await?;
    scheduler()
        .run(kind, Some(identity.clone()), Some(job), move |context| {
            check_identity(&local, &worktree, &identity, &grant)?;
            operation(context)
        })
        .await
}

pub fn poll_job(job: &JobId) -> Result<JobProgress, IpcError> {
    scheduler().poll(job).map_err(IpcError::from)
}
pub fn cancel_job(request: &JobCancelRequest) -> Result<JobProgress, IpcError> {
    scheduler().cancel(request).map_err(IpcError::from)
}
pub fn shutdown_jobs() -> Result<(), IpcError> {
    scheduler().shutdown().map_err(IpcError::from)
}

fn check_identity(
    local: &Path,
    worktree: &Path,
    expected: &Path,
    grant: &AuthorizedGrant,
) -> shared_errors::Result<()> {
    let current_grant = authorize_repository(local)?;
    if &current_grant != grant {
        return Err(refuse_repository(local, REFUSAL_NOT_GRANTED));
    }
    let text = local.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: REPOSITORY_PATH_NOT_UTF8.to_string(),
    })?;
    let current = local.canonicalize().map_err(|error| shared_errors::Error::Repo {
        operation: REPOSITORY_IDENTITY_OPERATION,
        path: Some(local.to_path_buf()),
        detail: error.to_string(),
    })?;
    if current != worktree || git_engine::repository_identity(text)? != expected {
        return Err(shared_errors::Error::Validation {
            reason: REPOSITORY_IDENTITY_CHANGED.to_string(),
        });
    }
    Ok(())
}

pub async fn shutdown_jobs_and_drain() -> Result<(), IpcError> {
    scheduler().shutdown_and_drain().await.map_err(IpcError::from)
}

#[cfg(all(test, unix))]
#[path = "../../tests/unit/directory_pins.rs"]
mod directory_pin_tests;

pub(crate) struct HistoryAdmission(AdmissionIdentity);
impl HistoryAdmission {
    pub(crate) fn repository_key(&self) -> &Path {
        &self.0.canonical
    }
    pub(crate) fn checkpoint(&self) -> shared_errors::Result<()> {
        let value = &self.0;
        check_identity(&value.local, &value.canonical, &value.common, &value.grant)
    }
}
pub(crate) async fn admit_history(repo_path: String) -> Result<HistoryAdmission, IpcError> {
    identity(repo_path).await.map(HistoryAdmission)
}

pub(crate) async fn run_history_operation<F>(
    admission: HistoryAdmission,
    operation: F,
) -> Result<(), IpcError>
where
    F: FnOnce(&HistoryAdmission, &JobContext) -> shared_errors::Result<()> + Send + 'static,
{
    scheduler()
        .run(GitOperationKind::Read, Some(admission.0.common.clone()), None, move |context| {
            context.checkpoint()?;
            admission.checkpoint()?;
            operation(&admission, &context)
        })
        .await
}
