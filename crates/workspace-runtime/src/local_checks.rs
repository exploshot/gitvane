use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::future::Future;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agents::{
    ContainedWorkerBackend, GuestTask, LeaseError, LeaseResult, LeaseService, SystemLeaseClock,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
    WorktreeAuthority, start_owned_contained_worker,
};
use base64::Engine;
use dependency_insights::revision;
use serde::Deserialize;
use sha1::Sha1;
use sha2::digest::DynDigest;
use sha2::{Digest, Sha256, Sha512};
use shared_errors::{Error, MicroVmStage, WorkerError};
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputUpdate};
use shared_types::{
    BUILTIN_LOCAL_CHECK_RESULTS, DEPENDENCY_ECOSYSTEMS, DependencyInsight, Ecosystem,
    ListLocalCheckDefinitionsRequest, LocalCheckDefinition, LocalCheckResult, LocalCheckRun,
    LocalCheckRunRefusal, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    LocalRepositoryIdentity, MAX_LOCAL_CHECK_DEFINITIONS, MAX_LOCAL_CHECK_OUTPUT_BYTES,
    PackageSource, PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest,
    ResolutionState, RunLocalChecksOutcome,
};

use crate::flow_execution::FlowProgress;

const STATUS_PASSED: &str = "passed";
const STATUS_FAILED: &str = "failed with exit code";
const STATUS_TEARDOWN_FAILED: &str = "teardown failed with exit code";
const STATUS_TIMED_OUT: &str = "timed out";
const STATUS_UNAVAILABLE: &str = "unavailable: ";
const STATUS_LAUNCH_FAILED: &str = "launch failed: ";
const VERDICT_NOT_RUN: &str = "not run";
const VERDICT_GREEN: &str = "green";
const VERDICT_RED: &str = "red: ";
const REFUSAL_MISSING: &str = "local checks are missing";
const REFUSAL_NOT_OPEN: &str = "the local pull request is not open";
const REFUSAL_VM_UNAVAILABLE: &str = "the check VM is unavailable";
const REFUSAL_GUEST_TASK_UNSUPPORTED: &str = "the guest does not support check tasks";
const REFUSAL_HEAD_MOVED: &str = "the head moved to ";
const RESOLUTION_RESOLVED: &str = "resolved";
const RESOLUTION_UNRESOLVED: &str = "unresolved";
const RESOLUTION_UNSUPPORTED_SOURCE: &str = "unsupported source";
const RESOLUTION_LOCKFILE_MISSING: &str = "lockfile missing";
const RESOLUTION_LOCKFILE_MALFORMED: &str = "lockfile malformed";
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
const GUEST_SHELL_NAME: &str = "sh";
const MAX_PULL_REQUEST_ID_BYTES: usize = git_engine::MAX_LOCAL_PULL_REQUEST_ID_BYTES;
const REVIEW_CHECK_TIMEOUT_SECS: u64 = 300;
const DEPENDENCY_FAILURE_EXIT_CODE: i32 = 1;
const GUEST_COMMAND_NOT_FOUND_EXIT_CODE: i32 = 127;
const GUEST_DEPENDENCY_UNAVAILABLE_EXIT_CODE: i32 = 126;
const LINTER_STARTED_MARKER: &str = "gitvane-local-linter-started";
const CARGO_DEPENDENCY_CHECK: &str = "cargo-dependencies";
const NPM_DEPENDENCY_CHECK: &str = "npm-dependencies";
const CARGO_LINT_CHECK: &str = "cargo-lint";
const NPM_LINT_CHECK: &str = "npm-lint";
const CARGO_LINT_SCRIPT: &str = "cd \"$3\" || exit \"$2\"; CARGO_HOME=\"$1\" cargo metadata --locked --offline --format-version 1 >/dev/null 2>&1 || exit \"$2\"; exec 2>&1; printf '%s\\n' \"$4\"; CARGO_HOME=\"$1\" cargo clippy --locked --offline -- -D warnings";
const NPM_LINT_SCRIPT: &str = "cd \"$2\" || exit \"$1\"; npm ls --offline --all >/dev/null 2>&1 || exit \"$1\"; exec 2>&1; printf '%s\\n' \"$3\"; npm run lint";
const NPM_REGISTRY_LINT_SCRIPT: &str = "cd \"$3\" || exit \"$2\"; npm ci --offline --ignore-scripts --cache \"$1\" >/dev/null 2>&1 || exit \"$2\"; exec 2>&1; printf '%s\\n' \"$4\"; npm run lint";
const DEPENDENCY_COPY_DIRECTORY: &str = ".gitvane-check-deps";
const CARGO_HOME_DIRECTORY: &str = "cargo";
const CARGO_REGISTRY_DIRECTORY: &str = "registry";
const CARGO_GIT_DIRECTORY: &str = "git";
const CARGO_LOCK_FILE: &str = "Cargo.lock";
const CARGO_CACHE_DIRECTORY: &str = "cache";
const CARGO_SOURCE_DIRECTORY: &str = "src";
const CARGO_INDEX_DIRECTORY: &str = "index";
const CARGO_GIT_DATABASE_DIRECTORY: &str = "db";
const CRATES_IO_GIT_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";
const CRATES_IO_SPARSE_SOURCE: &str = "sparse+https://index.crates.io/";
const CRATES_IO_INDEX_PREFIX: &str = "index.crates.io-";
const CRATES_IO_GIT_INDEX_PREFIX: &str = "github.com-";
const CRATES_IO_INDEX_CONFIG: &str = "{\"dl\":\"https://static.crates.io/crates\"}";
const GIT_SOURCE_PREFIX: &str = "git+";
const GIT_USERNAME: &str = "git";
const MIN_INDEX_NAME_LENGTH: usize = 1;
const TWO_INDEX_NAME_LENGTH: usize = 2;
const SHORT_INDEX_NAME_LENGTH: usize = 3;
const INDEX_PREFIX_LENGTH: usize = 2;
const SECOND_INDEX_PREFIX_END: usize = 4;
const NODE_MODULES_DIRECTORY: &str = "node_modules";
const NPM_LOCK_FILE: &str = "package-lock.json";
const NPM_SHRINKWRAP_FILE: &str = "npm-shrinkwrap.json";
const NPM_LOCAL_SOURCE_PREFIX: &str = "file:";
const NPM_REGISTRY_SOURCE_PREFIX: &str = "https://registry.npmjs.org/";
const NPM_CACHE_ENVIRONMENT: &str = "NPM_CONFIG_CACHE";
const NPM_CACHE_DIRECTORY: &str = "npm-cache";
const NPM_CONTENT_DIRECTORY: &str = "_cacache/content-v2";
const NPM_INDEX_DIRECTORY: &str = "_cacache/index-v5";
const NPM_CACHE_KEY_PREFIX: &str = "make-fetch-happen:request-cache:";
const NPM_SHA512_PREFIX: &str = "sha512-";
const NPM_SHA1_PREFIX: &str = "sha1-";
const NPM_SHA512_ALGORITHM: &str = "sha512";
const NPM_SHA1_ALGORITHM: &str = "sha1";
const NPM_INTEGRITY_BYTES: usize = 64;
const NPM_SHA1_INTEGRITY_BYTES: usize = 20;
const NPM_CACHE_INDEX_PREFIX_BYTES: usize = 2;
const NPM_CACHE_INDEX_SECOND_BYTES: usize = 4;
const NPM_CACHE_COPY_CHUNK_BYTES: usize = 8192;
const NPM_LOCK_VERSION_MIN: u64 = 2;
const NPM_LOCK_VERSION_MAX: u64 = 3;
const GUEST_WORKTREE_DIRECTORY: &str = "/worktree";
const CARGO_HOME_ENVIRONMENT: &str = "CARGO_HOME";
const HOME_ENVIRONMENT: &str = "HOME";
const MAX_DEPENDENCY_COPY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DEPENDENCY_COPY_ENTRIES: usize = 200_000;
const MAX_DEPENDENCY_COPY_DEPTH: usize = 64;
const COPIED_FILE_MODE: u32 = 0o600;
const COPIED_EXECUTABLE_MODE: u32 = 0o700;
const EXECUTABLE_BITS: u32 = 0o111;
const GUEST_SCRIPT_OPTION: &str = "-c";
const ECOSYSTEM_UNDETECTED: &str = "ecosystem manifest was not found at the reviewed commit";
const REVIEW_SOURCE_UNAVAILABLE: &str = "reviewed revision could not be inspected";
const CHECK_WORKTREE_UNAVAILABLE: &str = "check worktree is unavailable";
const REVIEW_DOCUMENT_LIMIT: &str = "reviewed dependency documents exceeded their limit";
const REVIEW_DOCUMENT_MISSING: &str = "reviewed dependency document is missing";
const DEPENDENCY_UNAVAILABLE: &str = "dependency resolution is unavailable";
const LINTER_UNAVAILABLE: &str = "linter is unavailable in the contained guest";
const VM_UNAVAILABLE: &str = "contained guest is unavailable";
const CARGO_CACHE_UNAVAILABLE: &str = "Cargo dependency cache is unavailable";
const NODE_MODULES_UNAVAILABLE: &str = "npm dependencies are unavailable";
const NPM_LINT_SCRIPT_MISSING: &str = "reviewed package has no lint script";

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

