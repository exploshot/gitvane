use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::future::Future;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseResult, LeaseService, SystemLeaseClock,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, start_owned_contained_worker,
};
use shared_errors::{Error, MicroVmStage, WorkerError};
use shared_types::agent_runtime::IsolationClass;
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputUpdate};
use shared_types::{
    ListLocalCheckDefinitionsRequest, LocalCheckDefinition, LocalCheckResult, LocalCheckRun,
    LocalCheckRunRefusal, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    LocalRepositoryIdentity, MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_OUTPUT_BYTES,
    PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest, RunLocalChecksOutcome,
};

use crate::agent_runs::{require_fork_confirmation, resolve_repository_choice};
use crate::flow_execution::FlowProgress;

const OWNER: &str = "local-check-runner";
const TASK: &str = "local-check";
const WORKER_CAPACITY: usize = 1;
const HEARTBEAT_SECS: u64 = 1;
const STOP_WINDOW_SECS: u64 = 5;
const TEARDOWN_WINDOW_SECS: u64 = 30;
const OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
const INVALID_DEFINITIONS: &str = "local check definition set is invalid";
const INVALID_REPOSITORY_IDENTITY: &str = "local check repository identity is not UTF-8";
const INVALID_HEAD_OID: &str = "local check head oid is invalid";
const COMMIT_OID_BYTES: usize = 40;
const CLOCK_UNAVAILABLE: &str = "local check timestamp is unavailable";
const WORKER_FAILURE: &str = "local check worker failed";
const GUEST_SHELL: &str = "/bin/sh";
pub const GUEST_SHELL_NAME: &str = "sh";
const MAX_PULL_REQUEST_ID_BYTES: usize = git_engine::MAX_LOCAL_PULL_REQUEST_ID_BYTES;
const CHECK_LOCATION_CHANGED: &str =
    "The repository run location changed. Reopen the form before running.";
const CHECK_WORKTREE_UNAVAILABLE: &str = "check worktree is unavailable";

fn definition_repository_identity(repository_path: &str) -> Result<LocalRepositoryIdentity, Error> {
    let identity = git_engine::repository_identity(repository_path)?;
    let identity = identity
        .to_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_REPOSITORY_IDENTITY.to_owned() })?;
    Ok(LocalRepositoryIdentity::new(identity))
}

pub async fn put_local_check_definition(
    store: &store::SqlStore,
    request: PutLocalCheckDefinitionRequest,
) -> Result<(), Error> {
    validate_definition_set(std::slice::from_ref(&request.definition))?;
    if request.definition.program != GUEST_SHELL_NAME {
        return Err(Error::Validation {
            reason: format!(
                "local check {:?} uses unsupported guest program {:?}; use {GUEST_SHELL_NAME:?} instead",
                request.definition.name, request.definition.program
            ),
        });
    }
    let identity = definition_repository_identity(&request.repository_path)?;
    store.put_local_check_definition(identity, request.definition).await
}

pub async fn list_local_check_definitions(
    store: &store::SqlStore,
    request: ListLocalCheckDefinitionsRequest,
) -> Result<Vec<LocalCheckDefinition>, Error> {
    let identity = definition_repository_identity(&request.repository_path)?;
    store.list_local_check_definitions(identity).await
}

pub async fn remove_local_check_definition(
    store: &store::SqlStore,
    request: RemoveLocalCheckDefinitionRequest,
) -> Result<bool, Error> {
    let identity = definition_repository_identity(&request.repository_path)?;
    store.remove_local_check_definition(identity, request.name).await
}

pub struct BackendGuest {
    backend: Arc<dyn ContainedWorkerBackend>,
    fork_confirmation: Option<ForkConfirmation>,
}

struct ForkConfirmation {
    store: Arc<store::SqlStore>,
    common: PathBuf,
}

impl BackendGuest {
    pub fn new(backend: Arc<dyn ContainedWorkerBackend>) -> Self {
        Self { backend, fork_confirmation: None }
    }
}

pub fn repository_check_guest(
    store: &Arc<store::SqlStore>,
    common: &Path,
    micro_vm: impl FnOnce() -> Result<Option<Arc<dyn ContainedWorkerBackend>>, Error>,
) -> Result<Option<Arc<dyn LocalCheckGuest>>, Error> {
    check_guest(store, common, None, micro_vm)
}

