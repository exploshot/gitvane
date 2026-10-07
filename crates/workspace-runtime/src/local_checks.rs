use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseResult, LeaseService, SystemLeaseClock,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, start_owned_contained_worker,
};
use dependency_insights::revision;
use shared_errors::{Error, MicroVmStage, WorkerError};
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputUpdate};
use shared_types::{
    DEPENDENCY_ECOSYSTEMS, DependencyInsight, Ecosystem, LocalCheckDefinition, LocalCheckResult,
    LocalCheckRun, LocalCheckRunRefusal, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_OUTPUT_BYTES, ResolutionState,
    RunLocalChecksOutcome,
};

const OWNER: &str = "local-check-runner";
const TASK: &str = "local-check";
const WORKER_CAPACITY: usize = 1;
const HEARTBEAT_SECS: u64 = 1;
const STOP_WINDOW_SECS: u64 = 5;
const OUTPUT_UPDATES: usize = 64;
const INVALID_DEFINITIONS: &str = "local check definition set is invalid";
const INVALID_HEAD_OID: &str = "local check head oid is invalid";
const COMMIT_OID_BYTES: usize = 40;
const CLOCK_UNAVAILABLE: &str = "local check timestamp is unavailable";
const WORKER_FAILURE: &str = "local check worker failed";
const GUEST_SHELL: &str = "/bin/sh";
const GUEST_SHELL_NAME: &str = "sh";
const MAX_PULL_REQUEST_ID_BYTES: usize = git_engine::MAX_LOCAL_PULL_REQUEST_ID_BYTES;
const REVIEW_CHECK_TIMEOUT_SECS: u64 = 300;
const DEPENDENCY_FAILURE_EXIT_CODE: i32 = 1;
const GUEST_COMMAND_NOT_FOUND_EXIT_CODE: i32 = 127;
const CHECKS_PER_ECOSYSTEM: usize = 2;
const CARGO_DEPENDENCY_CHECK: &str = "cargo-dependencies";
const NPM_DEPENDENCY_CHECK: &str = "npm-dependencies";
const CARGO_LINT_CHECK: &str = "cargo-lint";
const NPM_LINT_CHECK: &str = "npm-lint";
const CARGO_LINT_SCRIPT: &str = "cd \"$1\" && cargo clippy --locked --offline -- -D warnings";
const NPM_LINT_SCRIPT: &str = "cd \"$1\" && npm run lint";
const GUEST_SCRIPT_OPTION: &str = "-c";
const ECOSYSTEM_UNDETECTED: &str = "ecosystem manifest was not found at the reviewed commit";
const REVIEW_SOURCE_UNAVAILABLE: &str = "reviewed revision could not be inspected";
const REVIEW_DOCUMENT_LIMIT: &str = "reviewed dependency documents exceeded their limit";
const REVIEW_DOCUMENT_MISSING: &str = "reviewed dependency document is missing";
const DEPENDENCY_UNAVAILABLE: &str = "dependency resolution is unavailable";
const LINTER_UNAVAILABLE: &str = "linter is unavailable in the contained guest";
const VM_UNAVAILABLE: &str = "contained guest is unavailable";

struct BackendGuest {
    backend: Arc<dyn ContainedWorkerBackend>,
}

impl LocalCheckGuest for BackendGuest {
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
    fn program_path(&self, program: &str) -> Option<PathBuf>;
    fn backend(
        &self,
        worktree_directory: Arc<File>,
    ) -> Result<Arc<dyn ContainedWorkerBackend>, Error>;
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

pub async fn run_local_check_suite(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
) -> Result<RunLocalChecksOutcome, Error> {
    run_local_check_suite_with_backend(repo_path, pr_id, head_oid, definitions, None).await
}

pub async fn run_local_check_suite_with_backend(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    backend: Option<Arc<dyn ContainedWorkerBackend>>,
) -> Result<RunLocalChecksOutcome, Error> {
    let guest = backend.map(|backend| BackendGuest { backend });
    let guest = guest.as_ref().map(|guest| guest as &dyn LocalCheckGuest);
    let checks = resolve_local_check_programs(definitions, guest);
    run_local_check_suite_contained(repo_path, pr_id, head_oid, checks, guest).await
}

pub async fn run_local_check_suite_contained(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    checks: Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal>,
    guest: Option<&dyn LocalCheckGuest>,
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
        results.push(run_one(repo_path, head_oid, check.definition, check.program, guest).await?);
    }
    Ok(RunLocalChecksOutcome::Started { run: local_check_run(head_oid, started_at, results)? })
}