pub struct ReviewDependencySources {
    cargo_home: Option<PathBuf>,
    npm_cache: Option<PathBuf>,
}

impl ReviewDependencySources {
    pub fn new(cargo_home: Option<PathBuf>) -> Self {
        Self { cargo_home, npm_cache: None }
    }

    pub fn with_npm_cache(mut self, npm_cache: PathBuf) -> Self {
        self.npm_cache = Some(npm_cache);
        self
    }

    fn from_environment() -> Self {
        let cargo_home =
            std::env::var_os(CARGO_HOME_ENVIRONMENT).map(PathBuf::from).or_else(|| {
                std::env::var_os(HOME_ENVIRONMENT).map(|home| PathBuf::from(home).join(".cargo"))
            });
        let npm_cache = std::env::var_os(NPM_CACHE_ENVIRONMENT).map(PathBuf::from).or_else(|| {
            std::env::var_os(HOME_ENVIRONMENT).map(|home| PathBuf::from(home).join(".npm"))
        });
        Self { cargo_home, npm_cache }
    }
}

#[derive(Clone, Copy)]
enum ReviewDependencies {
    None,
    Cargo { registry: bool, git: bool },
    Npm { registry: bool },
    Unknown,
}

struct CopyBudget {
    bytes: u64,
    entries: usize,
}

#[derive(Deserialize)]
struct ReviewCargoLock {
    package: Vec<ReviewCargoPackage>,
}

#[derive(Deserialize)]
struct ReviewCargoPackage {
    name: String,
    version: String,
    source: Option<String>,
}

#[derive(Deserialize)]
struct ReviewNpmLock {
    #[serde(rename = "lockfileVersion")]
    lockfile_version: u64,
    packages: BTreeMap<String, ReviewNpmPackage>,
}

#[derive(Deserialize)]
struct ReviewNpmPackage {
    link: Option<bool>,
    resolved: Option<String>,
    integrity: Option<String>,
}

#[derive(Deserialize)]
struct ReviewNpmManifest {
    scripts: Option<BTreeMap<String, String>>,
}

pub struct BackendGuest {
    backend: Arc<dyn ContainedWorkerBackend>,
}

impl BackendGuest {
    pub fn new(backend: Arc<dyn ContainedWorkerBackend>) -> Self {
        Self { backend }
    }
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
) -> Result<RunLocalChecksOutcome, Error> {
    run_local_check_suite_contained_inner(
        repo_path,
        pr_id,
        head_oid,
        checks,
        guest,
        Some(progress),
        None,
    )
    .await
}

pub async fn run_flow_check_suite_contained_with_gate(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    checks: Result<Vec<ResolvedLocalCheck>, LocalCheckRunRefusal>,
    guest: Option<&dyn LocalCheckGuest>,
    progress: &dyn FlowProgress,
    gate: &dyn LocalCheckMutationGate,
) -> Result<RunLocalChecksOutcome, Error> {
    run_local_check_suite_contained_inner(
        repo_path,
        pr_id,
        head_oid,
        checks,
        guest,
        Some(progress),
        Some(gate),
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
                LocalCheckRunHooks { sources: None, dependencies: None, gate, progress },
            )
            .await?,
        );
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
    run_review_check_suite_contained_with_checkpoint(
        repo_path,
        pr_id,
        head_oid,
        definitions,
        guest,
        &|| Ok(()),
    )
    .await
}