pub fn repository_check_guest_at(
    store: &Arc<store::SqlStore>,
    common: &Path,
    expected: IsolationClass,
    micro_vm: impl FnOnce() -> Result<Option<Arc<dyn ContainedWorkerBackend>>, Error>,
) -> Result<Option<Arc<dyn LocalCheckGuest>>, Error> {
    check_guest(store, common, Some(expected), micro_vm)
}

fn check_guest(
    store: &Arc<store::SqlStore>,
    common: &Path,
    expected: Option<IsolationClass>,
    micro_vm: impl FnOnce() -> Result<Option<Arc<dyn ContainedWorkerBackend>>, Error>,
) -> Result<Option<Arc<dyn LocalCheckGuest>>, Error> {
    let isolation = resolve_repository_choice(store, common)?;
    if expected.is_some_and(|expected| expected != isolation) {
        return Err(Error::Validation { reason: CHECK_LOCATION_CHANGED.to_owned() });
    }
    let guest = match isolation {
        IsolationClass::Host => Some(BackendGuest {
            backend: Arc::new(agents::HostContainedWorkerBackend::default()),
            fork_confirmation: Some(ForkConfirmation {
                store: Arc::clone(store),
                common: common.to_path_buf(),
            }),
        }),
        IsolationClass::MicroVm => micro_vm()?.map(BackendGuest::new),
    };
    Ok(guest.map(|guest| Arc::new(guest) as Arc<dyn LocalCheckGuest>))
}

impl LocalCheckGuest for BackendGuest {
    fn admit_commit(&self, repo_path: &str, head_oid: &str) -> Result<(), Error> {
        match &self.fork_confirmation {
            Some(ForkConfirmation { store, common }) => {
                require_fork_confirmation(store, common, repo_path, head_oid)
            }
            None => Ok(()),
        }
    }

    fn program_path(&self, program: &str) -> Option<PathBuf> {
        (program == GUEST_SHELL_NAME).then(|| PathBuf::from(GUEST_SHELL))
    }

    fn backend(
        &self,
        _worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error> {
        Ok(Arc::clone(&self.backend))
    }
}

pub trait LocalCheckGuest: Send + Sync {
    fn admit_commit(&self, repo_path: &str, head_oid: &str) -> Result<(), Error>;
    fn program_path(&self, program: &str) -> Option<PathBuf>;
    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error>;
}

pub type LocalCheckMutationFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub trait LocalCheckMutationGate: Send + Sync {
    fn create<'a>(
        &'a self,
        repo_path: &'a str,
        head_oid: &'a str,
    ) -> LocalCheckMutationFuture<'a, git_engine::LocalCheckWorktree>;
    fn remove(&self, worktree: git_engine::LocalCheckWorktree) -> LocalCheckMutationFuture<'_, ()>;
}

pub struct ResolvedLocalCheck {
    definition: LocalCheckDefinition,
    program: PathBuf,
}

pub fn resolve_local_check_programs(
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal> {
    let guest = guest.ok_or(LocalCheckRunRefusal::VmUnavailable)?;
    definitions
        .into_iter()
        .map(|definition| {
            let program = guest
                .program_path(&definition.program)
                .ok_or(LocalCheckRunRefusal::GuestTaskUnsupported)?;
            if !program.is_absolute()
                || !program
                    .components()
                    .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
            {
                return Err(LocalCheckRunRefusal::GuestTaskUnsupported);
            }
            Ok(ResolvedLocalCheck { definition, program })
        })
        .collect()
}

struct CheckAuthority {
    path: PathBuf,
    common: PathBuf,
    identity: WorktreeDirectoryIdentity,
}

#[derive(Clone)]
pub struct WorktreeDirectoryIdentity {
    device: u64,
    inode: u64,
    directory: Arc<File>,
}

impl WorktreeDirectoryIdentity {
    pub fn from_open_directory(directory: File) -> std::io::Result<Self> {
        let pinned = directory.metadata()?;
        if !pinned.is_dir() {
            return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
        }
        Ok(Self { device: pinned.dev(), inode: pinned.ino(), directory: Arc::new(directory) })
    }

    pub fn capture(path: &Path) -> std::io::Result<Self> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
        }
        let directory = File::open(path)?;
        let pinned = directory.metadata()?;
        if !pinned.is_dir() || pinned.dev() != metadata.dev() || pinned.ino() != metadata.ino() {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
        Ok(Self { device: pinned.dev(), inode: pinned.ino(), directory: Arc::new(directory) })
    }

    pub fn directory(&self) -> Arc<File> {
        Arc::clone(&self.directory)
    }

    pub fn matches(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|metadata| {
            metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.dev() == self.device
                && metadata.ino() == self.inode
        })
    }
}