pub async fn run_review_check_suite_contained(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<RunLocalChecksOutcome, Error> {
    if pr_id.is_empty()
        || pr_id.len() > MAX_PULL_REQUEST_ID_BYTES
        || head_oid.len() != COMMIT_OID_BYTES
        || !head_oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        || definitions.len()
            > MAX_LOCAL_CHECK_DEFINITIONS - DEPENDENCY_ECOSYSTEMS.len() * CHECKS_PER_ECOSYSTEM
    {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    let mut names = BTreeSet::new();
    for name in [CARGO_DEPENDENCY_CHECK, NPM_DEPENDENCY_CHECK, CARGO_LINT_CHECK, NPM_LINT_CHECK] {
        names.insert(name.to_owned());
    }
    for definition in &definitions {
        store::validate_local_check_definition(definition)?;
        if !names.insert(definition.name.clone()) {
            return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
        }
    }
    let started_at = timestamp()?;
    let mut results = Vec::with_capacity(names.len());
    let source_available = match review_documents(repo_path, head_oid) {
        Ok(documents) => {
            for ecosystem in DEPENDENCY_ECOSYSTEMS {
                let manifests = documents
                    .keys()
                    .filter(|path| path.rsplit('/').next() == Some(ecosystem.manifest_file_name()))
                    .collect::<Vec<_>>();
                let (dependency_name, lint_name, script) = review_check_names(ecosystem);
                if manifests.is_empty() {
                    results.push(unavailable(dependency_name, ECOSYSTEM_UNDETECTED));
                    results.push(unavailable(lint_name, ECOSYSTEM_UNDETECTED));
                    continue;
                }
                let insights = revision::analyze(&documents, &[ecosystem]);
                let (status, output_excerpt) = dependency_status(insights);
                results.push(LocalCheckResult {
                    name: dependency_name.to_owned(),
                    status,
                    output_excerpt,
                });
                let mut lint = LocalCheckResult {
                    name: lint_name.to_owned(),
                    status: LocalCheckStatus::Passed,
                    output_excerpt: String::new(),
                };
                for manifest in manifests {
                    let directory = manifest.rsplit_once('/').map_or(".", |(parent, _)| parent);
                    let result =
                        run_review_linter(repo_path, head_oid, lint_name, script, directory, guest)
                            .await?;
                    append_excerpt(
                        &mut lint.output_excerpt,
                        &format!("{directory}: {:?}\n{}\n", result.status, result.output_excerpt),
                    );
                    if matches!(&lint.status, LocalCheckStatus::Passed)
                        && !matches!(&result.status, LocalCheckStatus::Passed)
                    {
                        lint.status = result.status;
                    }
                }
                results.push(lint);
            }
            true
        }
        Err(_) => {
            for ecosystem in DEPENDENCY_ECOSYSTEMS {
                let (dependency_name, lint_name, _) = review_check_names(ecosystem);
                results.push(unavailable(dependency_name, REVIEW_SOURCE_UNAVAILABLE));
                results.push(unavailable(lint_name, REVIEW_SOURCE_UNAVAILABLE));
            }
            false
        }
    };
    for definition in definitions {
        let name = definition.name.clone();
        if !source_available {
            results.push(unavailable(&name, REVIEW_SOURCE_UNAVAILABLE));
            continue;
        }
        let Some(guest) = guest else {
            results.push(unavailable(&name, VM_UNAVAILABLE));
            continue;
        };
        let Some(program) = guest.program_path(&definition.program) else {
            results.push(unavailable(&name, LINTER_UNAVAILABLE));
            continue;
        };
        if !valid_guest_program(&program) {
            results.push(unavailable(&name, LINTER_UNAVAILABLE));
            continue;
        }
        results.push(run_one(repo_path, head_oid, definition, program, guest).await?);
    }
    Ok(RunLocalChecksOutcome::Started { run: local_check_run(head_oid, started_at, results)? })
}

fn review_documents(repo_path: &str, head_oid: &str) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let source = git_engine::RevisionBlobSource::open(repo_path)?;
    let reader = source.revision(head_oid)?;
    let names = revision::MANIFEST_NAMES
        .iter()
        .chain(revision::RELATED_NAMES.iter())
        .map(|name| (*name).to_owned())
        .collect();
    let listing = reader.list_blob_paths_by_name(&names)?;
    if listing.truncation != git_engine::RevisionTreeListingTruncation::Complete
        || listing.paths.len() > revision::MAX_REVISION_DOCUMENTS
    {
        return Err(Error::Validation { reason: REVIEW_DOCUMENT_LIMIT.to_owned() });
    }
    let mut documents = BTreeMap::new();
    let mut total = 0usize;
    for path in listing.paths {
        let bytes = reader
            .read_blob_bytes(&path)?
            .ok_or_else(|| Error::Validation { reason: REVIEW_DOCUMENT_MISSING.to_owned() })?;
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| Error::Validation { reason: REVIEW_DOCUMENT_LIMIT.to_owned() })?;
        if total > revision::MAX_REVISION_BYTES {
            return Err(Error::Validation { reason: REVIEW_DOCUMENT_LIMIT.to_owned() });
        }
        documents.insert(path, bytes);
    }
    Ok(documents)
}