pub async fn run_review_check_suite_contained_with_checkpoint(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RunLocalChecksOutcome, Error> {
    let sources = ReviewDependencySources::from_environment();
    run_review_check_suite_with_sources_and_gate(
        ReviewCheckTarget { repo_path, pr_id, head_oid },
        definitions,
        guest,
        &sources,
        checkpoint,
        None,
    )
    .await
}

pub async fn run_review_check_suite_contained_with_gate(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    gate: &dyn LocalCheckMutationGate,
) -> Result<RunLocalChecksOutcome, Error> {
    let sources = ReviewDependencySources::from_environment();
    run_review_check_suite_with_sources_and_gate(
        ReviewCheckTarget { repo_path, pr_id, head_oid },
        definitions,
        guest,
        &sources,
        checkpoint,
        Some(gate),
    )
    .await
}

pub fn unavailable_review_check_suite(
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
) -> Result<RunLocalChecksOutcome, Error> {
    validate_review_definitions(pr_id, head_oid, &definitions)?;
    let started_at = timestamp()?;
    let mut results = Vec::with_capacity(BUILTIN_LOCAL_CHECK_RESULTS + definitions.len());
    for ecosystem in DEPENDENCY_ECOSYSTEMS {
        let (dependency_name, lint_name, _) = review_check_names(ecosystem);
        results.push(unavailable(dependency_name, REVIEW_SOURCE_UNAVAILABLE));
        results.push(unavailable(lint_name, REVIEW_SOURCE_UNAVAILABLE));
    }
    for definition in definitions {
        results.push(unavailable(&definition.name, REVIEW_SOURCE_UNAVAILABLE));
    }
    Ok(RunLocalChecksOutcome::Started { run: local_check_run(head_oid, started_at, results)? })
}

pub async fn run_review_check_suite_with_sources(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
    sources: &ReviewDependencySources,
) -> Result<RunLocalChecksOutcome, Error> {
    run_review_check_suite_with_sources_and_checkpoint(
        repo_path,
        pr_id,
        head_oid,
        definitions,
        guest,
        sources,
        &|| Ok(()),
    )
    .await
}

pub async fn run_review_check_suite_with_sources_and_checkpoint(
    repo_path: &str,
    pr_id: &str,
    head_oid: &str,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
    sources: &ReviewDependencySources,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RunLocalChecksOutcome, Error> {
    run_review_check_suite_with_sources_and_gate(
        ReviewCheckTarget { repo_path, pr_id, head_oid },
        definitions,
        guest,
        sources,
        checkpoint,
        None,
    )
    .await
}

struct ReviewCheckTarget<'a> {
    repo_path: &'a str,
    pr_id: &'a str,
    head_oid: &'a str,
}

async fn run_review_check_suite_with_sources_and_gate(
    target: ReviewCheckTarget<'_>,
    definitions: Vec<LocalCheckDefinition>,
    guest: Option<&dyn LocalCheckGuest>,
    sources: &ReviewDependencySources,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<RunLocalChecksOutcome, Error> {
    let ReviewCheckTarget { repo_path, pr_id, head_oid } = target;
    validate_review_definitions(pr_id, head_oid, &definitions)?;
    let started_at = timestamp()?;
    let mut results = Vec::with_capacity(BUILTIN_LOCAL_CHECK_RESULTS + definitions.len());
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
                let insights =
                    revision::analyze(&documents, &[ecosystem]).and_then(revision::reject_notices);
                let needs: BTreeMap<String, ReviewDependencies> = manifests
                    .iter()
                    .map(|manifest| {
                        let source = match &insights {
                            Ok(rows) => review_dependencies(ecosystem, manifest, rows, &documents),
                            Err(_) => ReviewDependencies::Unknown,
                        };
                        (manifest.to_string(), source)
                    })
                    .collect::<BTreeMap<_, _>>();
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
                    checkpoint()?;
                    if ecosystem == Ecosystem::Npm {
                        let document = documents.get(manifest).ok_or_else(|| {
                            Error::Validation { reason: REVIEW_DOCUMENT_MISSING.to_owned() }
                        })?;
                        let has_lint_script = serde_json::from_slice::<ReviewNpmManifest>(document)
                            .ok()
                            .and_then(|manifest| manifest.scripts)
                            .is_some_and(|scripts| {
                                scripts.get("lint").is_some_and(|script| !script.trim().is_empty())
                            });
                        if !has_lint_script {
                            let result = unavailable(lint_name, NPM_LINT_SCRIPT_MISSING);
                            append_excerpt(
                                &mut lint.output_excerpt,
                                &format!("{}: {}\n", manifest, status_text(&result.status)),
                            );
                            if matches!(lint.status, LocalCheckStatus::Passed) {
                                lint.status = result.status;
                            }
                            continue;
                        }
                    }
                    let directory = manifest.rsplit_once('/').map_or(".", |(parent, _)| parent);
                    let source = needs.get(manifest).copied().ok_or_else(|| Error::Validation {
                        reason: INVALID_DEFINITIONS.to_owned(),
                    })?;
                    let result = run_review_linter(
                        repo_path,
                        head_oid,
                        ReviewLinterSpec {
                            name: lint_name,
                            script,
                            directory,
                            dependencies: source,
                        },
                        guest,
                        sources,
                        gate,
                    )
                    .await?;
                    append_excerpt(
                        &mut lint.output_excerpt,
                        &format!(
                            "{directory}: {}\n{}\n",
                            status_text(&result.status),
                            result.output_excerpt
                        ),
                    );
                    if !matches!(&lint.status, LocalCheckStatus::TeardownFailed { .. })
                        && (matches!(
                            &result.status,
                            LocalCheckStatus::TeardownFailed { .. }
                                | LocalCheckStatus::Failed { .. }
                        ) || matches!(&lint.status, LocalCheckStatus::Passed)
                            && !matches!(&result.status, LocalCheckStatus::Passed))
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
        checkpoint()?;
        let name = definition.name.clone();
        if !source_available {
            results.push(unavailable(&name, REVIEW_SOURCE_UNAVAILABLE));
            continue;
        }
        let Some(guest) = guest else {
            results.push(unavailable(&name, VM_UNAVAILABLE));
            continue;
        };
        let program = guest.program_path(&definition.program);
        checkpoint()?;
        let Some(program) = program else {
            results.push(unavailable(&name, LINTER_UNAVAILABLE));
            continue;
        };
        if !valid_guest_program(&program) {
            results.push(unavailable(&name, LINTER_UNAVAILABLE));
            continue;
        }
        results.push(
            run_one(
                LocalCheckSource { repo_path, head_oid },
                definition,
                program,
                guest,
                LocalCheckRunHooks { sources: None, dependencies: None, gate, progress: None },
            )
            .await?,
        );
    }
    Ok(RunLocalChecksOutcome::Started { run: local_check_run(head_oid, started_at, results)? })
}

fn validate_review_definitions(
    pr_id: &str,
    head_oid: &str,
    definitions: &[LocalCheckDefinition],
) -> Result<(), Error> {
    if pr_id.is_empty()
        || pr_id.len() > MAX_PULL_REQUEST_ID_BYTES
        || head_oid.len() != COMMIT_OID_BYTES
        || !head_oid.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    validate_definition_set(definitions)
}

fn validate_definition_set(definitions: &[LocalCheckDefinition]) -> Result<(), Error> {
    if definitions.len() > MAX_LOCAL_CHECK_DEFINITIONS {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    let mut names = BTreeSet::new();
    for name in [CARGO_DEPENDENCY_CHECK, NPM_DEPENDENCY_CHECK, CARGO_LINT_CHECK, NPM_LINT_CHECK] {
        names.insert(name.to_owned());
    }
    if names.len() != BUILTIN_LOCAL_CHECK_RESULTS {
        return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
    }
    for definition in definitions {
        store::validate_local_check_definition(definition)?;
        if !names.insert(definition.name.clone()) {
            return Err(Error::Validation { reason: INVALID_DEFINITIONS.to_owned() });
        }
    }
    Ok(())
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
            let mut output = format!(
                "{} dependencies inspected; {unresolved} unresolved; {unavailable} unavailable",
                insights.len()
            );
            for insight in &insights {
                if !matches!(insight.resolution_state, ResolutionState::Resolved) {
                    append_excerpt(
                        &mut output,
                        &format!(
                            "\n{}: {}: {}",
                            insight.identity.manifest_path,
                            insight.identity.name,
                            resolution_state_text(&insight.resolution_state)
                        ),
                    );
                }
            }
            (status, output)
        }
    }
}