impl WorktreeAuthority for CheckAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }
    fn common_repository_path(&self) -> &Path {
        &self.common
    }
    fn validate(&self) -> LeaseResult<()> {
        let actual = self.path.canonicalize().map_err(|_| LeaseError::AuthorityRefused)?;
        if actual != self.path || !self.identity.matches(&self.path) {
            return Err(LeaseError::AuthorityRefused);
        }
        Ok(())
    }
    fn validate_directory(&self, directory: &File) -> LeaseResult<()> {
        let metadata = directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?;
        if metadata.dev() == self.identity.device && metadata.ino() == self.identity.inode {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}

pub async fn run_local_check_suite_contained(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    checks: Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal>,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<RunLocalChecksOutcome, Error> {
    run_local_check_suite_contained_inner(repo_path, pr_id, head_oid, checks, guest, None, None)
        .await
}

pub async fn run_flow_check_suite_contained(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    checks: Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal>,
    guest: Option<&dyn LocalCheckGuest>,
    progress: &dyn FlowProgress,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<RunLocalChecksOutcome, Error> {
    run_local_check_suite_contained_inner(
        repo_path,
        pr_id,
        head_oid,
        checks,
        guest,
        Some(progress),
        gate,
    )
    .await
}

async fn run_local_check_suite_contained_inner(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    checks: Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal>,
    guest: Option<&dyn LocalCheckGuest>,
    progress: Option<&dyn FlowProgress>,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<RunLocalChecksOutcome, Error> {
    let Some(guest) = guest else {
        return Ok(RunLocalChecksOutcome::Refused { reason: LocalCheckRunRefusal::VmUnavailable });
    };
    let checks = match checks {
        Ok(checks) => checks,
        Err(reason) => return Ok(RunLocalChecksOutcome::Refused { reason }),
    };
    if pr_id.is_empty()
        || pr_id.len() > MAX_PULL_REQUEST_ID_BYTES
        || checks.len() > MAX_LOCAL_CHECK_DEFINITIONS
    {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    if head_oid.len() != COMMIT_OID_BYTES || !head_oid.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Validation { reason: INVALID_HEAD_OID.to_owned() });
    }
    let mut names = BTreeSet::new();
    for check in &checks {
        store::validate_local_check_definition(&check.definition)?;
        if !names.insert(&check.definition.name) {
            return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
        }
    }
    let started_at = timestamp()?;
    let mut results = Vec::with_capacity(checks.len());
    for check in checks {
        results.push(
            run_one(
                LocalCheckSource { repo_path, head_oid },
                check.definition,
                check.program,
                guest,
                LocalCheckRunHooks { gate, progress },
            )
            .await?,
        );
    }
    Ok(RunLocalChecksOutcome::Started { run: local_check_run(head_oid, started_at, results)? })
}

fn validate_definition_set(definitions: &[LocalCheckDefinition]) -> Result<(), Error> {
    if definitions.len() > MAX_LOCAL_CHECK_DEFINITIONS {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    let mut names = BTreeSet::new();
    for definition in definitions {
        store::validate_local_check_definition(definition)?;
        if !names.insert(definition.name.clone()) {
            return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
        }
    }
    Ok(())
}

fn unavailable(name: &str, reason: &str) -> LocalCheckResult {
    LocalCheckResult {
        name: name.to_owned(),
        status: LocalCheckStatus::Unavailable { reason: reason.to_owned() },
        output_excerpt: String::new(),
    }
}

fn local_check_run(
    head_oid: &str,
    started_at: i64,
    checks: Vec<LocalCheckResult>,
) -> Result<LocalCheckRun, Error> {
    let failed = checks
        .iter()
        .filter(|check| !matches!(check.status, LocalCheckStatus::Passed))
        .map(|check| check.name.clone())
        .collect::<Vec<_>>();
    let verdict = if checks.is_empty() {
        LocalCheckVerdict::NotRun
    } else if failed.is_empty() {
        LocalCheckVerdict::Green
    } else {
        LocalCheckVerdict::Red { failed }
    };
    Ok(LocalCheckRun {
        head_oid: LocalCommitOid::new(head_oid),
        started_at,
        finished_at: timestamp()?,
        checks,
        verdict,
    })
}

struct LocalCheckSource<'a> {
    repo_path: &'a str,
    head_oid: &'a str,
}

struct LocalCheckRunHooks<'a> {
    gate: Option<&'a dyn LocalCheckMutationGate>,
    progress: Option<&'a dyn FlowProgress>,
}

async fn run_one(
    source: LocalCheckSource<'_>,
    definition: LocalCheckDefinition,
    program: PathBuf,
    guest: &dyn LocalCheckGuest,
    hooks: LocalCheckRunHooks<'_>,
) -> Result<LocalCheckResult, Error> {
    let LocalCheckSource { repo_path, head_oid } = source;
    let LocalCheckRunHooks { gate, progress } = hooks;
    guest.admit_commit(repo_path, head_oid)?;
    let creation = match gate {
        Some(gate) => gate.create(repo_path, head_oid).await,
        None => git_engine::create_local_check_worktree(
            repo_path,
            head_oid,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ),
    };
    let worktree = match creation {
        Ok(worktree) => worktree,
        Err(_) => return Ok(unavailable(&definition.name, CHECK_WORKTREE_UNAVAILABLE)),
    };
    let identity = match WorktreeDirectoryIdentity::capture(worktree.path()) {
        Ok(identity) => identity,
        Err(_) => {
            return finish_local_check(
                &definition.name,
                Ok(unavailable(&definition.name, CHECK_WORKTREE_UNAVAILABLE)),
                remove_local_check(gate, worktree).await,
            );
        }
    };
    let (result, safe_to_remove) = execute_in_worktree(
        &definition,
        program,
        guest,
        worktree.path(),
        worktree.common_repository_path(),
        identity,
        progress,
    )
    .await;
    if !safe_to_remove {
        std::mem::forget(worktree);
        return result;
    }
    let cleanup = remove_local_check(gate, worktree).await;
    finish_local_check(&definition.name, result, cleanup)
}

fn finish_local_check(
    name: &str,
    result: Result<LocalCheckResult, Error>,
    cleanup: Result<(), Error>,
) -> Result<LocalCheckResult, Error> {
    match cleanup {
        Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
            Ok(unavailable(name, CHECK_WORKTREE_UNAVAILABLE))
        }
        other => finish_check(result, other),
    }
}

async fn remove_local_check(
    gate: Option<&dyn LocalCheckMutationGate>,
    worktree: git_engine::LocalCheckWorktree,
) -> Result<(), Error> {
    match gate {
        Some(gate) => gate.remove(worktree).await,
        None => worktree.remove(),
    }
}

fn finish_check(
    result: Result<LocalCheckResult, Error>,
    cleanup: Result<(), Error>,
) -> Result<LocalCheckResult, Error> {
    match (result, cleanup) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) => Err(error),
        (Ok(result), Err(error)) => {
            tracing::warn!(%error, check = result.name, "check worktree left for the next check to remove");
            Ok(result)
        }
        (Err(check), Err(cleanup)) => Err(Error::LocalCheckCleanupFailed {
            check: Box::new(check),
            cleanup: Box::new(cleanup),
        }),
    }
}