fn review_check_names(ecosystem: Ecosystem) -> (&'static str, &'static str, &'static str) {
    match ecosystem {
        Ecosystem::CratesIo => (CARGO_DEPENDENCY_CHECK, CARGO_LINT_CHECK, CARGO_LINT_SCRIPT),
        Ecosystem::Npm => (NPM_DEPENDENCY_CHECK, NPM_LINT_CHECK, NPM_LINT_SCRIPT),
    }
}

fn dependency_status(
    insights: Result<Vec<DependencyInsight>, Error>,
) -> (LocalCheckStatus, String) {
    match insights {
        Err(error) => (
            LocalCheckStatus::Failed { exit_code: DEPENDENCY_FAILURE_EXIT_CODE },
            bounded_reason(&error.to_string()),
        ),
        Ok(insights) => {
            let unresolved = insights
                .iter()
                .filter(|insight| {
                    matches!(
                        insight.resolution_state,
                        ResolutionState::Unresolved | ResolutionState::LockfileMalformed
                    )
                })
                .count();
            let unavailable = insights
                .iter()
                .filter(|insight| {
                    matches!(
                        insight.resolution_state,
                        ResolutionState::LockfileMissing | ResolutionState::UnsupportedSource
                    )
                })
                .count();
            let status = if unresolved > 0 {
                LocalCheckStatus::Failed { exit_code: DEPENDENCY_FAILURE_EXIT_CODE }
            } else if unavailable > 0 {
                LocalCheckStatus::Unavailable { reason: DEPENDENCY_UNAVAILABLE.to_owned() }
            } else {
                LocalCheckStatus::Passed
            };
            (
                status,
                format!(
                    "{} dependencies inspected; {unresolved} unresolved; {unavailable} unavailable",
                    insights.len()
                ),
            )
        }
    }
}