fn review_dependencies(
    ecosystem: Ecosystem,
    manifest: &str,
    insights: &[DependencyInsight],
    documents: &BTreeMap<String, Vec<u8>>,
) -> ReviewDependencies {
    let sources = insights
        .iter()
        .filter(|insight| insight.identity.manifest_path == manifest)
        .map(|insight| insight.identity.source)
        .collect::<BTreeSet<_>>();
    if sources
        .iter()
        .any(|source| matches!(source, PackageSource::PrivateRegistry | PackageSource::Unsupported))
    {
        return ReviewDependencies::Unknown;
    }
    match ecosystem {
        Ecosystem::CratesIo => {
            let registry = sources.contains(&PackageSource::Registry);
            let git = sources.contains(&PackageSource::Git);
            ReviewDependencies::Cargo { registry, git }
        }
        Ecosystem::Npm => {
            if !sources.is_empty() {
                ReviewDependencies::Npm {
                    registry: sources.contains(&PackageSource::Registry)
                        || reviewed_npm_registry_package(manifest, documents),
                }
            } else {
                ReviewDependencies::None
            }
        }
    }
}

fn reviewed_npm_registry_package(manifest: &str, documents: &BTreeMap<String, Vec<u8>>) -> bool {
    let mut directory = manifest.rsplit_once('/').map_or("", |(directory, _)| directory);
    loop {
        for file in [NPM_SHRINKWRAP_FILE, NPM_LOCK_FILE] {
            let path =
                if directory.is_empty() { file.to_owned() } else { format!("{directory}/{file}") };
            if let Some(bytes) = documents.get(&path) {
                return serde_json::from_slice::<ReviewNpmLock>(bytes).is_ok_and(|lock| {
                    lock.packages.values().any(|package| {
                        package.resolved.as_deref().is_some_and(|resolved| {
                            resolved.starts_with(NPM_REGISTRY_SOURCE_PREFIX)
                        })
                    })
                });
            }
        }
        let Some((parent, _)) = directory.rsplit_once('/') else {
            if directory.is_empty() {
                return false;
            }
            directory = "";
            continue;
        };
        directory = parent;
    }
}

struct ReviewLinterSpec<'a> {
    name: &'a str,
    script: &'a str,
    directory: &'a str,
    dependencies: ReviewDependencies,
}

async fn run_review_linter(
    repo_path: &str,
    head_oid: &str,
    spec: ReviewLinterSpec<'_>,
    guest: Option<&dyn LocalCheckGuest>,
    sources: &ReviewDependencySources,
    gate: Option<&dyn LocalCheckMutationGate>,
) -> Result<LocalCheckResult, Error> {
    let ReviewLinterSpec { name, script, directory, dependencies } = spec;
    if matches!(dependencies, ReviewDependencies::Unknown) {
        return Ok(unavailable(name, DEPENDENCY_UNAVAILABLE));
    }
    let Some(guest) = guest else {
        return Ok(unavailable(name, VM_UNAVAILABLE));
    };
    let Some(program) = guest.program_path(GUEST_SHELL_NAME) else {
        return Ok(unavailable(name, LINTER_UNAVAILABLE));
    };
    if !valid_guest_program(&program) {
        return Ok(unavailable(name, LINTER_UNAVAILABLE));
    }
    let script = if matches!(dependencies, ReviewDependencies::Npm { registry: true }) {
        NPM_REGISTRY_LINT_SCRIPT
    } else {
        script
    };
    let mut args =
        vec![GUEST_SCRIPT_OPTION.to_owned(), script.to_owned(), GUEST_SHELL_NAME.to_owned()];
    if matches!(dependencies, ReviewDependencies::Cargo { .. }) {
        args.push(format!(
            "{GUEST_WORKTREE_DIRECTORY}/{DEPENDENCY_COPY_DIRECTORY}/{CARGO_HOME_DIRECTORY}"
        ));
    } else if matches!(dependencies, ReviewDependencies::Npm { registry: true }) {
        args.push(format!(
            "{GUEST_WORKTREE_DIRECTORY}/{DEPENDENCY_COPY_DIRECTORY}/{NPM_CACHE_DIRECTORY}"
        ));
    }
    args.push(GUEST_DEPENDENCY_UNAVAILABLE_EXIT_CODE.to_string());
    args.push(directory.to_owned());
    args.push(LINTER_STARTED_MARKER.to_owned());
    let definition = LocalCheckDefinition {
        name: name.to_owned(),
        program: GUEST_SHELL_NAME.to_owned(),
        args,
        timeout_secs: REVIEW_CHECK_TIMEOUT_SECS,
    };
    store::validate_local_check_definition(&definition)?;
    let mut result = run_one(
        LocalCheckSource { repo_path, head_oid },
        definition,
        program,
        guest,
        LocalCheckRunHooks {
            sources: Some(sources),
            dependencies: Some((directory, dependencies)),
            gate,
            progress: None,
        },
    )
    .await?;
    let marker = format!("{LINTER_STARTED_MARKER}\n");
    if let Some(excerpt) = result.output_excerpt.strip_prefix(&marker) {
        result.output_excerpt = excerpt.to_owned();
    } else if result.status
        == (LocalCheckStatus::Failed { exit_code: GUEST_DEPENDENCY_UNAVAILABLE_EXIT_CODE })
    {
        let reason = match dependencies {
            ReviewDependencies::Cargo { .. } => CARGO_CACHE_UNAVAILABLE,
            ReviewDependencies::Npm { .. } => NODE_MODULES_UNAVAILABLE,
            ReviewDependencies::None | ReviewDependencies::Unknown => DEPENDENCY_UNAVAILABLE,
        };
        result.status = LocalCheckStatus::Unavailable { reason: reason.to_owned() };
    } else if result.status
        == (LocalCheckStatus::Failed { exit_code: GUEST_COMMAND_NOT_FOUND_EXIT_CODE })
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

struct LocalCheckSource<'a> {
    repo_path: &'a str,
    head_oid: &'a str,
}