pub(crate) async fn execute_in_worktree(
    definition: &LocalCheckDefinition,
    program: PathBuf,
    guest: &dyn LocalCheckGuest,
    worktree_path: &Path,
    common_repository_path: &Path,
    identity: WorktreeDirectoryIdentity,
    progress: Option<&dyn FlowProgress>,
) -> (Result<LocalCheckResult, Error>, bool) {
    let prepared = (|| -> Result<_, Error> {
        let service = Arc::new(
            LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock)).map_err(worker_error)?,
        );
        let authority = Arc::new(CheckAuthority {
            path: worktree_path.canonicalize().map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                    Error::RepositoryPathUnavailable { path: worktree_path.to_path_buf() }
                }
                _ => Error::Repo {
                    operation: TASK,
                    path: Some(worktree_path.to_path_buf()),
                    detail: error.to_string(),
                },
            })?,
            common: common_repository_path.to_path_buf(),
            identity: identity.clone(),
        });
        let handle = service.register_worktree(authority).map_err(worker_error)?;
        let backend = guest.backend(identity.directory())?;
        let profile = WorkerProcessProfile::new(
            program,
            definition.args.iter().map(OsString::from).collect(),
            Vec::new(),
        )
        .map_err(worker_error)?;
        let task = GuestTask::new(WorkerProcessLaunch {
            profile: Arc::new(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: Duration::from_secs(definition.timeout_secs),
                termination_grace: Duration::from_secs(STOP_WINDOW_SECS),
                drain_deadline: Duration::from_secs(TEARDOWN_WINDOW_SECS),
                output_updates: OUTPUT_UPDATES,
            },
        })
        .map_err(worker_error)?;
        let process = start_owned_contained_worker(
            Arc::clone(&service),
            handle,
            OWNER,
            TASK,
            WorkerTiming {
                ttl: Duration::from_secs(shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS),
                heartbeat_interval: Duration::from_secs(HEARTBEAT_SECS),
            },
            task,
            backend,
        )
        .map_err(owned_worker_error)?;
        Ok((service, process))
    })();
    let (service, (process, mut output)) = match prepared {
        Ok(process) => process,
        Err(error) => {
            if shared_errors::is_repository_unavailable_code(error.code())
                || !identity.matches(worktree_path)
            {
                return (Ok(unavailable(&definition.name, CHECK_WORKTREE_UNAVAILABLE)), true);
            }
            return (
                Ok(launch_failed(definition.name.clone(), &bounded_reason(&error.to_string()))),
                true,
            );
        }
    };
    let drain = tokio::spawn(async move {
        let mut excerpt = String::new();
        while let Some(update) = output.recv().await {
            if let WorkerOutputUpdate::Chunk { text, .. } = update {
                append_excerpt(&mut excerpt, text.as_str());
            }
        }
        excerpt
    });
    let started = Instant::now();
    let completion = if let Some(progress) = progress {
        tokio::select! {
            completion = process.wait() => completion,
            () = progress.cancelled() => {
                process.cancel();
                let completion = process.wait().await;
                let safe_to_remove = match service.snapshot() {
                    Ok(snapshot) => completion.teardown_confirmed && snapshot.is_empty(),
                    Err(error) => return (Err(worker_error(error)), false),
                };
                if !safe_to_remove {
                    return (Err(Error::Flow {
                        reason: shared_errors::FlowRejection::ExecutionUnavailable,
                    }), false);
                }
                if drain.await.is_err() {
                    return (Err(Error::Flow {
                        reason: shared_errors::FlowRejection::ExecutionUnavailable,
                    }), safe_to_remove);
                }
                return (Err(Error::Flow {
                    reason: shared_errors::FlowRejection::ExecutionChanged,
                }), safe_to_remove);
            }
        }
    } else {
        process.wait().await
    };
    let elapsed = started.elapsed();
    let timeout = Duration::from_secs(definition.timeout_secs);
    let safe_to_remove = match service.snapshot() {
        Ok(snapshot) => completion.teardown_confirmed && snapshot.is_empty(),
        Err(error) => return (Err(worker_error(error)), false),
    };
    let excerpt = match drain.await {
        Ok(excerpt) => excerpt,
        Err(error) => return (Err(Error::Ipc { detail: error.to_string() }), safe_to_remove),
    };
    let status = classify_contained_wait(completion.outcome, elapsed, timeout);
    (
        Ok(LocalCheckResult { name: definition.name.clone(), status, output_excerpt: excerpt }),
        safe_to_remove,
    )
}

