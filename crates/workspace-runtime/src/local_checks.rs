use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseResult, LeaseService,
    MIN_WORKER_OUTPUT_UPDATES, SystemLeaseClock, WORKER_PROCESS_RUNTIME_OPERATION,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, start_owned_contained_worker,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, WorkerError};
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputUpdate};
use shared_types::{
    LocalCheckDefinition, LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict,
    LocalCommitOid, MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_OUTPUT_BYTES,
};

const OWNER: &str = "local-check-runner";
const TASK: &str = "local-check";
const WORKER_CAPACITY: usize = 1;
const HEARTBEAT_SECS: u64 = 1;
const STOP_WINDOW_SECS: u64 = 5;
const OUTPUT_UPDATES: usize = 64;
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
const PATH_VARIABLE: &str = "PATH";
const INVALID_DEFINITIONS: &str = "local check definition set is invalid";
const INVALID_HEAD_OID: &str = "local check head oid is invalid";
const COMMIT_OID_BYTES: usize = 40;
const PROGRAM_NOT_FOUND: &str = "local check program was not found on the runner PATH";
const PROGRAM_UNSAFE: &str = "local check program resolves inside the repository";
const CLOCK_UNAVAILABLE: &str = "local check timestamp is unavailable";
const WORKER_FAILURE: &str = "local check worker failed";
const GUEST_SHELL: &str = "/bin/sh";
const GUEST_SHELL_NAME: &str = "sh";
const MAX_PULL_REQUEST_ID_BYTES: usize = git_engine::MAX_LOCAL_PULL_REQUEST_ID_BYTES;
const _: () = assert!(OUTPUT_UPDATES >= MIN_WORKER_OUTPUT_UPDATES);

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

pub async fn run_local_check_suite(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
) -> Result<LocalCheckRun, Error> {
    run_local_check_suite_with_backend(repo_path, pr_id, head_oid, definitions, None).await
}

pub async fn run_local_check_suite_with_backend(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
) -> Result<LocalCheckRun, Error> {
    if pr_id.is_empty()
        || pr_id.len() > MAX_PULL_REQUEST_ID_BYTES
        || definitions.len() > MAX_LOCAL_CHECK_DEFINITIONS
    {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    if head_oid.len() != COMMIT_OID_BYTES || !head_oid.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Validation { reason: INVALID_HEAD_OID.to_owned() });
    }
    let mut names = BTreeSet::new();
    for definition in &definitions {
        store::validate_local_check_definition(definition)?;
        if !names.insert(&definition.name) {
            return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
        }
    }
    let started_at = timestamp()?;
    if definitions.is_empty() {
        return Ok(LocalCheckRun {
            head_oid: LocalCommitOid::new(head_oid),
            started_at,
            finished_at: timestamp()?,
            checks: Vec::new(),
            verdict: LocalCheckVerdict::NotRun,
        });
    }
    let mut checks = Vec::with_capacity(definitions.len());
    for definition in definitions {
        checks.push(run_one(repo_path, head_oid, definition, backend.as_ref()).await?);
    }
    let failed = checks
        .iter()
        .filter(|check| !matches!(check.status, LocalCheckStatus::Passed))
        .map(|check| check.name.clone())
        .collect::<Vec<_>>();
    let verdict = if failed.is_empty() {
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

async fn run_one(
    repo_path: &str,
    head_oid: &str,
    definition: LocalCheckDefinition,
    backend: Option<&Arc<dyn ContainedWorkerBackend>>,
) -> Result<LocalCheckResult, Error> {
    let Some(backend) = backend else {
        return Ok(launch_failed(definition.name, &missing_vm().to_string()));
    };
    if definition.program != GUEST_SHELL_NAME {
        return Ok(launch_failed(definition.name, &unsupported_command().to_string()));
    }
    let worktree = git_engine::create_local_check_worktree(repo_path, head_oid)?;
    let identity = match WorktreeDirectoryIdentity::capture(worktree.path()) {
        Ok(identity) => identity,
        Err(error) => {
            return finish_check(
                Err(Error::Repo {
                    operation: TASK,
                    path: Some(worktree.path().to_path_buf()),
                    detail: error.to_string(),
                }),
                worktree.remove(),
            );
        }
    };
    let result = execute_in_worktree(backend, &definition, &worktree, identity).await;
    if result.is_err() {
        return result;
    }
    let cleanup = worktree.remove();
    finish_check(result, cleanup)
}

fn launch_failed(name: String, reason: &str) -> LocalCheckResult {
    LocalCheckResult {
        name,
        status: LocalCheckStatus::LaunchFailed { reason: bounded_reason(reason) },
        output_excerpt: String::new(),
    }
}

fn missing_vm() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    }
}