struct LocalCheckRunHooks<'a> {
    sources: Option<&'a ReviewDependencySources>,
    dependencies: Option<(&'a str, ReviewDependencies)>,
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
    let LocalCheckRunHooks { sources, dependencies, gate, progress } = hooks;
    let creation = match gate {
        Some(gate) => gate.create(repo_path, head_oid).await,
        None => git_engine::create_local_check_worktree(repo_path, head_oid),
    };
    let worktree = match creation {
        Ok(worktree) => worktree,
        Err(_) => return Ok(unavailable(&definition.name, CHECK_WORKTREE_UNAVAILABLE)),
    };
    if let (Some(sources), Some((directory, dependencies))) = (sources, dependencies)
        && let Err(reason) =
            prepare_review_dependencies(worktree.path(), sources, directory, dependencies)
    {
        return finish_local_check(
            &definition.name,
            Ok(unavailable(&definition.name, &reason)),
            remove_local_check(gate, worktree).await,
        );
    }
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
    let (result, safe_to_remove) =
        execute_in_worktree(&definition, program, guest, &worktree, identity, progress).await;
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

fn prepare_review_dependencies(
    worktree: &Path,
    sources: &ReviewDependencySources,
    directory: &str,
    dependencies: ReviewDependencies,
) -> Result<(), String> {
    let mut budget = CopyBudget { bytes: 0, entries: 0 };
    match dependencies {
        ReviewDependencies::Cargo { registry, git } => {
            let destination = worktree.join(DEPENDENCY_COPY_DIRECTORY);
            fs::create_dir(&destination).map_err(|_| CARGO_CACHE_UNAVAILABLE.to_owned())?;
            let cargo = destination.join(CARGO_HOME_DIRECTORY);
            fs::create_dir(&cargo).map_err(|_| CARGO_CACHE_UNAVAILABLE.to_owned())?;
            if registry || git {
                let home = sources.cargo_home.as_ref().ok_or(CARGO_CACHE_UNAVAILABLE.to_owned())?;
                stage_review_cargo_dependencies(worktree, directory, home, &cargo, &mut budget)
                    .map_err(|_| CARGO_CACHE_UNAVAILABLE.to_owned())?;
            }
        }
        ReviewDependencies::Npm { registry } => {
            let mut reason = NODE_MODULES_UNAVAILABLE.to_owned();
            stage_review_npm_dependencies(
                worktree,
                directory,
                sources,
                registry,
                &mut budget,
                &mut reason,
            )
            .map_err(|_| reason)?;
        }
        ReviewDependencies::None => {}
        ReviewDependencies::Unknown => return Err(DEPENDENCY_UNAVAILABLE.to_owned()),
    }
    Ok(())
}

fn stage_review_cargo_dependencies(
    worktree: &Path,
    directory: &str,
    home: &Path,
    destination: &Path,
    budget: &mut CopyBudget,
) -> Result<(), ()> {
    let lock = review_cargo_lock(worktree, directory)?;
    let mut staged_git = BTreeSet::new();
    for package in lock.package {
        let Some(source) = package.source.as_deref() else {
            continue;
        };
        if source == CRATES_IO_GIT_SOURCE || source == CRATES_IO_SPARSE_SOURCE {
            stage_registry_package(home, destination, &package, budget)?;
        } else if let Some(git_source) = source.strip_prefix(GIT_SOURCE_PREFIX) {
            let (source_url, revision) = git_source.rsplit_once('#').ok_or(())?;
            let url = source_url.split_once('?').map_or(source_url, |(base, _)| base);
            let parsed = url::Url::parse(url).map_err(|_| ())?;
            if parsed.password().is_some()
                || !matches!(parsed.username(), "" | GIT_USERNAME)
                || !matches!(parsed.scheme(), "https" | "ssh" | "git")
            {
                return Err(());
            }
            if !staged_git.insert((url.to_owned(), revision.to_owned())) {
                continue;
            }
            let target = destination.join(CARGO_GIT_DIRECTORY).join(CARGO_GIT_DATABASE_DIRECTORY);
            let (entries, bytes) = git_engine::stage_local_check_git_revision(
                &home.join(CARGO_GIT_DIRECTORY).join(CARGO_GIT_DATABASE_DIRECTORY),
                &target,
                url,
                revision,
                MAX_DEPENDENCY_COPY_ENTRIES.saturating_sub(budget.entries),
                MAX_DEPENDENCY_COPY_BYTES.saturating_sub(budget.bytes),
            )
            .map_err(|_| ())?;
            budget.entries = budget.entries.checked_add(entries).ok_or(())?;
            budget.bytes = budget.bytes.checked_add(bytes).ok_or(())?;
        } else {
            return Err(());
        }
    }
    Ok(())
}

fn stage_review_npm_dependencies(
    worktree: &Path,
    directory: &str,
    sources: &ReviewDependencySources,
    registry: bool,
    budget: &mut CopyBudget,
    reason: &mut String,
) -> Result<(), ()> {
    if registry {
        let destination = worktree.join(DEPENDENCY_COPY_DIRECTORY);
        fs::create_dir(&destination).map_err(|_| ())?;
        fs::create_dir(destination.join(NPM_CACHE_DIRECTORY)).map_err(|_| ())?;
    }
    let relative = Path::new(directory);
    if relative.is_absolute()
        || !relative
            .components()
            .all(|component| matches!(component, Component::CurDir | Component::Normal(_)))
    {
        return Err(());
    }
    let mut lock_root = worktree.join(directory);
    let lock_path = loop {
        let shrinkwrap = lock_root.join(NPM_SHRINKWRAP_FILE);
        let package_lock = lock_root.join(NPM_LOCK_FILE);
        if shrinkwrap.exists() {
            break shrinkwrap;
        }
        if package_lock.exists() {
            break package_lock;
        }
        if lock_root == worktree {
            return Err(());
        }
        lock_root = lock_root.parent().ok_or(())?.to_path_buf();
    };
    let metadata = fs::symlink_metadata(&lock_path).map_err(|_| ())?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() > revision::MAX_REVISION_BYTES as u64
    {
        return Err(());
    }
    let lock: ReviewNpmLock =
        serde_json::from_slice(&fs::read(lock_path).map_err(|_| ())?).map_err(|_| ())?;
    if !(NPM_LOCK_VERSION_MIN..=NPM_LOCK_VERSION_MAX).contains(&lock.lockfile_version) {
        return Err(());
    }
    let reviewed_root = worktree.canonicalize().map_err(|_| ())?;
    let lock_root = lock_root.canonicalize().map_err(|_| ())?;
    if !lock_root.starts_with(&reviewed_root) {
        return Err(());
    }
    let mut staged = 0usize;
    for (name, package) in lock.packages {
        if name.is_empty() {
            continue;
        }
        let target = Path::new(&name);
        if target.is_absolute()
            || !target.components().all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(());
        }
        if !target.components().any(|component| component.as_os_str() == NODE_MODULES_DIRECTORY) {
            continue;
        }
        let Some(resolved) = package.resolved else {
            *reason = format!("npm package {name} has no lockfile resolution");
            return Err(());
        };
        let linked = package.link == Some(true);
        if resolved.starts_with(NPM_REGISTRY_SOURCE_PREFIX) && !linked {
            let Some(integrity) = package.integrity else {
                *reason = format!("npm package {name} has no lockfile integrity");
                return Err(());
            };
            let Some(cache) = sources.npm_cache.as_deref() else {
                *reason = format!("npm package {name} is missing from the local cache");
                return Err(());
            };
            if stage_npm_registry_package(cache, worktree, &resolved, &integrity, budget).is_err() {
                *reason = format!("npm package {name} has no verified local cache tarball");
                return Err(());
            }
            staged = staged.checked_add(1).ok_or(())?;
            continue;
        }
        let source = match package.link {
            Some(true) => resolved.as_str(),
            Some(false) | None => {
                let Some(source) = resolved.strip_prefix(NPM_LOCAL_SOURCE_PREFIX) else {
                    *reason = format!("npm package {name} has an unavailable source");
                    return Err(());
                };
                source
            }
        };
        let source = Path::new(source);
        if source.is_absolute() {
            return Err(());
        }
        let source = lock_root.join(source).canonicalize().map_err(|_| ())?;
        let relative = source.strip_prefix(&reviewed_root).map_err(|_| ())?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|component| component.as_os_str() == NODE_MODULES_DIRECTORY)
        {
            return Err(());
        }
        if registry {
            staged = staged.checked_add(1).ok_or(())?;
            continue;
        }
        let destination = prepare_npm_destination(&lock_root, target)?;
        if linked {
            validate_dependency_directory(&source, budget)?;
            let link = relative_dependency_link(&reviewed_root, &source, &destination)?;
            symlink(link, &destination).map_err(|_| ())?;
        } else {
            copy_dependency_directory(&source, &destination, budget)?;
        }
        staged = staged.checked_add(1).ok_or(())?;
    }
    if staged == 0 { Err(()) } else { Ok(()) }
}