fn classify_contained_wait(
    waited: Result<WorkerOutcome, shared_errors::WorkerProcessWaitError<WorkerOutcome>>,
    elapsed: Duration,
    timeout: Duration,
) -> LocalCheckStatus {
    let outcome = match waited {
        Ok(outcome) => outcome,
        Err(error)
            if matches!(
                error.error.as_ref(),
                WorkerError::Operation(Error::MicroVmRefused { stage: MicroVmStage::Stream, .. })
            ) && elapsed >= timeout =>
        {
            return LocalCheckStatus::TimedOut;
        }
        other => return classify_wait(other),
    };
    outcome_status(outcome)
}

pub fn classify_wait(
    waited: Result<WorkerOutcome, shared_errors::WorkerProcessWaitError<WorkerOutcome>>,
) -> LocalCheckStatus {
    let outcome = match waited {
        Ok(outcome) => outcome,
        Err(error) if error.error.repository_unavailable().is_some() => {
            return LocalCheckStatus::Unavailable { reason: CHECK_WORKTREE_UNAVAILABLE.to_owned() };
        }
        Err(error) if advisory_release_failure(&error.error) => match error.outcome {
            Some(outcome) => outcome,
            None => {
                return LocalCheckStatus::LaunchFailed {
                    reason: bounded_reason(&error.error.to_string()),
                };
            }
        },
        Err(error) => {
            if let Some(outcome) = error.outcome
                && let Some((session_id, residue)) = teardown_failure(&error.error)
            {
                let exit_code = match outcome {
                    WorkerOutcome::Exited { code } => Some(i32::from(code)),
                    WorkerOutcome::Signaled { signal } => Some(-i32::from(signal.value())),
                    WorkerOutcome::Fenced {} | WorkerOutcome::LaunchFailed {} => None,
                };
                if let Some(exit_code) = exit_code {
                    return LocalCheckStatus::TeardownFailed {
                        exit_code,
                        session_id: session_id.clone(),
                        residue: residue.to_vec(),
                    };
                }
            }
            return LocalCheckStatus::LaunchFailed {
                reason: bounded_reason(&error.error.to_string()),
            };
        }
    };
    outcome_status(outcome)
}