fn unsupported_command() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::UnsupportedGuestCommand,
    }
}

pub fn finish_check(
    result: Result<LocalCheckResult, Error>,
    cleanup: Result<(), Error>,
) -> Result<LocalCheckResult, Error> {
    match (result, cleanup) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(check), Err(cleanup)) => Err(Error::LocalCheckCleanupFailed {
            check: Box::new(check),
            cleanup: Box::new(cleanup),
        }),
    }
}

async fn execute_in_worktree(
    backend: &Arc<dyn ContainedWorkerBackend>,
    definition: &LocalCheckDefinition,
    worktree: &git_engine::LocalCheckWorktree,
    identity: WorktreeDirectoryIdentity,
) -> Result<LocalCheckResult, Error> {
    let service = Arc::new(
        LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .map_err(worker_error)?,
    );
    let authority = Arc::new(CheckAuthority {
        path: worktree.path().canonicalize().map_err(|error| Error::Repo {
            operation: TASK,
            path: Some(worktree.path().to_path_buf()),
            detail: error.to_string(),
        })?,
        common: worktree.common_repository_path().to_path_buf(),
        identity: identity.clone(),
    });
    let handle = service.register_worktree(authority).map_err(worker_error)?;
    let timeout = Duration::from_secs(definition.timeout_secs);
    let ttl = Duration::from_secs(shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS);
    let profile = WorkerProcessProfile::new(
        PathBuf::from(GUEST_SHELL),
        definition.args.iter().map(OsString::from).collect(),
        Vec::new(),
    )
    .map_err(worker_error)?
    .with_working_directory(identity.directory());
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: timeout,
            termination_grace: Duration::from_secs(STOP_WINDOW_SECS),
            drain_deadline: Duration::from_secs(STOP_WINDOW_SECS),
            output_updates: OUTPUT_UPDATES,
        },
    })
    .map_err(worker_error)?;
    let launched = start_owned_contained_worker(
        Arc::clone(&service),
        handle,
        OWNER,
        TASK,
        WorkerTiming { ttl, heartbeat_interval: Duration::from_secs(HEARTBEAT_SECS) },
        task,
        Arc::clone(backend),
    );
    let (process, mut output) = match launched {
        Ok(value) => value,
        Err(error) => {
            return Ok(LocalCheckResult {
                name: definition.name.clone(),
                status: LocalCheckStatus::LaunchFailed {
                    reason: bounded_reason(&error.to_string()),
                },
                output_excerpt: String::new(),
            });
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
    let waited = process.wait().await;
    let excerpt = drain.await.map_err(|error| Error::Ipc { detail: error.to_string() })?;
    if let Err(error) = &waited {
        if let Some(teardown) = teardown_error(&error.error) {
            return Err(teardown);
        }
        if !service.snapshot().map_err(worker_error)?.is_empty() {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Stop,
                reason: MicroVmRefusal::InsufficientIsolation,
            });
        }
        return Ok(launch_failed(definition.name.clone(), &error.to_string()));
    }
    let status = classify_wait(waited);
    Ok(LocalCheckResult { name: definition.name.clone(), status, output_excerpt: excerpt })
}