fn stage_npm_registry_package(
    cache: &Path,
    worktree: &Path,
    resolved: &str,
    integrity: &str,
    budget: &mut CopyBudget,
) -> Result<(), ()> {
    let integrity = integrity
        .split_ascii_whitespace()
        .find(|entry| entry.starts_with(NPM_SHA512_PREFIX))
        .or_else(|| {
            integrity.split_ascii_whitespace().find(|entry| entry.starts_with(NPM_SHA1_PREFIX))
        })
        .ok_or(())?;
    let (algorithm, encoded, expected_bytes) =
        if let Some(encoded) = integrity.strip_prefix(NPM_SHA512_PREFIX) {
            (NPM_SHA512_ALGORITHM, encoded, NPM_INTEGRITY_BYTES)
        } else if let Some(encoded) = integrity.strip_prefix(NPM_SHA1_PREFIX) {
            (NPM_SHA1_ALGORITHM, encoded, NPM_SHA1_INTEGRITY_BYTES)
        } else {
            return Err(());
        };
    let digest = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| ())?;
    if digest.len() != expected_bytes {
        return Err(());
    }
    let digest_hex = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let relative = Path::new(NPM_CONTENT_DIRECTORY)
        .join(algorithm)
        .join(&digest_hex[..NPM_CACHE_INDEX_PREFIX_BYTES])
        .join(&digest_hex[NPM_CACHE_INDEX_PREFIX_BYTES..NPM_CACHE_INDEX_SECOND_BYTES])
        .join(&digest_hex[NPM_CACHE_INDEX_SECOND_BYTES..]);
    let staged_cache = worktree.join(DEPENDENCY_COPY_DIRECTORY).join(NPM_CACHE_DIRECTORY);
    let destination = staged_cache.join(&relative);
    if !destination.exists() {
        fs::create_dir_all(destination.parent().ok_or(())?).map_err(|_| ())?;
        copy_dependency_file(&cache.join(&relative), &destination, budget)?;
    }
    let mut file = File::open(&destination).map_err(|_| ())?;
    let mut hasher: Box<dyn DynDigest> = if algorithm == NPM_SHA512_ALGORITHM {
        Box::new(Sha512::new())
    } else {
        Box::new(Sha1::new())
    };
    let mut buffer = [0_u8; NPM_CACHE_COPY_CHUNK_BYTES];
    loop {
        let read = file.read(&mut buffer).map_err(|_| ())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let observed = hasher.finalize();
    if observed.as_ref() != digest.as_slice() {
        return Err(());
    }
    let key = format!("{NPM_CACHE_KEY_PREFIX}{resolved}");
    let key_hash =
        Sha256::digest(key.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let index_path = staged_cache
        .join(NPM_INDEX_DIRECTORY)
        .join(&key_hash[..NPM_CACHE_INDEX_PREFIX_BYTES])
        .join(&key_hash[NPM_CACHE_INDEX_PREFIX_BYTES..NPM_CACHE_INDEX_SECOND_BYTES])
        .join(&key_hash[NPM_CACHE_INDEX_SECOND_BYTES..]);
    fs::create_dir_all(index_path.parent().ok_or(())?).map_err(|_| ())?;
    let size = fs::metadata(&destination).map_err(|_| ())?.len();
    let time =
        u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ())?.as_millis())
            .map_err(|_| ())?;
    let entry = serde_json::json!({
        "key": key,
        "integrity": integrity,
        "time": time,
        "size": size,
        "metadata": {
            "time": time,
            "url": resolved,
            "reqHeaders": {},
            "options": {"compress": true},
            "resHeaders": {"content-type": "application/octet-stream"}
        }
    });
    let entry = serde_json::to_string(&entry).map_err(|_| ())?;
    let checksum =
        Sha1::digest(entry.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    fs::write(index_path, format!("{checksum}\t{entry}\n")).map_err(|_| ())
}