fn teardown_failure(
    error: &WorkerError,
) -> Option<(&shared_errors::MicroVmSessionId, &[shared_errors::TeardownResidue])> {
    match error {
        WorkerError::Operation(Error::MicroVmTeardown { session_id, residue }) => {
            Some((session_id, residue))
        }
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            teardown_failure(cause).or_else(|| teardown_failure(completion))
        }
        _ => None,
    }
}

fn outcome_status(outcome: WorkerOutcome) -> LocalCheckStatus {
    match outcome {
        WorkerOutcome::Exited { code: 0 } => LocalCheckStatus::Passed,
        WorkerOutcome::Exited { code } => LocalCheckStatus::Failed { exit_code: i32::from(code) },
        WorkerOutcome::Signaled { signal } => {
            LocalCheckStatus::Failed { exit_code: -i32::from(signal.value()) }
        }
        WorkerOutcome::Fenced {} | WorkerOutcome::LaunchFailed {} => {
            LocalCheckStatus::LaunchFailed { reason: WORKER_FAILURE.to_owned() }
        }
    }
}

fn advisory_release_failure(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Operation(Error::Repo { operation, .. })
        if *operation == shared_errors::AGENT_LEASE_ADVISORY_OPERATION)
}

fn launch_failed(name: String, reason: &str) -> LocalCheckResult {
    LocalCheckResult {
        name,
        status: LocalCheckStatus::LaunchFailed { reason: bounded_reason(reason) },
        output_excerpt: String::new(),
    }
}

fn append_excerpt(output: &mut String, text: &str) {
    let remaining = MAX_LOCAL_CHECK_OUTPUT_BYTES.saturating_sub(output.len());
    if remaining == 0 {
        return;
    }
    let mut end = 0;
    for (index, _) in text.char_indices() {
        if index > remaining {
            break;
        }
        end = index;
    }
    if text.len() <= remaining {
        output.push_str(text);
    } else if end > 0 {
        output.push_str(&text[..end]);
    }
}

pub(crate) fn bounded_reason(reason: &str) -> String {
    let max = shared_types::MAX_LOCAL_CHECK_FAILURE_REASON_BYTES;
    if reason.len() <= max {
        return reason.to_owned();
    }
    let mut end = 0;
    for (index, _) in reason.char_indices() {
        if index > max {
            break;
        }
        end = index;
    }
    reason[..end].to_owned()
}

fn worker_error(error: impl std::fmt::Display) -> Error {
    Error::Agent { agent: OWNER.to_owned(), operation: TASK, detail: error.to_string() }
}

fn owned_worker_error(error: WorkerError) -> Error {
    match error.repository_unavailable() {
        Some(repository_error) => repository_error,
        None => worker_error(error),
    }
}

fn timestamp() -> Result<i64, Error> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })
}