fn teardown_error(error: &WorkerError) -> Option<Error> {
    match error {
        WorkerError::Operation(Error::MicroVmTeardown { session_id, residue }) => {
            Some(Error::MicroVmTeardown {
                session_id: session_id.clone(),
                residue: residue.clone(),
            })
        }
        WorkerError::StoppingFailed { cause, completion }
        | WorkerError::ReleaseFailed { cause, release: completion } => {
            teardown_error(cause).or_else(|| teardown_error(completion))
        }
        _ => None,
    }
}

pub fn classify_wait(
    waited: Result<WorkerOutcome, shared_errors::WorkerProcessWaitError<WorkerOutcome>>,
) -> LocalCheckStatus {
    let outcome = match waited {
        Ok(outcome) => outcome,
        Err(error) if worker_timed_out(&error.error) => return LocalCheckStatus::TimedOut,
        Err(error) if advisory_release_failure(&error.error) => {
            eprintln!("local check worker completion: {error}");
            match error.outcome {
                Some(outcome) => outcome,
                None => {
                    return LocalCheckStatus::LaunchFailed {
                        reason: bounded_reason(&error.error.to_string()),
                    };
                }
            }
        }
        Err(error) => {
            return LocalCheckStatus::LaunchFailed {
                reason: bounded_reason(&error.error.to_string()),
            };
        }
    };
    match outcome {
        WorkerOutcome::Exited { code: 0 } => LocalCheckStatus::Passed,
        WorkerOutcome::Exited { code } => LocalCheckStatus::Failed { exit_code: i32::from(code) },
        WorkerOutcome::Signaled { signal } => {
            LocalCheckStatus::Failed { exit_code: -i32::from(signal.value()) }
        }
        WorkerOutcome::Fenced {} => {
            LocalCheckStatus::LaunchFailed { reason: WORKER_FAILURE.to_owned() }
        }
        WorkerOutcome::LaunchFailed {} => {
            LocalCheckStatus::LaunchFailed { reason: WORKER_FAILURE.to_owned() }
        }
    }
}

fn advisory_release_failure(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Operation(Error::Repo { operation, .. })
        if *operation == shared_errors::AGENT_LEASE_ADVISORY_OPERATION)
}

pub fn resolve_program(
    search_path: &OsString,
    program: &str,
    repository_roots: &[PathBuf],
) -> Result<File, String> {
    for directory in std::env::split_paths(search_path) {
        if !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(program);
        let executable =
            match OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&candidate) {
                Ok(executable) => executable,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(bounded_reason(&error.to_string())),
            };
        let metadata = match executable.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return Err(bounded_reason(&error.to_string())),
        };
        if !metadata.is_file() || metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK == 0 {
            continue;
        }
        let canonical =
            candidate.canonicalize().map_err(|error| bounded_reason(&error.to_string()))?;
        let canonical_metadata =
            std::fs::metadata(&canonical).map_err(|error| bounded_reason(&error.to_string()))?;
        if metadata.dev() != canonical_metadata.dev() || metadata.ino() != canonical_metadata.ino()
        {
            return Err(PROGRAM_UNSAFE.to_owned());
        }
        if repository_roots.iter().any(|root| canonical.starts_with(root)) {
            return Err(PROGRAM_UNSAFE.to_owned());
        }
        return Ok(executable);
    }
    Err(PROGRAM_NOT_FOUND.to_owned())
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

fn bounded_reason(reason: &str) -> String {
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

fn worker_timed_out(error: &WorkerError) -> bool {
    match error {
        WorkerError::Operation(Error::Agent { operation, .. }) => {
            *operation == WORKER_PROCESS_RUNTIME_OPERATION
        }
        WorkerError::StoppingFailed { cause, completion } => {
            worker_timed_out(cause) || worker_timed_out(completion)
        }
        WorkerError::ReleaseFailed { cause, .. } => worker_timed_out(cause),
        _ => false,
    }
}

fn timestamp() -> Result<i64, Error> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })
}