fn relative_dependency_link(root: &Path, source: &Path, destination: &Path) -> Result<PathBuf, ()> {
    let parent = destination.parent().ok_or(())?.strip_prefix(root).map_err(|_| ())?;
    let source = source.strip_prefix(root).map_err(|_| ())?;
    let parents = parent.components().collect::<Vec<_>>();
    let sources = source.components().collect::<Vec<_>>();
    let common = parents.iter().zip(&sources).take_while(|(left, right)| left == right).count();
    let mut link = PathBuf::new();
    for _ in common..parents.len() {
        link.push("..");
    }
    for component in &sources[common..] {
        link.push(component.as_os_str());
    }
    if link.as_os_str().is_empty() { Err(()) } else { Ok(link) }
}

fn validate_dependency_directory(source: &Path, budget: &mut CopyBudget) -> Result<(), ()> {
    let metadata = fs::symlink_metadata(source).map_err(|_| ())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || !source.is_absolute() {
        return Err(());
    }
    let root = source.canonicalize().map_err(|_| ())?;
    validate_dependency_entry(&root, Path::new(""), budget, &mut BTreeSet::new(), 0)
}

fn validate_dependency_entry(
    root: &Path,
    relative: &Path,
    budget: &mut CopyBudget,
    ancestors: &mut BTreeSet<PathBuf>,
    depth: usize,
) -> Result<(), ()> {
    budget.entries = budget.entries.checked_add(1).ok_or(())?;
    if budget.entries > MAX_DEPENDENCY_COPY_ENTRIES || depth > MAX_DEPENDENCY_COPY_DEPTH {
        return Err(());
    }
    let source = root.join(relative).canonicalize().map_err(|_| ())?;
    if !source.starts_with(root) {
        return Err(());
    }
    let metadata = fs::metadata(&source).map_err(|_| ())?;
    if metadata.is_dir() {
        if !ancestors.insert(source.clone()) {
            return Err(());
        }
        for entry in fs::read_dir(&source).map_err(|_| ())? {
            let entry = entry.map_err(|_| ())?;
            validate_dependency_entry(
                root,
                &relative.join(entry.file_name()),
                budget,
                ancestors,
                depth + 1,
            )?;
        }
        ancestors.remove(&source);
    } else if metadata.is_file() {
        budget.bytes = budget.bytes.checked_add(metadata.len()).ok_or(())?;
        if budget.bytes > MAX_DEPENDENCY_COPY_BYTES {
            return Err(());
        }
    } else {
        return Err(());
    }
    Ok(())
}

fn prepare_npm_destination(root: &Path, target: &Path) -> Result<PathBuf, ()> {
    let mut parent = root.to_path_buf();
    for component in target.parent().ok_or(())?.components() {
        let Component::Normal(name) = component else {
            return Err(());
        };
        parent.push(name);
        match fs::symlink_metadata(&parent) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&parent).map_err(|_| ())?;
            }
            _ => return Err(()),
        }
    }
    let destination = root.join(target);
    match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(destination),
        _ => Err(()),
    }
}

fn review_cargo_lock(worktree: &Path, directory: &str) -> Result<ReviewCargoLock, ()> {
    let relative = Path::new(directory);
    if relative.is_absolute()
        || !relative
            .components()
            .all(|component| matches!(component, Component::CurDir | Component::Normal(_)))
    {
        return Err(());
    }
    let mut path = worktree.join(relative);
    loop {
        let lock = path.join(CARGO_LOCK_FILE);
        match fs::symlink_metadata(&lock) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                if metadata.len() > revision::MAX_REVISION_BYTES as u64 {
                    return Err(());
                }
                let text = fs::read_to_string(lock).map_err(|_| ())?;
                return toml::from_str(&text).map_err(|_| ());
            }
            Ok(_) => return Err(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(()),
        }
        if path == worktree {
            return Err(());
        }
        path = path.parent().ok_or(())?.to_path_buf();
    }
}

fn stage_registry_package(
    home: &Path,
    destination: &Path,
    package: &ReviewCargoPackage,
    budget: &mut CopyBudget,
) -> Result<(), ()> {
    if !valid_cache_component(&package.name) || !valid_cache_component(&package.version) {
        return Err(());
    }
    let artifact = format!("{}-{}", package.name, package.version);
    let index_entry = registry_index_entry(&package.name)?;
    let registry = home.join(CARGO_REGISTRY_DIRECTORY);
    let cache = registry.join(CARGO_CACHE_DIRECTORY);
    let mut staged = false;
    for entry in fs::read_dir(&cache).map_err(|_| ())? {
        let entry = entry.map_err(|_| ())?;
        let id = entry.file_name();
        let id_text = id.to_str().ok_or(())?;
        if !id_text.starts_with(CRATES_IO_INDEX_PREFIX)
            && !id_text.starts_with(CRATES_IO_GIT_INDEX_PREFIX)
        {
            continue;
        }
        let source_cache = cache.join(&id).join(format!("{artifact}.crate"));
        let source_tree = registry.join(CARGO_SOURCE_DIRECTORY).join(&id).join(&artifact);
        let source_index =
            registry.join(CARGO_INDEX_DIRECTORY).join(&id).join(".cache").join(&index_entry);
        if !source_index.is_file() || !source_cache.is_file() && !source_tree.is_dir() {
            continue;
        }
        let target_registry = destination.join(CARGO_REGISTRY_DIRECTORY);
        let target_index = target_registry.join(CARGO_INDEX_DIRECTORY).join(&id);
        fs::create_dir_all(target_index.join(".cache").join(index_entry.parent().ok_or(())?))
            .map_err(|_| ())?;
        fs::write(target_index.join("config.json"), CRATES_IO_INDEX_CONFIG).map_err(|_| ())?;
        copy_dependency_file(
            &source_index,
            &target_index.join(".cache").join(&index_entry),
            budget,
        )?;
        if source_cache.is_file() {
            let target_cache = target_registry.join(CARGO_CACHE_DIRECTORY).join(&id);
            fs::create_dir_all(&target_cache).map_err(|_| ())?;
            copy_dependency_file(
                &source_cache,
                &target_cache.join(format!("{artifact}.crate")),
                budget,
            )?;
        }
        if source_tree.is_dir() {
            let target_tree = target_registry.join(CARGO_SOURCE_DIRECTORY).join(&id);
            fs::create_dir_all(&target_tree).map_err(|_| ())?;
            copy_dependency_directory(&source_tree, &target_tree.join(&artifact), budget)?;
        }
        staged = true;
    }
    staged.then_some(()).ok_or(())
}

fn registry_index_entry(name: &str) -> Result<PathBuf, ()> {
    let bytes = name.as_bytes();
    match bytes.len() {
        MIN_INDEX_NAME_LENGTH => Ok(PathBuf::from(MIN_INDEX_NAME_LENGTH.to_string()).join(name)),
        TWO_INDEX_NAME_LENGTH => Ok(PathBuf::from(TWO_INDEX_NAME_LENGTH.to_string()).join(name)),
        SHORT_INDEX_NAME_LENGTH => Ok(PathBuf::from(SHORT_INDEX_NAME_LENGTH.to_string())
            .join(&name[..MIN_INDEX_NAME_LENGTH])
            .join(name)),
        _ if bytes.len() > SHORT_INDEX_NAME_LENGTH => {
            Ok(PathBuf::from(&name[..INDEX_PREFIX_LENGTH])
                .join(&name[INDEX_PREFIX_LENGTH..SECOND_INDEX_PREFIX_END])
                .join(name))
        }
        _ => Err(()),
    }
}