async fn run_review_linter(
    repo_path: &str,
    head_oid: &str,
    name: &str,
    script: &str,
    directory: &str,
    guest: Option<&dyn LocalCheckGuest>,
) -> Result<LocalCheckResult, Error> {
    let Some(guest) = guest else {
        return Ok(unavailable(name, VM_UNAVAILABLE));
    };
    let Some(program) = guest.program_path(GUEST_SHELL_NAME) else {
        return Ok(unavailable(name, LINTER_UNAVAILABLE));
    };
    if !valid_guest_program(&program) {
        return Ok(unavailable(name, LINTER_UNAVAILABLE));
    }
    let definition = LocalCheckDefinition {
        name: name.to_owned(),
        program: GUEST_SHELL_NAME.to_owned(),
        args: vec![
            GUEST_SCRIPT_OPTION.to_owned(),
            script.to_owned(),
            GUEST_SHELL_NAME.to_owned(),
            directory.to_owned(),
        ],
        timeout_secs: REVIEW_CHECK_TIMEOUT_SECS,
    };
    store::validate_local_check_definition(&definition)?;
    let mut result = run_one(repo_path, head_oid, definition, program, guest).await?;
    if result.status == (LocalCheckStatus::Failed { exit_code: GUEST_COMMAND_NOT_FOUND_EXIT_CODE })
    {
        result.status = LocalCheckStatus::Unavailable { reason: LINTER_UNAVAILABLE.to_owned() };
    }
    Ok(result)
}

fn unavailable(name: &str, reason: &str) -> LocalCheckResult {
    LocalCheckResult {
        name: name.to_owned(),
        status: LocalCheckStatus::Unavailable { reason: reason.to_owned() },
        output_excerpt: String::new(),
    }
}

fn valid_guest_program(program: &Path) -> bool {
    program.is_absolute()
        && program
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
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

async fn run_one(
    repo_path: &str,
    head_oid: &str,
    definition: LocalCheckDefinition,
    program: PathBuf,
    guest: &dyn LocalCheckGuest,
) -> Result<LocalCheckResult, Error> {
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
    let (result, safe_to_remove) =
        execute_in_worktree(&definition, program, guest, &worktree, identity).await;
    if !safe_to_remove {
        std::mem::forget(worktree);
        return result;
    }
    let executed = result?;
    let cleanup = worktree.remove();
    finish_check(Ok(executed), cleanup)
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
    definition: &LocalCheckDefinition,
    program: PathBuf,
    guest: &dyn LocalCheckGuest,
    worktree: &git_engine::LocalCheckWorktree,
    identity: WorktreeDirectoryIdentity,
) -> (Result<LocalCheckResult, Error>, bool) {
    let prepared = (|| -> Result<_, Error> {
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
        let backend = guest.backend(identity.directory())?;
        let profile = WorkerProcessProfile::new(
            program,
            definition.args.iter().map(OsString::from).collect(),
            Vec::new(),
        )
        .map_err(worker_error)?
        .with_working_directory(identity.directory());
        let task = GuestTask::new(WorkerProcessLaunch {
            profile: Arc::new(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: Duration::from_secs(definition.timeout_secs),
                termination_grace: Duration::from_secs(STOP_WINDOW_SECS),
                drain_deadline: Duration::from_secs(STOP_WINDOW_SECS),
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
        .map_err(worker_error)?;
        Ok((service, process))
    })();
    let (service, (process, mut output)) = match prepared {
        Ok(process) => process,
        Err(error) => {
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
    let completion = process.wait().await;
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
                &error.error,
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
        Err(error) if advisory_release_failure(&error.error) => match error.outcome {
            Some(outcome) => outcome,
            None => {
                return LocalCheckStatus::LaunchFailed {
                    reason: bounded_reason(&error.error.to_string()),
                };
            }
        },
        Err(error) => {
            return LocalCheckStatus::LaunchFailed {
                reason: bounded_reason(&error.error.to_string()),
            };
        }
    };
    outcome_status(outcome)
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

fn timestamp() -> Result<i64, Error> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error::Validation { reason: CLOCK_UNAVAILABLE.to_owned() })
}