fn valid_cache_component(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('.')
        && !value.ends_with('.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
}

fn copy_dependency_file(
    source: &Path,
    destination: &Path,
    budget: &mut CopyBudget,
) -> Result<(), ()> {
    let root = source.parent().ok_or(())?.canonicalize().map_err(|_| ())?;
    let relative = Path::new(source.file_name().ok_or(())?);
    copy_dependency_entry(&root, relative, destination, budget, &mut BTreeSet::new(), 0)
}

fn copy_dependency_directory(
    source: &Path,
    destination: &Path,
    budget: &mut CopyBudget,
) -> Result<(), ()> {
    let metadata = fs::symlink_metadata(source).map_err(|_| ())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || !source.is_absolute() {
        return Err(());
    }
    let root = source.canonicalize().map_err(|_| ())?;
    let mut ancestors = BTreeSet::new();
    copy_dependency_entry(&root, Path::new(""), destination, budget, &mut ancestors, 0)
}

fn copy_dependency_entry(
    root: &Path,
    relative: &Path,
    destination: &Path,
    budget: &mut CopyBudget,
    ancestors: &mut BTreeSet<PathBuf>,
    depth: usize,
) -> Result<(), ()> {
    budget.entries = budget.entries.checked_add(1).ok_or(())?;
    if budget.entries > MAX_DEPENDENCY_COPY_ENTRIES || depth > MAX_DEPENDENCY_COPY_DEPTH {
        return Err(());
    }
    let source = root.join(relative).canonicalize().map_err(|_| ())?;
    if !source.starts_with(root) {
        return Err(());
    }
    let metadata = fs::metadata(&source).map_err(|_| ())?;
    if metadata.is_dir() {
        if !ancestors.insert(source.clone()) {
            return Err(());
        }
        fs::create_dir(destination).map_err(|_| ())?;
        for entry in fs::read_dir(&source).map_err(|_| ())? {
            let entry = entry.map_err(|_| ())?;
            copy_dependency_entry(
                root,
                &relative.join(entry.file_name()),
                &destination.join(entry.file_name()),
                budget,
                ancestors,
                depth + 1,
            )?;
        }
        ancestors.remove(&source);
    } else if metadata.is_file() {
        let remaining = MAX_DEPENDENCY_COPY_BYTES.checked_sub(budget.bytes).ok_or(())?;
        if metadata.len() > remaining {
            return Err(());
        }
        let input = File::open(source).map_err(|_| ())?;
        let mut output = File::create(destination).map_err(|_| ())?;
        let copied = std::io::copy(&mut input.take(remaining + 1), &mut output).map_err(|_| ())?;
        output.flush().map_err(|_| ())?;
        if copied != metadata.len() {
            return Err(());
        }
        let mode = if metadata.mode() & EXECUTABLE_BITS == 0 {
            COPIED_FILE_MODE
        } else {
            COPIED_EXECUTABLE_MODE
        };
        output.set_permissions(fs::Permissions::from_mode(mode)).map_err(|_| ())?;
        budget.bytes = budget.bytes.checked_add(copied).ok_or(())?;
    } else {
        return Err(());
    }
    Ok(())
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
    progress: Option<&dyn FlowProgress>,
) -> (Result<LocalCheckResult, Error>, bool) {
    let prepared = (|| -> Result<_, Error> {
        let service = Arc::new(
            LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock)).map_err(worker_error)?,
        );
        let authority = Arc::new(CheckAuthority {
            path: worktree.path().canonicalize().map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                    Error::RepositoryPathUnavailable { path: worktree.path().to_path_buf() }
                }
                _ => Error::Repo {
                    operation: TASK,
                    path: Some(worktree.path().to_path_buf()),
                    detail: error.to_string(),
                },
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
                || !identity.matches(worktree.path())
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

pub(crate) fn status_text(status: &LocalCheckStatus) -> String {
    match status {
        LocalCheckStatus::Passed => STATUS_PASSED.to_owned(),
        LocalCheckStatus::Failed { exit_code } => format!("{STATUS_FAILED} {exit_code}"),
        LocalCheckStatus::TeardownFailed { exit_code, .. } => {
            format!("{STATUS_TEARDOWN_FAILED} {exit_code}")
        }
        LocalCheckStatus::TimedOut => STATUS_TIMED_OUT.to_owned(),
        LocalCheckStatus::Unavailable { reason } => format!("{STATUS_UNAVAILABLE}{reason}"),
        LocalCheckStatus::LaunchFailed { reason } => format!("{STATUS_LAUNCH_FAILED}{reason}"),
    }
}

pub(crate) fn verdict_text(verdict: &LocalCheckVerdict) -> String {
    match verdict {
        LocalCheckVerdict::NotRun => VERDICT_NOT_RUN.to_owned(),
        LocalCheckVerdict::Green => VERDICT_GREEN.to_owned(),
        LocalCheckVerdict::Red { failed } => format!("{VERDICT_RED}{}", failed.join(", ")),
    }
}

pub(crate) fn refusal_text(refusal: &LocalCheckRunRefusal) -> String {
    match refusal {
        LocalCheckRunRefusal::Missing => REFUSAL_MISSING.to_owned(),
        LocalCheckRunRefusal::NotOpen => REFUSAL_NOT_OPEN.to_owned(),
        LocalCheckRunRefusal::VmUnavailable => REFUSAL_VM_UNAVAILABLE.to_owned(),
        LocalCheckRunRefusal::GuestTaskUnsupported => REFUSAL_GUEST_TASK_UNSUPPORTED.to_owned(),
        LocalCheckRunRefusal::HeadMoved { observed_head_oid } => {
            format!("{REFUSAL_HEAD_MOVED}{}", observed_head_oid.as_str())
        }
    }
}

fn resolution_state_text(state: &ResolutionState) -> &'static str {
    match state {
        ResolutionState::Resolved => RESOLUTION_RESOLVED,
        ResolutionState::Unresolved => RESOLUTION_UNRESOLVED,
        ResolutionState::UnsupportedSource => RESOLUTION_UNSUPPORTED_SOURCE,
        ResolutionState::LockfileMissing => RESOLUTION_LOCKFILE_MISSING,
        ResolutionState::LockfileMalformed => RESOLUTION_LOCKFILE_MALFORMED,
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
