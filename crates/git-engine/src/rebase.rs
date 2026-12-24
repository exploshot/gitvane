use crate::checkout_filters::require_unfiltered_checkout;
use crate::ref_transaction::transaction;
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::sync::{Mutex, OnceLock};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

use git2::{Commit, Oid, Repository, Sort};
#[cfg(unix)]
use rustix::{fs::Access, io::Errno};
use shared_errors::{Error, RebaseCause};
use shared_types::{
    RebaseAction, RebaseAvailability, RebaseExecution, RebasePause, RebasePlan, RebaseRecovery,
    RebaseRecoveryEntry, RebaseRecoveryListing, RebaseRecoveryPhase, RebaseRecoveryUnavailable,
    RebaseRecoveryUnavailableReason, RebaseStep,
};

use crate::{
    StructuralPolicy,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    git_environment::{GitEnvironmentPolicy, select_repository_location},
    native_rebase::native_rebase_state,
    repository::open_repository,
    sequence_state::repository_operation_in_progress,
    structural_replay,
    validation::validated_oid,
};

const DETACHED_HEAD_REF: &str = "HEAD";
const REBASE_BUILD_STEP: &str = "build_plan";
const REBASE_AVAILABILITY_STEP: &str = "availability";
const REBASE_PARSE_STEP: &str = "parse_plan";
const REBASE_EXECUTE_STEP: &str = "execute_plan";
const REBASE_CHERRY_PICK_STEP: &str = "cherry_pick";
const REBASE_AMEND_STEP: &str = "amend";
const SEQUENCER_DIRECTORY_PREFIX: &str = "ngg-rebase-sequencer-";
const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const SEQUENCER_GIT_DIRECTORY: &str = ".git";
const PRIVATE_SEQUENCER_MARKER_FILE: &str = ".git/.ngg-rebase-sequencer";
const SEQUENCER_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";
const SQUASH_MESSAGE_SEPARATOR: &str = "\n\n";
const DETACHED_HEAD_DETAIL: &str = "rebasing detached HEAD is unsupported";
const SOURCE_CHANGED_DETAIL: &str = "the source branch or tip changed during rebase";
const DIRTY_SOURCE_DETAIL: &str = "the source index or worktree has local changes";
const OVERWRITE_DETAIL: &str = "untracked working tree files would be overwritten";
const SESSION_VERSION: u32 = 2;
const LEGACY_SESSION_VERSION: u32 = 1;
const RECOVERY_DIRECTORY: &str = "ngg-rebase-recoveries";
const SEQUENCER_ROOT_DIRECTORY: &str = "ngg-rebase-sequencers";
const EARLIER_LOCATION_DETAIL: &str = "earlier temporary session or different repository location requires explicit migration; retained files and journal were not modified";
const RECOVERY_JOURNAL_VERSION: u32 = 3;
const MAX_RECOVERY_SESSIONS: usize = 64;
const MAX_RECOVERY_RECORD_BYTES: u64 = 16 * 1024;
const MAX_SESSION_BYTES: u64 = 4 * 1024 * 1024;
const SESSION_PROGRESS_RESERVE_BYTES: u64 = 256;
const SESSION_SIZE_DETAIL: &str = "rebase session exceeds its recovery storage budget";
const SESSION_OPERATION_LOCK: &str = "ngg-rebase-operation.lock";
const OPEN_SEQUENCER_OPERATION: &str = "open_sequencer";
const ABORTED_DETAIL: &str =
    "rebase was aborted; sequencer edits are retained and the source branch was not moved";
const PUBLISHING_DETAIL: &str = "publication may have started; inspect recovery references before continuing; abort restores the source unless its branch already moved";
const RECOVERY_LIMIT_DETAIL: &str = "retained rebase recovery limit reached";
const INVALID_RECOVERY_DETAIL: &str = "invalid or unregistered rebase recovery journal entry";
const PAUSED_RECOVERY_DETAIL: &str =
    "retained rebase can be continued after resolving conflicts or completing edits";
const JOURNAL_TEMP_PREFIX: &str = ".pending-";
const MAX_PENDING_RECOVERY_ENTRIES: usize = MAX_RECOVERY_SESSIONS;
const RECOVERY_SCAN_LIMIT: usize = MAX_RECOVERY_SESSIONS + MAX_PENDING_RECOVERY_ENTRIES;
const REGISTRATION_EXTENSION: &str = "json";
const COMPLETED_REGISTRATION_EXTENSION: &str = "completed";
const COMPLETED_SESSION_DETAIL: &str =
    "rebase session completed; retained sequencer cleanup is pending";
const INTERRUPTED_PICK_DETAIL: &str =
    "interrupted cherry-pick requires inspection of retained sequencer";
const SOURCE_INDEX_LOCK: &str = "index.lock";
const SOURCE_INDEX_LOCK_DETAIL: &str = "the source index is locked";
const RETAINED_SEQUENCER_HINT: &str = "retained sequencer";
const SESSION_VERSION_DETAIL: &str = "unsupported rebase session version";
const SESSION_MISMATCH_DETAIL: &str = "rebase pause does not match its session";
const SESSION_REPOSITORY_DETAIL: &str = "rebase session belongs to another repository";
const REBASE_CAS_STEP: &str = "compare_and_swap";
const REBASE_CHECKOUT_STEP: &str = "checkout";
const REBASE_REFLOG: &str = "rebase (finish): apply sequencer result";
const LEGACY_REBASE_REFLOG: &str = "rebase: apply sequencer result [NGG-50]";
const REBASE_RECOVERY_REFLOG: &str = "rebase (start): record recovery reference";
const PULL_FAST_FORWARD_REFLOG: &str = "pull: Fast-forward";
const INVALID_REFLOG_MESSAGE_DETAIL: &str = "rebase reflog message contains a NUL byte";
pub(crate) const RECOVERY_REF_PREFIX: &str = "refs/ngg/rebase";
const RECOVERY_OLD_SUFFIX: &str = "original";
const RECOVERY_NEW_SUFFIX: &str = "result";
const RECOVERY_REF_SUFFIXES: [&str; 2] = [RECOVERY_OLD_SUFFIX, RECOVERY_NEW_SUFFIX];
const SQUASH_POSITION_DETAIL: &str = "squash and fixup steps require a preceding applied commit";
const REWORD_MESSAGE_DETAIL: &str = "reword steps require a non-empty replacement message";
const UNEXPECTED_MESSAGE_DETAIL: &str = "only reword steps may include a replacement message";
const COMMIT_MESSAGE_DETAIL: &str = "a commit message must be valid UTF-8";
const CONFLICT_PATH_DETAIL: &str = "cherry-pick conflict did not identify a path";
const NON_UTF8_PATH_DETAIL: &str = "the repository git directory must be valid UTF-8";
const APPLIED_STEP_COUNT_DETAIL: &str = "the applied rebase step count exceeds the supported range";
const DURABLE_OBJECT_DETAIL: &str = "the durable object database returned an unexpected object id";
const INVALID_SEQUENCER_DIRECTORY_DETAIL: &str = "the retained sequencer directory is invalid";
#[cfg(unix)]
const SEQUENCER_RANDOM_BYTES: usize = 16;
#[cfg(unix)]
const SEQUENCER_TOKEN_FILE: &str = ".ngg-creation-token";
#[cfg(unix)]
const SEQUENCER_TOKEN_BYTES: usize = SEQUENCER_RANDOM_BYTES * 2;
#[cfg(unix)]
const SEQUENCER_STAGING_PREFIX: &str = ".pending-";
#[cfg(unix)]
const SEQUENCER_CREATE_ATTEMPTS: usize = 16;
#[cfg(unix)]
const SEQUENCER_DIRECTORY_MODE: rustix::fs::Mode = rustix::fs::Mode::RWXU;
#[cfg(unix)]
const SEQUENCER_CREATE_EXHAUSTED_DETAIL: &str = "could not reserve a unique sequencer directory";
#[cfg(unix)]
const SEQUENCER_IDENTITY_REGISTRY_DETAIL: &str =
    "the retained sequencer identity registry is unavailable";
#[cfg(unix)]
static SEQUENCER_IDENTITIES: OnceLock<Mutex<HashMap<PathBuf, (fs::File, String)>>> =
    OnceLock::new();

#[cfg(unix)]
fn sequencer_identities() -> &'static Mutex<HashMap<PathBuf, (fs::File, String)>> {
    SEQUENCER_IDENTITIES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(unix)]
fn register_sequencer_identity(
    path: &Path,
    directory: fs::File,
    token: String,
) -> Result<(), Error> {
    let mut identities = sequencer_identities()
        .lock()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
    identities.insert(path.to_path_buf(), (directory, token));
    Ok(())
}

#[cfg(unix)]
pub fn verify_retained_rebase_sequencer_identity(
    source_git_directory: &Path,
    path: &Path,
    directory: &fs::File,
) -> Result<bool, Error> {
    let source =
        crate::repository::open_repository_directory(source_git_directory, REBASE_EXECUTE_STEP)?;
    let registration = read_recovery_registration(
        &source,
        &recovery_directory(&source)?.join(registration_name(path)?),
    )?;
    let identity = sequencer_identity(directory)?;
    let identity_matches = registration.sequencer_identity == identity;
    if !identity_matches {
        return Ok(false);
    }
    let disk_token = read_sequencer_token(directory)?;
    let token_matches = disk_token == registration.sequencer_token;
    if !token_matches {
        return Err(invalid_recovery());
    }
    let identities = sequencer_identities()
        .lock()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
    match identities.get(path) {
        Some((created, token)) => {
            if disk_token != *token || registration.sequencer_token != *token {
                return Err(invalid_recovery());
            }
            Ok(sequencer_identity(created)? == identity)
        }
        None => Ok(identity_matches && token_matches),
    }
}

#[cfg(unix)]
fn sequencer_identity(directory: &fs::File) -> Result<String, Error> {
    let metadata = directory.metadata().map_err(|_| invalid_sequencer_path())?;
    if !metadata.is_dir() {
        return Err(invalid_sequencer_path());
    }
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(unix)]
fn read_sequencer_token(directory: &fs::File) -> Result<String, Error> {
    let bytes = read_sequencer_file(directory, SEQUENCER_TOKEN_FILE, SEQUENCER_TOKEN_BYTES as u64)?;
    if bytes.len() != SEQUENCER_TOKEN_BYTES || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(invalid_recovery());
    }
    String::from_utf8(bytes).map_err(|_| invalid_recovery())
}

#[cfg(unix)]
fn write_initial_sequencer_file(
    directory: &fs::File,
    name: &str,
    bytes: &[u8],
) -> Result<(), Error> {
    let git_directory = rustix::fs::openat(
        directory,
        SEQUENCER_GIT_DIRECTORY,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_sequencer_path())?;
    let descriptor = rustix::fs::openat(
        &git_directory,
        name,
        rustix::fs::OFlags::WRONLY
            | rustix::fs::OFlags::CREATE
            | rustix::fs::OFlags::EXCL
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .map_err(|_| invalid_sequencer_path())?;
    let mut file = fs::File::from(descriptor);
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    fs::File::from(git_directory)
        .sync_all()
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))
}

#[cfg(unix)]
fn read_sequencer_file(directory: &fs::File, name: &str, limit: u64) -> Result<Vec<u8>, Error> {
    let git_directory = rustix::fs::openat(
        directory,
        SEQUENCER_GIT_DIRECTORY,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_recovery())?;
    let descriptor = rustix::fs::openat(
        &git_directory,
        name,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_recovery())?;
    let file = fs::File::from(descriptor);
    let metadata = file.metadata().map_err(|_| invalid_recovery())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(invalid_recovery());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|_| invalid_recovery())?;
    if bytes.len() as u64 > limit {
        return Err(invalid_recovery());
    }
    Ok(bytes)
}

#[cfg(unix)]
fn unregister_sequencer_identity(path: &Path) -> Result<(), Error> {
    let mut identities = sequencer_identities()
        .lock()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
    identities.remove(path);
    Ok(())
}

#[cfg(unix)]
fn create_sequencer_directory(
    source: &Repository,
    root: &Path,
    upstream: Oid,
    session: &RebaseSession,
) -> Result<(PathBuf, fs::File, String, Repository), Error> {
    let flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC;
    let parent = rustix::fs::open(root, flags, rustix::fs::Mode::empty())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    for _ in 0..SEQUENCER_CREATE_ATTEMPTS {
        let mut random = [0; SEQUENCER_RANDOM_BYTES];
        getrandom::fill(&mut random)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let name = format!("{SEQUENCER_DIRECTORY_PREFIX}{suffix}");
        let staging = format!("{SEQUENCER_STAGING_PREFIX}{name}");
        match rustix::fs::mkdirat(&parent, staging.as_str(), SEQUENCER_DIRECTORY_MODE) {
            Ok(()) => {
                let path = root.join(&name);
                let directory = fs::File::from(
                    rustix::fs::openat(&parent, staging.as_str(), flags, rustix::fs::Mode::empty())
                        .map_err(|_| invalid_sequencer_path())?,
                );
                let mut token_bytes = [0; SEQUENCER_RANDOM_BYTES];
                getrandom::fill(&mut token_bytes)
                    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                let token: String = token_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                let staged_path = root.join(&staging);
                let populated =
                    populate_sequencer(source, &staged_path, upstream, session, &directory, &token);
                let repository = match populated {
                    Ok(repository) => repository,
                    Err(error) => {
                        fs::remove_dir_all(&staged_path).map_err(|cleanup| {
                            rebase_error(REBASE_EXECUTE_STEP, format!("{error}; {cleanup}"))
                        })?;
                        return Err(error);
                    }
                };
                drop(repository);
                if read_sequencer_token(&directory)? != token {
                    return Err(invalid_recovery());
                }
                verify_retained_rebase_sequencer_directory(&directory)?;
                let session_bytes = encode_rebase_session(session)?;
                if read_sequencer_file(&directory, REBASE_SESSION_FILE, MAX_SESSION_BYTES)?
                    != session_bytes
                {
                    return Err(invalid_recovery());
                }
                directory
                    .sync_all()
                    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                publish_sequencer_directory(&parent, &staging, &name, &directory)?;
                fs::File::from(
                    parent
                        .try_clone()
                        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?,
                )
                .sync_all()
                .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
                return Ok((path, directory, token, repository));
            }
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        }
    }
    Err(rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_CREATE_EXHAUSTED_DETAIL))
}

#[cfg(unix)]
fn publish_sequencer_directory(
    parent: &impl AsFd,
    staging: &str,
    name: &str,
    directory: &fs::File,
) -> Result<(), Error> {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (parent, staging, name, directory);
        Err(invalid_sequencer_path())
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        rustix::fs::renameat_with(
            parent,
            staging,
            parent,
            name,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|_| invalid_sequencer_path())?;
        let flags = rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC;
        let published = fs::File::from(
            rustix::fs::openat(parent, name, flags, rustix::fs::Mode::empty())
                .map_err(|_| invalid_sequencer_path())?,
        );
        if sequencer_identity(&published)? != sequencer_identity(directory)? {
            return Err(invalid_sequencer_path());
        }
        Ok(())
    }
}
const ABANDONED_SEQUENCER_DETAIL: &str = "sequencer creation was interrupted before its marker was written; explicit cleanup removes the registered incomplete directory";
const UNOWNED_ABANDONED_SEQUENCER_DETAIL: &str = "unregistered sequencer directory has no marker; GitVane cannot prove it created the directory and will not remove it";
const DAMAGED_SEQUENCER_DETAIL: &str =
    "registered sequencer marker is damaged; explicit cleanup removes the registered directory";
const UNOWNED_DAMAGED_SEQUENCER_DETAIL: &str = "unregistered sequencer marker is damaged; GitVane cannot prove it created the directory and will not remove it";
const NO_APPLIED_COMMITS: usize = 0;
pub(crate) const MERGE_PARENT_THRESHOLD: usize = 1;
const NEXT_RANGE_POSITION: usize = 1;
const INITIAL_APPLIED_STEP_COUNT: u32 = 0;
const DEFAULT_HOOKS_DIRECTORY: &str = "hooks";
const PRE_REBASE_HOOK: &str = "pre-rebase";
const POST_REWRITE_HOOK: &str = "post-rewrite";
const POST_REWRITE_ACTION: &str = "rebase";
const PRE_REBASE_REFUSED_DETAIL: &str = "configured pre-rebase hook refused or could not run";
const POST_REWRITE_FAILED_DETAIL: &str = "configured post-rewrite hook could not run";

struct RangeCommit {
    oid: Oid,
    subject: Option<String>,
    author: String,
    timestamp: i64,
    offset_minutes: i32,
}

struct SequencerRepository {
    repository: Repository,
    directory: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SequencerMarker {
    Missing,
    Present,
    Damaged,
}

#[derive(Clone, Copy)]
enum SequencerOwnership {
    Registered,
    Unproven,
}

enum ReplayFailure {
    Conflict { commit_oid: String, paths: Vec<String> },
    Error(Error),
}

enum ReplayResult {
    Completed(RebaseExecution),
    Paused,
}

enum SessionFailure {
    SafeRefusal(Error),
    Retained(Error),
}

impl From<Error> for SessionFailure {
    fn from(error: Error) -> Self {
        Self::Retained(error)
    }
}

impl SessionFailure {
    fn into_error(self) -> Error {
        match self {
            Self::SafeRefusal(error) | Self::Retained(error) => error,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RebaseSession {
    version: u32,
    #[serde(default)]
    publication_only: bool,
    #[serde(default = "default_reflog_message")]
    reflog_message: String,
    source_branch: String,
    phase: SessionPhase,
    source_git_dir: PathBuf,
    plan: RebasePlan,
    next_step_index: usize,
    applied_step_count: u32,
    edit_commit_oid: String,
    aborted: bool,
    #[serde(default)]
    rewritten: Vec<(String, String)>,
    #[serde(default)]
    post_rewrite_ran: bool,
}

fn default_reflog_message() -> String {
    REBASE_REFLOG.to_owned()
}

impl RebaseSession {
    fn effective_reflog_message(&self) -> &str {
        if self.reflog_message == LEGACY_REBASE_REFLOG {
            REBASE_REFLOG
        } else {
            &self.reflog_message
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryRegistration {
    version: u32,
    sequencer_path: String,
    source_git_dir: PathBuf,
    sequencer_identity: String,
    sequencer_token: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum SessionPhase {
    Replay,
    Applying,
    Committing { head_oid: String },
    Conflict,
    Edit,
    Complete { head_oid: String },
}

impl From<Error> for ReplayFailure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

pub fn build_rebase_plan(
    repo_path: &str,
    upstream_oid: &str,
    head_oid: &str,
) -> Result<RebasePlan, Error> {
    ensure_no_active_rebase(repo_path)?;
    let repository = open_repository(repo_path)?;
    let upstream = validated_oid(upstream_oid)?;
    let head = validated_oid(head_oid)?;
    let range = commit_range(&repository, upstream, head, REBASE_BUILD_STEP)?;
    let steps = range
        .into_iter()
        .map(|commit| RebaseStep {
            action: RebaseAction::Pick,
            commit_oid: commit.oid.to_string(),
            message: commit.subject,
            author: Some(commit.author),
            timestamp: Some(commit.timestamp),
            offset_minutes: commit.offset_minutes,
        })
        .collect();

    Ok(RebasePlan { upstream_oid: upstream.to_string(), head_oid: head.to_string(), steps })
}

pub fn parse_rebase_plan(repo_path: &str, plan: RebasePlan) -> Result<RebasePlan, Error> {
    let repository = open_repository(repo_path)?;
    validate_rebase_plan(&repository, &plan)?;
    Ok(plan)
}

pub fn execute_rebase_plan(
    repo_path: &str,
    plan: RebasePlan,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    execute_plan(repo_path, plan, None, false, REBASE_REFLOG, environment, policy)
}

pub(crate) fn execute_pull_fast_forward(
    repo_path: &str,
    branch: &str,
    previous: Oid,
    target: Oid,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let plan = RebasePlan {
        upstream_oid: target.to_string(),
        head_oid: previous.to_string(),
        steps: Vec::new(),
    };
    execute_plan(repo_path, plan, Some(branch), true, PULL_FAST_FORWARD_REFLOG, environment, policy)
}

fn validate_publication_plan(source: &Repository, plan: &RebasePlan) -> Result<Oid, Error> {
    let target = validated_oid(&plan.upstream_oid)?;
    let previous = validated_oid(&plan.head_oid)?;
    if !plan.steps.is_empty()
        || !source
            .graph_descendant_of(target, previous)
            .map_err(|error| rebase_git_error(REBASE_PARSE_STEP, error))?
    {
        return Err(rebase_error(REBASE_PARSE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(target)
}

fn execute_plan(
    repo_path: &str,
    plan: RebasePlan,
    expected_branch: Option<&str>,
    publication_only: bool,
    reflog_message: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let source = crate::caller_config::open(repo_path, environment)?;
    let registration_lock = lock_session(&source)?;
    let result = execute_plan_registered(
        &source,
        plan,
        expected_branch,
        publication_only,
        reflog_message,
        environment,
        policy,
    );
    release_session(result, registration_lock)
}

fn execute_plan_registered(
    source: &Repository,
    plan: RebasePlan,
    expected_branch: Option<&str>,
    publication_only: bool,
    reflog_message: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    reclaim_recovery_journal(source, environment)?;
    ensure_no_active_rebase_in(source)?;
    let upstream = if publication_only {
        validate_publication_plan(source, &plan)?
    } else {
        validate_rebase_plan(source, &plan)?
    };
    let source_branch = source_branch(source)?;
    if expected_branch.is_some_and(|expected| expected != source_branch) {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
    }
    validate_source_tip(source, &source_branch, validated_oid(&plan.head_oid)?)?;
    require_clean_source(source)?;
    if !publication_only {
        run_pre_rebase_hook(source, &plan.upstream_oid, environment)?;
        validate_source_tip(source, &source_branch, validated_oid(&plan.head_oid)?)?;
        require_clean_source(source)?;
    }
    let mut session = RebaseSession {
        version: SESSION_VERSION,
        publication_only,
        reflog_message: reflog_message.to_owned(),
        source_branch,
        phase: if publication_only {
            SessionPhase::Complete { head_oid: upstream.to_string() }
        } else {
            SessionPhase::Replay
        },
        source_git_dir: canonical_repository_path(source)?,
        edit_commit_oid: plan.head_oid.clone(),
        aborted: false,
        plan,
        next_step_index: 0,
        applied_step_count: INITIAL_APPLIED_STEP_COUNT,
        rewritten: Vec::new(),
        post_rewrite_ran: false,
    };
    let encoded = encode_rebase_session(&session)?;
    let projected_mappings = session
        .plan
        .steps
        .iter()
        .filter(|step| step.action != RebaseAction::Drop)
        .map(|step| (step.commit_oid.as_str(), session.plan.head_oid.as_str()))
        .collect::<Vec<_>>();
    let mapping_bytes = serde_json::to_vec(&projected_mappings)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    let projected_size = encoded.len() as u64 + mapping_bytes.len() as u64 - "[]".len() as u64
        + SESSION_PROGRESS_RESERVE_BYTES;
    if projected_size > MAX_SESSION_BYTES {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_SIZE_DETAIL));
    }
    let sequencer = SequencerRepository::new(source, upstream, &session)?;
    let path = sequencer.retain_for_pause(source)?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let operation_lock = lock_session(&repository)?;
    let result = run_session(source, &repository, &path, &mut session, environment, policy);
    let safe_refusal = matches!(result, Err(SessionFailure::SafeRefusal(_)));
    let result = release_session(result.map_err(SessionFailure::into_error), operation_lock);
    drop(repository);
    if safe_refusal {
        let error = result
            .err()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
        return Err(discard_sequencer(source, &path, error));
    }
    finish_session(result, &path, source, environment)
}

pub(crate) fn execute_rebase_with_reflog(
    repo_path: &str,
    branch: &str,
    plan: RebasePlan,
    reflog_message: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    match execute_plan(repo_path, plan, Some(branch), false, reflog_message, environment, policy) {
        Ok(execution) => Ok(execution),
        Err(Error::RebaseConflict { sequencer_path, .. }) => {
            let source = crate::caller_config::open(repo_path, environment)?;
            read_recovery_registration(
                &source,
                &recovery_directory(&source)?.join(registration_name(&sequencer_path)?),
            )?;
            let recovery = retained_recovery(&source, path_to_str(&sequencer_path)?)
                .map_err(|(_, error)| error)?;
            Ok(recovery.execution)
        }
        Err(error) => Err(error),
    }
}

pub fn continue_rebase_plan(
    repo_path: &str,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let source = crate::caller_config::open(repo_path, environment)?;
    let registration_lock = lock_session(&source)?;
    let result = continue_registered(&source, pause, environment, policy);
    release_session(result, registration_lock)
}

fn continue_registered(
    source: &Repository,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let path = validate_sequencer_path(source, &pause.sequencer_path)?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let initial = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &initial)?;
    let operation_lock = lock_session(&repository)?;
    let mut session = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &session)?;
    if session.aborted {
        return Err(rebase_error(REBASE_EXECUTE_STEP, ABORTED_DETAIL));
    }
    register_recovery(source, &path)?;
    match session.phase {
        SessionPhase::Edit => {
            let previous = session
                .rewritten
                .last()
                .filter(|entry| entry.0.as_str() == session.edit_commit_oid.as_str())
                .ok_or_else(|| rebase_error(REBASE_AMEND_STEP, SESSION_MISMATCH_DETAIL))?
                .1
                .clone();
            let amended = amend_edit_commit(&repository)?.to_string();
            for (_, rewritten) in &mut session.rewritten {
                if *rewritten == previous {
                    *rewritten = amended.clone();
                }
            }
            session.phase = SessionPhase::Replay;
            write_rebase_session(&repository, &session)?;
        }
        SessionPhase::Conflict => {
            let mut index =
                repository.index().map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
            if index.has_conflicts() && policy.is_enabled() {
                structural_replay::resolve_merge_conflicts(&repository, &mut index)?;
            }
            if index.has_conflicts() {
                return Err(Error::RebaseConflict {
                    commit_oid: session.edit_commit_oid.clone(),
                    paths: conflict_paths(&index)?,
                    sequencer_path: path,
                });
            }
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            let commit = repository
                .find_commit(validated_oid(&step.commit_oid)?)
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let head = apply_index(source, &repository, step, &commit)?;
            checkpoint_commit(&repository, &mut session, head)?;
            if matches!(session.phase, SessionPhase::Edit) {
                return release_session(
                    paused_execution(&repository, &path, &session),
                    operation_lock,
                );
            }
        }
        SessionPhase::Committing { ref head_oid } => {
            let head = validated_oid(head_oid)?;
            finish_commit(&repository, &mut session, head)?;
            if matches!(session.phase, SessionPhase::Edit) {
                return release_session(
                    paused_execution(&repository, &path, &session),
                    operation_lock,
                );
            }
        }
        SessionPhase::Applying => {
            return Err(rebase_error(REBASE_EXECUTE_STEP, INTERRUPTED_PICK_DETAIL));
        }
        SessionPhase::Replay | SessionPhase::Complete { .. } => {}
    }
    let result = run_session(source, &repository, &path, &mut session, environment, policy);
    let result = release_session(result.map_err(SessionFailure::into_error), operation_lock);
    drop(repository);
    finish_session(result, &path, source, environment)
}

fn run_session(
    source: &Repository,
    repository: &Repository,
    path: &Path,
    session: &mut RebaseSession,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, SessionFailure> {
    let result = match &session.phase {
        SessionPhase::Complete { head_oid } => ReplayResult::Completed(RebaseExecution {
            sequencer_head_oid: head_oid.clone(),
            applied_step_count: session.applied_step_count,
            pause: None,
        }),
        SessionPhase::Replay if session.publication_only => {
            ReplayResult::Completed(RebaseExecution {
                sequencer_head_oid: session.plan.upstream_oid.clone(),
                applied_step_count: session.applied_step_count,
                pause: None,
            })
        }
        _ => match replay_plan(source, repository, session, policy) {
            Ok(result) => result,
            Err(ReplayFailure::Conflict { commit_oid, paths }) => {
                return Err(SessionFailure::Retained(Error::RebaseConflict {
                    commit_oid,
                    paths,
                    sequencer_path: path.to_path_buf(),
                }));
            }
            Err(ReplayFailure::Error(error)) => return Err(SessionFailure::Retained(error)),
        },
    };
    match result {
        ReplayResult::Completed(execution) => {
            if let Err(error) = preflight_rebase_checkout(
                source,
                repository,
                session,
                validated_oid(&execution.sequencer_head_oid)?,
            ) {
                session.phase = SessionPhase::Replay;
                write_rebase_session(repository, session)?;
                return Err(SessionFailure::SafeRefusal(error));
            }
            session.phase =
                SessionPhase::Complete { head_oid: execution.sequencer_head_oid.clone() };
            write_rebase_session(repository, session)?;
            persist_rebase_result(
                source,
                repository,
                session,
                validated_oid(&execution.sequencer_head_oid)?,
                environment,
            )?;
            if !session.publication_only && !session.post_rewrite_ran {
                if let Err(error) = run_post_rewrite_hook(source, &session.rewritten, environment) {
                    eprintln!("{error}");
                }
                session.post_rewrite_ran = true;
                write_rebase_session(repository, session)?;
            }
            Ok(execution)
        }
        ReplayResult::Paused => paused_execution(repository, path, session).map_err(Into::into),
    }
}

fn finish_session(
    result: Result<RebaseExecution, Error>,
    path: &Path,
    source: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<RebaseExecution, Error> {
    let execution = result.map_err(|error| match error {
        Error::Rebase { step, detail, cause } => Error::Rebase {
            step,
            cause,
            detail: format!("{detail}; {RETAINED_SEQUENCER_HINT}: {}", path.display()),
        },
        other => other,
    })?;
    if execution.pause.is_none() {
        complete_recovery_registration(source, path)?;
        finish_completed_session(source, path, environment)?;
    }
    Ok(execution)
}

fn paused_execution(
    repository: &Repository,
    path: &Path,
    session: &RebaseSession,
) -> Result<RebaseExecution, Error> {
    let head = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    Ok(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count: session.applied_step_count,
        pause: Some(RebasePause {
            sequencer_path: path_to_string(path)?,
            edit_commit_oid: session.edit_commit_oid.clone(),
            next_step_index: rebase_step_index(session.next_step_index)?,
        }),
    })
}

pub fn cleanup_rebase_session(
    repo_path: &str,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let source = crate::caller_config::open(repo_path, environment)?;
    let registration_lock = lock_session(&source)?;
    let result = cleanup_registered(&source, &pause, environment);
    release_session(result, registration_lock)
}

fn cleanup_registered(
    source: &Repository,
    pause: &RebasePause,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let location = sequencer_location(source, &pause.sequencer_path)?;
    let directory = recovery_directory(source)?;
    let completed = directory.join(completed_registration_name(&location)?);
    if !path_is_missing(&completed)? {
        read_completed_registration(source, &completed)?;
        remove_recovery_refs(source, &location, environment)?;
        return finish_completed_session(source, &location, environment);
    }
    let registered = directory.join(registration_name(&location)?);
    if path_is_missing(&location)? {
        if path_is_missing(&registered)? {
            return Err(preserved_sequencer_error(invalid_sequencer_path(), &pause.sequencer_path));
        }
        read_recovery_registration(source, &registered)?;
        remove_recovery_refs(source, &location, environment)?;
        return remove_journal_entry(&directory, &registered);
    }
    if !path_is_missing(&registered)? && sequencer_marker(&location)? != SequencerMarker::Present {
        return cleanup_unusable_sequencer(
            source,
            &location,
            &registered,
            &pause.sequencer_path,
            environment,
        );
    }
    let path = validate_sequencer_path(source, &pause.sequencer_path)?;
    if path_is_missing(&directory.join(registration_name(&path)?))? {
        register_recovery(source, &path)?;
    }
    read_recovery_registration(source, &directory.join(registration_name(&path)?))?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let operation_lock = lock_session(&repository)?;
    match read_rebase_session(&repository) {
        Ok(session) => validate_rebase_session(source, &repository, pause, &session)?,
        Err(error) => {
            if !matches!(&error, Error::Rebase { .. }) {
                return Err(error);
            }
            read_recovery_registration(source, &directory.join(registration_name(&path)?))?;
        }
    }
    validate_sequencer_path(source, &pause.sequencer_path)?;
    complete_recovery_registration(source, &path)?;
    remove_recovery_refs(source, &path, environment)?;
    drop(repository);
    let result = finish_completed_session(source, &path, environment);
    release_session(result, operation_lock)
}

fn cleanup_unusable_sequencer(
    source: &Repository,
    location: &Path,
    registered: &Path,
    value: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    read_recovery_registration(source, registered)
        .map_err(|error| preserved_sequencer_error(error, value))?;
    if !entry_metadata(location)?.is_some_and(|metadata| is_real_directory(&metadata)) {
        return Err(preserved_sequencer_error(invalid_sequencer_path(), value));
    }
    complete_recovery_registration(source, location)?;
    remove_recovery_refs(source, location, environment)?;
    finish_completed_session(source, location, environment)
}

fn unusable_sequencer_entry(
    registration_path: String,
    sequencer_path: &str,
    marker: SequencerMarker,
    ownership: SequencerOwnership,
) -> Option<RebaseRecoveryEntry> {
    let (reason, detail) = match (marker, ownership) {
        (SequencerMarker::Present, _) => return None,
        (SequencerMarker::Missing, SequencerOwnership::Registered) => {
            (RebaseRecoveryUnavailableReason::AbandonedIncomplete, ABANDONED_SEQUENCER_DETAIL)
        }
        (SequencerMarker::Missing, SequencerOwnership::Unproven) => (
            RebaseRecoveryUnavailableReason::AbandonedIncomplete,
            UNOWNED_ABANDONED_SEQUENCER_DETAIL,
        ),
        (SequencerMarker::Damaged, SequencerOwnership::Registered) => {
            (RebaseRecoveryUnavailableReason::SequencerDamaged, DAMAGED_SEQUENCER_DETAIL)
        }
        (SequencerMarker::Damaged, SequencerOwnership::Unproven) => {
            (RebaseRecoveryUnavailableReason::SequencerDamaged, UNOWNED_DAMAGED_SEQUENCER_DETAIL)
        }
    };
    Some(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
        registration_path,
        sequencer_path: sequencer_path.to_owned(),
        reason,
        detail: detail.to_owned(),
    }))
}

pub fn list_rebase_recoveries(repo_path: &str) -> Result<RebaseRecoveryListing, Error> {
    let source = open_repository(repo_path)?;
    list_registered_recoveries(&source)
}

pub fn is_retained_rebase_sequencer_path(source_git_directory: &Path, path: &Path) -> bool {
    path.parent() == Some(source_git_directory.join(SEQUENCER_ROOT_DIRECTORY).as_path())
}

#[cfg(unix)]
pub fn verify_retained_rebase_sequencer_directory(directory: &fs::File) -> Result<(), Error> {
    let directory_flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC;
    let git_directory = rustix::fs::openat(
        directory,
        SEQUENCER_GIT_DIRECTORY,
        directory_flags,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_sequencer_path())?;
    let marker_flags =
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC;
    let marker = rustix::fs::openat(
        &git_directory,
        Path::new(PRIVATE_SEQUENCER_MARKER_FILE).file_name().ok_or_else(invalid_sequencer_path)?,
        marker_flags,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_sequencer_path())?;
    let marker = fs::File::from(marker);
    let metadata = marker.metadata().map_err(|_| invalid_sequencer_path())?;
    if !metadata.is_file() || metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64 {
        return Err(invalid_sequencer_path());
    }
    let mut content = String::new();
    marker
        .take(SEQUENCER_MARKER_CONTENT.len() as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| invalid_sequencer_path())?;
    if content != SEQUENCER_MARKER_CONTENT {
        return Err(invalid_sequencer_path());
    }
    Ok(())
}

fn list_registered_recoveries(source: &Repository) -> Result<RebaseRecoveryListing, Error> {
    let mut entries = Vec::new();
    for path in unjournaled_sequencers(source)? {
        let sequencer_path = path_to_string(&path)?;
        let marker = sequencer_marker(&path)?;
        if let Some(entry) = unusable_sequencer_entry(
            String::new(),
            &sequencer_path,
            marker,
            SequencerOwnership::Unproven,
        ) {
            entries.push(entry);
            continue;
        }
        let entry = match retained_recovery(source, &sequencer_path) {
            Ok(recovery) => RebaseRecoveryEntry::Available(recovery),
            Err((reason, error)) => RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                registration_path: String::new(),
                sequencer_path,
                reason,
                detail: error.to_string(),
            }),
        };
        entries.push(entry);
    }
    for record in recovery_registrations(source)? {
        let (registration_path, registration) = match record {
            RecoveryRecord::Valid { path, registration } => (path, registration),
            RecoveryRecord::Completed { path, registration } => {
                entries.push(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                    registration_path: registration_display_path(&path),
                    sequencer_path: registration.sequencer_path,
                    reason: RebaseRecoveryUnavailableReason::SessionNotPaused,
                    detail: COMPLETED_SESSION_DETAIL.to_string(),
                }));
                continue;
            }
            RecoveryRecord::Invalid { path, error } => {
                entries.push(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                    registration_path: registration_display_path(&path),
                    sequencer_path: String::new(),
                    reason: RebaseRecoveryUnavailableReason::RegistrationInvalid,
                    detail: error.to_string(),
                }));
                continue;
            }
        };
        let unusable =
            registered_sequencer_marker(source, &registration.sequencer_path)?.and_then(|marker| {
                unusable_sequencer_entry(
                    registration_display_path(&registration_path),
                    &registration.sequencer_path,
                    marker,
                    SequencerOwnership::Registered,
                )
            });
        if let Some(entry) = unusable {
            entries.push(entry);
            continue;
        }
        let entry = match retained_recovery(source, &registration.sequencer_path) {
            Ok(recovery) => RebaseRecoveryEntry::Available(recovery),
            Err((reason, error)) => RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                registration_path: registration_display_path(&registration_path),
                sequencer_path: registration.sequencer_path.clone(),
                reason,
                detail: error.to_string(),
            }),
        };
        entries.push(entry);
    }
    Ok(RebaseRecoveryListing { entries })
}

fn ensure_no_active_rebase(repo_path: &str) -> Result<(), Error> {
    let source = open_repository(repo_path)?;
    for path in unjournaled_sequencers(&source)? {
        if sequencer_marker(&path)? == SequencerMarker::Missing {
            continue;
        }
        match retained_recovery(&source, path_to_str(&path)?) {
            Ok(recovery) if recovery.can_continue || recovery.can_abort => {
                return Err(Error::RebaseInProgress);
            }
            Ok(_) => {}
            Err((_, _)) => return Err(Error::RebaseInProgress),
        }
    }
    ensure_no_active_rebase_in(&source)
}

pub(crate) fn ensure_no_active_rebase_in(source: &Repository) -> Result<(), Error> {
    if native_rebase_state(source) {
        return Err(Error::RebaseInProgress);
    }
    let records = recovery_registrations(source)?;
    for record in records {
        match record {
            RecoveryRecord::Completed { .. } => {}
            RecoveryRecord::Valid { registration, .. }
                if registered_sequencer_is_missing(source, &registration.sequencer_path)?
                    || registered_sequencer_marker(source, &registration.sequencer_path)?
                        == Some(SequencerMarker::Missing) => {}
            RecoveryRecord::Valid { registration, .. } => {
                match retained_recovery(source, &registration.sequencer_path) {
                    Ok(recovery) if recovery.can_continue || recovery.can_abort => {
                        return Err(Error::RebaseInProgress);
                    }
                    Ok(_) => {}
                    Err((_, _)) => return Err(Error::RebaseInProgress),
                }
            }
            RecoveryRecord::Invalid { path, .. } if is_pending_registration(&path) => {}
            RecoveryRecord::Invalid { .. } => return Err(Error::RebaseInProgress),
        }
    }
    Ok(())
}

fn is_pending_registration(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(JOURNAL_TEMP_PREFIX.as_bytes()))
}

fn is_completed_registration(path: &Path) -> bool {
    !is_pending_registration(path)
        && path.extension() == Some(std::ffi::OsStr::new(COMPLETED_REGISTRATION_EXTENSION))
}

fn registered_sequencer_is_missing(source: &Repository, value: &str) -> Result<bool, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    match path.file_name() {
        Some(name) if path.parent() == Some(root.as_path()) => path_is_missing(&root.join(name)),
        _ => Ok(false),
    }
}

fn path_is_missing(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
}

fn registered_sequencer_marker(
    source: &Repository,
    value: &str,
) -> Result<Option<SequencerMarker>, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    match path.file_name() {
        Some(name) if path.parent() == Some(root.as_path()) => {
            let location = root.join(name);
            if path_is_missing(&location)? {
                return Ok(None);
            }
            sequencer_marker(&location).map(Some)
        }
        _ => Ok(None),
    }
}

fn entry_metadata(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
}

fn is_real_directory(metadata: &fs::Metadata) -> bool {
    metadata.is_dir() && !metadata.file_type().is_symlink()
}

fn sequencer_marker(path: &Path) -> Result<SequencerMarker, Error> {
    if !entry_metadata(path)?.is_some_and(|metadata| is_real_directory(&metadata)) {
        return Ok(SequencerMarker::Damaged);
    }
    match entry_metadata(&path.join(SEQUENCER_GIT_DIRECTORY))? {
        None => return Ok(SequencerMarker::Missing),
        Some(metadata) if !is_real_directory(&metadata) => return Ok(SequencerMarker::Damaged),
        Some(_) => {}
    }
    let marker_path = path.join(PRIVATE_SEQUENCER_MARKER_FILE);
    match entry_metadata(&marker_path)? {
        None => return Ok(SequencerMarker::Missing),
        Some(metadata)
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64 =>
        {
            return Ok(SequencerMarker::Damaged);
        }
        Some(_) => {}
    }
    let marker = fs::read(&marker_path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if marker == SEQUENCER_MARKER_CONTENT.as_bytes() {
        Ok(SequencerMarker::Present)
    } else {
        Ok(SequencerMarker::Damaged)
    }
}

fn sequencer_location(source: &Repository, value: &str) -> Result<PathBuf, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    if path.parent() != Some(root.as_path()) {
        return Err(rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{EARLIER_LOCATION_DETAIL}: {value}"),
        ));
    }
    if !path_is_missing(&root)? {
        validate_recovery_directory(&root)?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with(SEQUENCER_DIRECTORY_PREFIX) && !name.contains('\0'))
        .ok_or_else(|| preserved_sequencer_error(invalid_sequencer_path(), value))?;
    Ok(root.join(name))
}

fn preserved_sequencer_error(error: Error, value: &str) -> Error {
    rebase_error(
        REBASE_EXECUTE_STEP,
        format!("{error}; recovery journal preserved for retained sequencer: {value}"),
    )
}

fn reclaim_recovery_journal(
    source: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let directory = recovery_directory(source)?;
    if !path_is_missing(&directory)? {
        validate_recovery_directory(&directory)?;
        let entries = fs::read_dir(&directory)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?
            .take(RECOVERY_SCAN_LIMIT)
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        for path in entries {
            if is_pending_registration(&path) {
                remove_journal_entry(&directory, &path)?;
            } else if is_completed_registration(&path) {
                let registration = read_completed_registration(source, &path)?;
                let sequencer = sequencer_location(source, &registration.sequencer_path)?;
                finish_completed_session(source, &sequencer, environment)?;
            }
        }
    }
    register_unjournaled_sequencers(source)
}

fn register_unjournaled_sequencers(source: &Repository) -> Result<(), Error> {
    for path in unjournaled_sequencers(source)? {
        if sequencer_marker(&path)? == SequencerMarker::Missing {
            continue;
        }
        let path = validate_sequencer_path(source, path_to_str(&path)?)?;
        register_recovery(source, &path)?;
    }
    Ok(())
}

fn unjournaled_sequencers(source: &Repository) -> Result<Vec<PathBuf>, Error> {
    let root = sequencer_root(source)?;
    if path_is_missing(&root)? {
        return Ok(Vec::new());
    }
    validate_recovery_directory(&root)?;
    let mut count = 0;
    let mut unjournaled = Vec::new();
    for entry in
        fs::read_dir(&root).map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?
    {
        let path =
            entry.map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(SEQUENCER_DIRECTORY_PREFIX))
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        if count >= MAX_RECOVERY_SESSIONS {
            return Err(rebase_error(REBASE_EXECUTE_STEP, RECOVERY_LIMIT_DETAIL));
        }
        count += 1;
        let directory = recovery_directory(source)?;
        if !path_is_missing(&directory.join(registration_name(&path)?))?
            || !path_is_missing(&directory.join(completed_registration_name(&path)?))?
        {
            continue;
        }
        unjournaled.push(path);
    }
    unjournaled.sort();
    Ok(unjournaled)
}

fn complete_recovery_registration(source: &Repository, path: &Path) -> Result<(), Error> {
    let directory = recovery_directory(source)?;
    validate_recovery_directory(&directory)?;
    fs::rename(
        directory.join(registration_name(path)?),
        directory.join(completed_registration_name(path)?),
    )
    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(&directory)
}

fn finish_completed_session(
    source: &Repository,
    path: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_recovery_refs(source, path, environment)?;
    remove_sequencer_directory(path)?;
    let directory = recovery_directory(source)?;
    remove_journal_entry(&directory, &directory.join(completed_registration_name(path)?))
}

fn remove_sequencer_directory(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            unregister_sequencer_identity(path)?;
            return Ok(());
        }
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err(invalid_sequencer_path());
        }
        Ok(_) => {}
    }
    fs::remove_dir_all(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(path.parent().ok_or_else(invalid_sequencer_path)?)?;
    #[cfg(unix)]
    unregister_sequencer_identity(path)?;
    Ok(())
}

fn remove_journal_entry(directory: &Path, entry: &Path) -> Result<(), Error> {
    validate_recovery_directory(directory)?;
    match fs::remove_file(entry) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    sync_recovery_directory(directory)
}

fn registration_display_path(path: &Path) -> String {
    match path.to_str() {
        Some(path) => path.to_string(),
        None => {
            let mut encoded = String::from("encoded-path:");
            for byte in path.as_os_str().as_encoded_bytes() {
                encoded.push_str(&format!("{byte:02x}"));
            }
            encoded
        }
    }
}

type RecoveryFailure = (RebaseRecoveryUnavailableReason, Error);

fn retained_recovery(
    source: &Repository,
    sequencer_path: &str,
) -> Result<RebaseRecovery, RecoveryFailure> {
    let unavailable = |reason: RebaseRecoveryUnavailableReason| move |error: Error| (reason, error);

    let path = validate_sequencer_path(source, sequencer_path)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::RegistrationInvalid))?;
    let repository = open_sequencer_repository(&path, OPEN_SEQUENCER_OPERATION)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionUnreadable))?;
    let initial = read_rebase_session(&repository)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionUnreadable))?;
    let canonical_source = canonical_repository_path(source)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionForeign))?;
    if initial.source_git_dir != canonical_source {
        return Err((RebaseRecoveryUnavailableReason::SessionForeign, invalid_recovery()));
    }
    let execution = paused_execution(&repository, &path, &initial)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionNotPaused))?;
    let pause = execution
        .pause
        .as_ref()
        .ok_or_else(|| (RebaseRecoveryUnavailableReason::SessionNotPaused, invalid_recovery()))?;
    validate_rebase_session(source, &repository, pause, &initial)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionForeign))?;
    Ok(recovery_state(initial, execution))
}

pub fn abort_rebase(repo_path: &str, pause: RebasePause) -> Result<RebaseRecovery, Error> {
    let source = open_repository(repo_path)?;
    let registration_lock = lock_session(&source)?;
    let result = abort_registered(&source, pause);
    release_session(result, registration_lock)
}

fn abort_registered(source: &Repository, pause: RebasePause) -> Result<RebaseRecovery, Error> {
    let path = validate_sequencer_path(source, &pause.sequencer_path)?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let initial = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &initial)?;
    let operation_lock = lock_session(&repository)?;
    let mut session = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &session)?;
    let registration = recovery_directory(source)?.join(registration_name(&path)?);
    if path_is_missing(&registration)? {
        register_recovery(source, &path)?;
    }
    read_recovery_registration(source, &registration)?;
    if let SessionPhase::Complete { head_oid } = &session.phase {
        restore_original_checkout(source, &session, validated_oid(head_oid)?)?;
    }
    session.aborted = true;
    write_rebase_session(&repository, &session)?;
    let execution = paused_execution(&repository, &path, &session)?;
    release_session(Ok(recovery_state(session, execution)), operation_lock)
}

fn recovery_state(session: RebaseSession, execution: RebaseExecution) -> RebaseRecovery {
    let (phase, can_continue, can_abort, detail) = if session.aborted {
        (RebaseRecoveryPhase::Aborted, false, false, ABORTED_DETAIL)
    } else {
        match session.phase {
            SessionPhase::Replay => {
                (RebaseRecoveryPhase::Replay, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Applying => {
                (RebaseRecoveryPhase::Applying, false, true, INTERRUPTED_PICK_DETAIL)
            }
            SessionPhase::Committing { .. } => {
                (RebaseRecoveryPhase::Committing, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Conflict => {
                (RebaseRecoveryPhase::Conflict, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Edit => (RebaseRecoveryPhase::Edit, true, true, PAUSED_RECOVERY_DETAIL),
            SessionPhase::Complete { .. } => {
                (RebaseRecoveryPhase::Publishing, true, true, PUBLISHING_DETAIL)
            }
        }
    };
    RebaseRecovery {
        plan: session.plan,
        execution,
        phase,
        can_continue,
        can_abort,
        detail: detail.to_string(),
    }
}

fn invalid_recovery() -> Error {
    rebase_error(REBASE_EXECUTE_STEP, INVALID_RECOVERY_DETAIL)
}

fn recovery_directory(source: &Repository) -> Result<PathBuf, Error> {
    Ok(canonical_repository_path(source)?.join(RECOVERY_DIRECTORY))
}

pub(crate) fn rebase_recovery_metadata_roots(
    source: &Repository,
) -> Result<(PathBuf, PathBuf), Error> {
    Ok((recovery_directory(source)?, sequencer_root(source)?))
}

fn validate_recovery_directory(path: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid_recovery());
    }
    Ok(())
}

fn journal_entry_name(path: &Path, extension: &str) -> Result<String, Error> {
    let id = Oid::hash_object(git2::ObjectType::Blob, path.as_os_str().as_encoded_bytes())
        .map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    Ok(format!("{id}.{extension}"))
}

fn registration_name(path: &Path) -> Result<String, Error> {
    journal_entry_name(path, REGISTRATION_EXTENSION)
}

fn completed_registration_name(path: &Path) -> Result<String, Error> {
    journal_entry_name(path, COMPLETED_REGISTRATION_EXTENSION)
}

enum RecoveryRecord {
    Valid { path: PathBuf, registration: RecoveryRegistration },
    Completed { path: PathBuf, registration: RecoveryRegistration },
    Invalid { path: PathBuf, error: Error },
}

impl RecoveryRecord {
    fn path(&self) -> &Path {
        match self {
            Self::Valid { path, .. }
            | Self::Completed { path, .. }
            | Self::Invalid { path, .. } => path,
        }
    }
}

fn read_recovery_registration(
    source: &Repository,
    path: &Path,
) -> Result<RecoveryRegistration, Error> {
    read_journal_entry(source, path, REGISTRATION_EXTENSION)
}

fn read_completed_registration(
    source: &Repository,
    path: &Path,
) -> Result<RecoveryRegistration, Error> {
    read_journal_entry(source, path, COMPLETED_REGISTRATION_EXTENSION)
}

fn read_journal_entry(
    source: &Repository,
    path: &Path,
    extension: &str,
) -> Result<RecoveryRegistration, Error> {
    validate_recovery_directory(&recovery_directory(source)?)?;
    let bytes = read_bounded_regular_file(path, MAX_RECOVERY_RECORD_BYTES)?;
    let registration: RecoveryRegistration =
        serde_json::from_slice(&bytes).map_err(|_| invalid_recovery())?;
    if registration.version != RECOVERY_JOURNAL_VERSION
        || registration.sequencer_identity.is_empty()
        || registration.sequencer_token.is_empty()
        || registration.source_git_dir != canonical_repository_path(source)?
        || path.file_name()
            != Some(std::ffi::OsStr::new(&journal_entry_name(
                Path::new(&registration.sequencer_path),
                extension,
            )?))
    {
        return Err(invalid_recovery());
    }
    Ok(registration)
}

fn recovery_registrations(source: &Repository) -> Result<Vec<RecoveryRecord>, Error> {
    let directory = recovery_directory(source)?;
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        Ok(_) => validate_recovery_directory(&directory)?,
    }
    let mut registrations = Vec::new();
    let mut registration_count = 0;
    let mut pending_count = 0;
    let entries = fs::read_dir(&directory)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        let path = entry.path();
        let (count, limit) = if is_pending_registration(&path) {
            (&mut pending_count, MAX_PENDING_RECOVERY_ENTRIES)
        } else {
            (&mut registration_count, MAX_RECOVERY_SESSIONS)
        };
        if *count >= limit {
            return Err(rebase_error(REBASE_EXECUTE_STEP, RECOVERY_LIMIT_DETAIL));
        }
        *count += 1;
        registrations.push(journal_record(source, path));
    }
    registrations.sort_by(|left, right| left.path().cmp(right.path()));
    Ok(registrations)
}

fn journal_record(source: &Repository, path: PathBuf) -> RecoveryRecord {
    if is_completed_registration(&path) {
        return match read_completed_registration(source, &path) {
            Ok(registration) => RecoveryRecord::Completed { path, registration },
            Err(error) => RecoveryRecord::Invalid { path, error },
        };
    }
    match read_recovery_registration(source, &path) {
        Ok(registration) => RecoveryRecord::Valid { path, registration },
        Err(error) => RecoveryRecord::Invalid { path, error },
    }
}

fn register_recovery(source: &Repository, path: &Path) -> Result<(), Error> {
    let existing = recovery_registrations(source)?;
    let registers = |record: &RecoveryRegistration| Path::new(&record.sequencer_path) == path;
    let completed = existing.iter().any(|record| match record {
        RecoveryRecord::Completed { registration, .. } => registers(registration),
        RecoveryRecord::Valid { .. } | RecoveryRecord::Invalid { .. } => false,
    });
    if completed {
        return Err(rebase_error(REBASE_EXECUTE_STEP, COMPLETED_SESSION_DETAIL));
    }
    let registered = existing.iter().any(|record| match record {
        RecoveryRecord::Valid { registration, .. } => registers(registration),
        RecoveryRecord::Completed { .. } | RecoveryRecord::Invalid { .. } => false,
    });
    if registered {
        return Ok(());
    }
    if existing.iter().filter(|record| !is_pending_registration(record.path())).count()
        >= MAX_RECOVERY_SESSIONS
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, RECOVERY_LIMIT_DETAIL));
    }
    let directory = recovery_directory(source)?;
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    validate_recovery_directory(&directory)?;
    #[cfg(unix)]
    let (sequencer_identity, sequencer_token) = {
        let identities = sequencer_identities()
            .lock()
            .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
        let (created, token) = identities.get(path).ok_or_else(invalid_recovery)?;
        (sequencer_identity(created)?, token.clone())
    };
    #[cfg(not(unix))]
    let sequencer_identity = path_to_string(path)?;
    #[cfg(not(unix))]
    let sequencer_token = path_to_string(path)?;
    let entry = RecoveryRegistration {
        version: RECOVERY_JOURNAL_VERSION,
        sequencer_path: path_to_string(path)?,
        source_git_dir: canonical_repository_path(source)?,
        sequencer_identity,
        sequencer_token,
    };
    let bytes = serde_json::to_vec(&entry)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if bytes.len() as u64 > MAX_RECOVERY_RECORD_BYTES {
        return Err(invalid_recovery());
    }
    let mut pending = tempfile::Builder::new()
        .prefix(JOURNAL_TEMP_PREFIX)
        .tempfile_in(&directory)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    pending
        .write_all(&bytes)
        .and_then(|()| pending.as_file().sync_all())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    pending
        .persist_noclobber(directory.join(registration_name(path)?))
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(&directory)
}

fn sync_recovery_directory(directory: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    #[cfg(not(unix))]
    validate_recovery_directory(directory)?;
    Ok(())
}

fn read_bounded_regular_file(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
        return Err(invalid_recovery());
    }
    let file = fs::File::open(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(invalid_recovery());
    }
    Ok(bytes)
}

struct SessionOperationLock {
    file: fs::File,
    released: bool,
}

impl SessionOperationLock {
    fn release(mut self) -> Result<(), Error> {
        self.file.unlock().map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        self.released = true;
        Ok(())
    }
}

impl Drop for SessionOperationLock {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        if let Err(error) = self.file.unlock() {
            eprintln!("{}", rebase_error(REBASE_EXECUTE_STEP, error.to_string()));
        }
    }
}

fn release_session<T>(result: Result<T, Error>, lock: SessionOperationLock) -> Result<T, Error> {
    match (result, lock.release()) {
        (Err(error), Err(unlock_error)) => {
            eprintln!("{unlock_error}");
            Err(error)
        }
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
    }
}

fn lock_session(repository: &Repository) -> Result<SessionOperationLock, Error> {
    let path = repository.path().join(SESSION_OPERATION_LOCK);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(invalid_recovery());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => Error::RebaseInProgress,
        fs::TryLockError::Error(error) => rebase_error(REBASE_EXECUTE_STEP, error.to_string()),
    })?;
    Ok(SessionOperationLock { file, released: false })
}

impl SequencerRepository {
    fn new(
        source_repository: &Repository,
        upstream: Oid,
        session: &RebaseSession,
    ) -> Result<Self, Error> {
        let root = sequencer_root(source_repository)?;
        match fs::create_dir(&root) {
            Ok(()) => sync_recovery_directory(source_repository.path())?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        }
        validate_recovery_directory(&root)?;
        #[cfg(unix)]
        let (directory, descriptor, token, repository) =
            create_sequencer_directory(source_repository, &root, upstream, session)?;
        #[cfg(not(unix))]
        let directory = tempfile::Builder::new()
            .prefix(SEQUENCER_DIRECTORY_PREFIX)
            .tempdir_in(&root)
            .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?
            .keep();
        #[cfg(unix)]
        if let Err(error) = register_sequencer_identity(&directory, descriptor, token) {
            return Err(discard_sequencer(source_repository, &directory, error));
        }
        if let Err(error) = register_recovery(source_repository, &directory) {
            return Err(discard_sequencer(source_repository, &directory, error));
        }
        #[cfg(not(unix))]
        let repository = match populate_sequencer(source_repository, &directory, upstream, session)
        {
            Ok(repository) => repository,
            Err(error) => return Err(discard_sequencer(source_repository, &directory, error)),
        };
        Ok(Self { repository, directory })
    }

    fn retain_for_pause(self, source: &Repository) -> Result<PathBuf, Error> {
        let Self { repository, directory } = self;
        drop(repository);
        let path = directory;
        sync_recovery_directory(&sequencer_root(source)?)?;
        validate_sequencer_path(source, path_to_str(&path)?)
    }
}

fn populate_sequencer(
    source_repository: &Repository,
    directory: &Path,
    upstream: Oid,
    session: &RebaseSession,
    #[cfg(unix)] directory_descriptor: &fs::File,
    #[cfg(unix)] token: &str,
) -> Result<Repository, Error> {
    let source_path = source_repository.path();
    let source_path = source_path
        .to_str()
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))?;
    let repository = Repository::clone(source_path, directory)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    #[cfg(unix)]
    write_initial_sequencer_file(directory_descriptor, SEQUENCER_TOKEN_FILE, token.as_bytes())?;
    repository
        .set_head_detached(upstream)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    {
        let upstream_commit = repository
            .find_commit(upstream)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        let upstream_tree =
            upstream_commit.tree().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        require_unfiltered_checkout(&repository, Some(upstream_tree.as_object()), None, &checkout)?
            .checkout_tree(upstream_tree.as_object(), Some(&mut checkout))
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    }
    #[cfg(unix)]
    {
        write_initial_sequencer_file(
            directory_descriptor,
            Path::new(PRIVATE_SEQUENCER_MARKER_FILE)
                .file_name()
                .ok_or_else(invalid_sequencer_path)?
                .to_str()
                .ok_or_else(invalid_sequencer_path)?,
            SEQUENCER_MARKER_CONTENT.as_bytes(),
        )?;
        write_initial_sequencer_file(
            directory_descriptor,
            REBASE_SESSION_FILE,
            &encode_rebase_session(session)?,
        )?;
    }
    #[cfg(not(unix))]
    {
        write_sequencer_marker(directory)?;
        write_rebase_session(&repository, session)?;
    }
    Ok(repository)
}

fn discard_sequencer(source: &Repository, path: &Path, error: Error) -> Error {
    let discarded = remove_sequencer_directory(path).and_then(|()| {
        let journal = recovery_directory(source)?;
        remove_journal_entry(&journal, &journal.join(registration_name(path)?))
    });
    match discarded {
        Ok(()) => error,
        Err(discard_error) => rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{error}; {discard_error}; {RETAINED_SEQUENCER_HINT}: {}", path.display()),
        ),
    }
}

#[cfg(not(unix))]
fn write_sequencer_marker(directory: &Path) -> Result<(), Error> {
    fs::write(directory.join(PRIVATE_SEQUENCER_MARKER_FILE), SEQUENCER_MARKER_CONTENT)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn validate_sequencer_in_root(sequencer_path: &Path, root: &Path) -> Result<PathBuf, Error> {
    if !sequencer_path.is_absolute()
        || sequencer_path.components().any(|component| matches!(component, Component::ParentDir))
    {
        return Err(invalid_sequencer_path());
    }
    let sequencer_metadata =
        fs::symlink_metadata(sequencer_path).map_err(|_| invalid_sequencer_path())?;
    if !sequencer_metadata.is_dir() || sequencer_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let sequencer_path = sequencer_path.canonicalize().map_err(|_| invalid_sequencer_path())?;
    let parent = sequencer_path.parent().ok_or_else(invalid_sequencer_path)?;
    if parent != root {
        return Err(invalid_sequencer_path());
    }
    let name = sequencer_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid_sequencer_path)?;
    if !name.starts_with(SEQUENCER_DIRECTORY_PREFIX) {
        return Err(invalid_sequencer_path());
    }
    let git_directory = sequencer_path.join(SEQUENCER_GIT_DIRECTORY);
    let git_metadata =
        fs::symlink_metadata(&git_directory).map_err(|_| invalid_sequencer_path())?;
    if !git_metadata.is_dir() || git_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let marker_path = sequencer_path.join(PRIVATE_SEQUENCER_MARKER_FILE);
    let marker_metadata =
        fs::symlink_metadata(&marker_path).map_err(|_| invalid_sequencer_path())?;
    if !marker_metadata.is_file()
        || marker_metadata.file_type().is_symlink()
        || marker_metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64
    {
        return Err(invalid_sequencer_path());
    }
    let marker = fs::read_to_string(marker_path).map_err(|_| invalid_sequencer_path())?;
    if marker != SEQUENCER_MARKER_CONTENT {
        return Err(invalid_sequencer_path());
    }
    open_sequencer_repository(&sequencer_path, OPEN_SEQUENCER_OPERATION)
        .map_err(|_| invalid_sequencer_path())?;
    Ok(sequencer_path)
}

pub(crate) fn open_sequencer_repository(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository =
        Repository::open(path).map_err(|error| crate::repository::git_err(operation, error))?;
    if canonical_repository_path(&repository)? != path.join(SEQUENCER_GIT_DIRECTORY) {
        return Err(invalid_sequencer_path());
    }
    let workdir = repository.workdir().ok_or_else(invalid_sequencer_path)?;
    if workdir.canonicalize().map_err(|_| invalid_sequencer_path())? != path {
        return Err(invalid_sequencer_path());
    }
    Ok(repository)
}

fn invalid_sequencer_path() -> Error {
    Error::Validation { reason: INVALID_SEQUENCER_DIRECTORY_DETAIL.to_string() }
}

fn validate_rebase_plan(repository: &Repository, plan: &RebasePlan) -> Result<Oid, Error> {
    if plan.steps.is_empty() {
        return Err(Error::RebasePlanEmpty);
    }

    let upstream = validated_oid(&plan.upstream_oid)?;
    let head = validated_oid(&plan.head_oid)?;
    let range = commit_range(repository, upstream, head, REBASE_PARSE_STEP)?;
    let range_by_oid: HashMap<Oid, Option<&str>> =
        range.iter().map(|commit| (commit.oid, commit.subject.as_deref())).collect();
    let mut seen_oids = HashSet::new();
    let mut applied_commit_count = NO_APPLIED_COMMITS;
    for step in &plan.steps {
        let oid = validated_oid(&step.commit_oid)?;
        let Some(source_subject) = range_by_oid.get(&oid) else {
            return Err(Error::RebasePlanCommitOutsideRange { oid: oid.to_string() });
        };
        if !seen_oids.insert(oid) {
            return Err(Error::RebasePlanDuplicateCommit { oid: oid.to_string() });
        }

        validate_step_message(step, *source_subject)?;
        if requires_source_message(step.action) {
            let commit = repository
                .find_commit(oid)
                .map_err(|err| rebase_git_error(REBASE_PARSE_STEP, err))?;
            commit_message(&commit, REBASE_PARSE_STEP)?;
        }
        if matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup)
            && applied_commit_count == NO_APPLIED_COMMITS
        {
            return Err(rebase_error(REBASE_PARSE_STEP, SQUASH_POSITION_DETAIL));
        }
        if step.action != RebaseAction::Drop {
            applied_commit_count += NEXT_RANGE_POSITION;
        }
    }

    for commit in &range {
        if !seen_oids.contains(&commit.oid) {
            return Err(Error::RebasePlanMissingCommit { oid: commit.oid.to_string() });
        }
    }

    Ok(upstream)
}

pub fn rebase_availability(
    repo_path: &str,
    upstream_oid: &str,
    head_oid: &str,
) -> Result<RebaseAvailability, Error> {
    let repository = open_repository(repo_path)?;
    let upstream = validated_oid(upstream_oid)?;
    let head = validated_oid(head_oid)?;
    repository
        .find_commit(upstream)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    repository.find_commit(head).map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    repository
        .merge_base(head, upstream)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    let mut walk = crate::branch_containment::range_walk(
        &repository,
        head,
        &[upstream],
        &[],
        REBASE_AVAILABILITY_STEP,
    )?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    for oid in walk {
        let oid = oid.map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
        let commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
        if commit.parent_count() > MERGE_PARENT_THRESHOLD {
            return Ok(RebaseAvailability::BlockedByMergeCommit { merge_oid: oid.to_string() });
        }
    }
    Ok(RebaseAvailability::Available)
}

fn commit_range(
    repository: &Repository,
    upstream: Oid,
    head: Oid,
    operation: &'static str,
) -> Result<Vec<RangeCommit>, Error> {
    repository.find_commit(upstream).map_err(|err| rebase_git_error(operation, err))?;
    repository.find_commit(head).map_err(|err| rebase_git_error(operation, err))?;
    repository.merge_base(head, upstream).map_err(|err| rebase_git_error(operation, err))?;

    let mut walk =
        crate::branch_containment::range_walk(repository, head, &[upstream], &[], operation)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| rebase_git_error(operation, err))?;
    let mut range = Vec::new();
    for oid in walk {
        let oid = oid.map_err(|err| rebase_git_error(operation, err))?;
        let commit = repository.find_commit(oid).map_err(|err| rebase_git_error(operation, err))?;
        if commit.parent_count() > MERGE_PARENT_THRESHOLD {
            return Err(Error::RebaseRangeContainsMerge { merge_oid: oid.to_string() });
        }
        let subject =
            commit.summary_bytes().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        let signature = commit.author();
        let author = String::from_utf8_lossy(signature.name_bytes()).into_owned();
        let timestamp = signature.when().seconds();
        let offset_minutes = signature.when().offset_minutes();
        range.push(RangeCommit { oid, subject, author, timestamp, offset_minutes });
    }
    if range.is_empty() {
        return Err(Error::RebaseRangeEmpty);
    }
    Ok(range)
}

fn replay_plan(
    source: &Repository,
    repository: &Repository,
    session: &mut RebaseSession,
    policy: StructuralPolicy,
) -> Result<ReplayResult, ReplayFailure> {
    while session.next_step_index < session.plan.steps.len() {
        let step = session.plan.steps[session.next_step_index].clone();
        if step.action == RebaseAction::Drop {
            session.next_step_index += NEXT_RANGE_POSITION;
            write_rebase_session(repository, session)?;
            continue;
        }
        let oid = validated_oid(&step.commit_oid)?;
        let source_commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        session.phase = SessionPhase::Applying;
        session.edit_commit_oid = oid.to_string();
        write_rebase_session(repository, session)?;
        repository
            .cherrypick(&source_commit, None)
            .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        let mut index =
            repository.index().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        if index.has_conflicts()
            && policy.is_enabled()
            && let Err(error) = structural_replay::resolve_merge_conflicts(repository, &mut index)
        {
            session.phase = SessionPhase::Conflict;
            write_rebase_session(repository, session)?;
            return Err(error.into());
        }
        if index.has_conflicts() {
            session.phase = SessionPhase::Conflict;
            session.edit_commit_oid = oid.to_string();
            write_rebase_session(repository, session)?;
            return Err(ReplayFailure::Conflict {
                commit_oid: oid.to_string(),
                paths: conflict_paths(&index)?,
            });
        }
        let head = apply_index(source, repository, &step, &source_commit)?;
        checkpoint_commit(repository, session, head)?;
        if matches!(session.phase, SessionPhase::Edit) {
            return Ok(ReplayResult::Paused);
        }
    }
    let head = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    Ok(ReplayResult::Completed(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count: session.applied_step_count,
        pause: None,
    }))
}

fn increment_applied(count: u32) -> Result<u32, Error> {
    count.checked_add(1).ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, APPLIED_STEP_COUNT_DETAIL))
}

fn apply_index(
    source: &Repository,
    repository: &Repository,
    step: &RebaseStep,
    commit: &Commit<'_>,
) -> Result<Oid, Error> {
    match step.action {
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit => {
            commit_cherry_pick(source, repository, commit, step_message(step, commit)?)
        }
        RebaseAction::Squash | RebaseAction::Fixup => {
            amend_cherry_pick(repository, commit, step.action)
        }
        RebaseAction::Drop => Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL)),
    }
}

fn checkpoint_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    session.phase = SessionPhase::Committing { head_oid: head.to_string() };
    write_rebase_session(repository, session)?;
    finish_commit(repository, session, head)
}

fn finish_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let step = session
        .plan
        .steps
        .get(session.next_step_index)
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
    if matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup) {
        let previous = session
            .rewritten
            .last()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?
            .1
            .clone();
        for (_, rewritten) in &mut session.rewritten {
            if *rewritten == previous {
                *rewritten = head.to_string();
            }
        }
    }
    session.rewritten.push((step.commit_oid.clone(), head.to_string()));
    repository.set_head_detached(head).map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    repository.cleanup_state().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    session.phase =
        if step.action == RebaseAction::Edit { SessionPhase::Edit } else { SessionPhase::Replay };
    session.edit_commit_oid = step.commit_oid.clone();
    session.next_step_index += NEXT_RANGE_POSITION;
    session.applied_step_count = increment_applied(session.applied_step_count)?;
    write_rebase_session(repository, session)
}

fn amend_edit_commit(repository: &Repository) -> Result<Oid, Error> {
    let tree =
        crate::commit::staged_tree(repository, |err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = head_commit_at(repository, REBASE_AMEND_STEP)?;
    head.amend(Some(DETACHED_HEAD_REF), None, None, None, None, Some(&tree))
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))
}

fn encode_rebase_session(session: &RebaseSession) -> Result<Vec<u8>, Error> {
    let state = serde_json::to_vec(session)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if state.len() as u64 > MAX_SESSION_BYTES {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_SIZE_DETAIL));
    }
    Ok(state)
}

fn write_rebase_session(repository: &Repository, session: &RebaseSession) -> Result<(), Error> {
    let state = encode_rebase_session(session)?;
    let mut temporary = tempfile::NamedTempFile::new_in(repository.path())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .write_all(&state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .persist(rebase_session_path(repository))
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    #[cfg(unix)]
    fs::File::open(repository.path())
        .and_then(|directory| directory.sync_all())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    Ok(())
}

fn read_rebase_session(repository: &Repository) -> Result<RebaseSession, Error> {
    let state = read_bounded_regular_file(&rebase_session_path(repository), MAX_SESSION_BYTES)?;
    let mut value: serde_json::Value = serde_json::from_slice(&state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if value.get("version").and_then(serde_json::Value::as_u64)
        == Some(u64::from(LEGACY_SESSION_VERSION))
    {
        let object = value.as_object_mut().ok_or_else(invalid_recovery)?;
        if object.contains_key("aborted") {
            return Err(invalid_recovery());
        }
        object.insert("version".to_string(), serde_json::Value::from(SESSION_VERSION));
        object.insert("aborted".to_string(), serde_json::Value::Bool(false));
    }
    let mut session: RebaseSession = serde_json::from_value(value)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if session.rewritten.is_empty() && session.next_step_index > 0 && !session.publication_only {
        session.rewritten = recover_rewritten_mappings(repository, &session)?;
    }
    Ok(session)
}

fn recover_rewritten_mappings(
    repository: &Repository,
    session: &RebaseSession,
) -> Result<Vec<(String, String)>, Error> {
    let mut chain = Vec::new();
    let mut cursor = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    let upstream = validated_oid(&session.plan.upstream_oid)?;
    while cursor.id() != upstream {
        chain.push(cursor.id().to_string());
        if chain.len() > session.next_step_index {
            return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
        }
        cursor = cursor.parent(0).map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    }
    chain.reverse();
    let mut group: usize = 0;
    let mut mappings = Vec::new();
    for step in session.plan.steps.iter().take(session.next_step_index) {
        match step.action {
            RebaseAction::Drop => {}
            RebaseAction::Squash | RebaseAction::Fixup => {
                let oid = chain
                    .get(group.checked_sub(NEXT_RANGE_POSITION).ok_or_else(|| {
                        rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL)
                    })?)
                    .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
                mappings.push((step.commit_oid.clone(), oid.clone()));
            }
            RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit => {
                let oid = chain
                    .get(group)
                    .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
                mappings.push((step.commit_oid.clone(), oid.clone()));
                group += NEXT_RANGE_POSITION;
            }
        }
    }
    if group != chain.len() {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(mappings)
}

fn validate_rebase_session(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    pause: &RebasePause,
    session: &RebaseSession,
) -> Result<(), Error> {
    if session.version != SESSION_VERSION {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_VERSION_DETAIL));
    }
    if session.publication_only {
        let target = validate_publication_plan(source_repository, &session.plan)?;
        if !matches!(&session.phase, SessionPhase::Complete { head_oid }
            if *head_oid == target.to_string())
            && !matches!(session.phase, SessionPhase::Replay)
        {
            return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
        }
    } else {
        validate_rebase_plan(source_repository, &session.plan)?;
    }
    if canonical_repository_path(source_repository)? != session.source_git_dir {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_REPOSITORY_DETAIL));
    }
    let applied = session
        .plan
        .steps
        .iter()
        .take(session.next_step_index)
        .filter(|step| step.action != RebaseAction::Drop)
        .count();
    if session.next_step_index > session.plan.steps.len()
        || rebase_step_index(applied)? != session.applied_step_count
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    match &session.phase {
        SessionPhase::Conflict | SessionPhase::Applying | SessionPhase::Committing { .. } => {
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if step.commit_oid != session.edit_commit_oid || step.action == RebaseAction::Drop {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Complete { head_oid } => {
            if session.next_step_index != session.plan.steps.len()
                || sequencer_repository
                    .refname_to_id(DETACHED_HEAD_REF)
                    .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
                    != validated_oid(head_oid)?
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Edit => {
            let previous = session
                .next_step_index
                .checked_sub(NEXT_RANGE_POSITION)
                .and_then(|position| session.plan.steps.get(position))
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if previous.action != RebaseAction::Edit
                || previous.commit_oid != session.edit_commit_oid
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Replay => {}
    }
    let next_step_index = usize::try_from(pause.next_step_index)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    validated_oid(&pause.edit_commit_oid)?;
    if !session.publication_only && matches!(session.phase, SessionPhase::Complete { .. }) {
        let position = session
            .plan
            .steps
            .iter()
            .position(|step| step.commit_oid == pause.edit_commit_oid)
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
        if next_step_index <= session.next_step_index
            && (next_step_index == position || next_step_index == position + NEXT_RANGE_POSITION)
        {
            return Ok(());
        }
    }
    if next_step_index != session.next_step_index
        || pause.edit_commit_oid != session.edit_commit_oid
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(())
}

fn rebase_session_path(repository: &Repository) -> PathBuf {
    repository.path().join(REBASE_SESSION_FILE)
}

fn canonical_repository_path(repository: &Repository) -> Result<PathBuf, Error> {
    repository
        .path()
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn sequencer_root(source: &Repository) -> Result<PathBuf, Error> {
    Ok(canonical_repository_path(source)?.join(SEQUENCER_ROOT_DIRECTORY))
}

fn validate_sequencer_path(source: &Repository, value: &str) -> Result<PathBuf, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    if path.parent() != Some(root.as_path()) {
        return Err(rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{EARLIER_LOCATION_DETAIL}: {value}"),
        ));
    }
    validate_recovery_directory(&root)?;
    validate_sequencer_in_root(path, &root).map_err(|error| preserved_sequencer_error(error, value))
}

fn path_to_str(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))
}

fn path_to_string(path: &Path) -> Result<String, Error> {
    Ok(path_to_str(path)?.to_string())
}

fn rebase_step_index(value: usize) -> Result<u32, Error> {
    u32::try_from(value).map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

fn conflict_paths(index: &git2::Index) -> Result<Vec<String>, Error> {
    let paths: Vec<_> = conflicted_index_paths(index, REBASE_CHERRY_PICK_STEP)
        .map_err(|error| match error {
            ConflictPathsError::Git { detail, .. } => rebase_error(REBASE_CHERRY_PICK_STEP, detail),
            ConflictPathsError::NonUtf8(error) => {
                rebase_error(REBASE_CHERRY_PICK_STEP, error.to_string())
            }
        })?
        .into_iter()
        .collect();
    if paths.is_empty() {
        return Err(rebase_error(REBASE_CHERRY_PICK_STEP, CONFLICT_PATH_DETAIL));
    }
    Ok(paths)
}

fn source_branch(repository: &Repository) -> Result<String, Error> {
    let head = repository.head().map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if !head.is_branch() {
        return Err(rebase_error(REBASE_CAS_STEP, DETACHED_HEAD_DETAIL));
    }
    head.name().map(str::to_string).map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))
}

fn configured_rebase_hook(repository: &Repository, name: &str) -> Result<Option<PathBuf>, Error> {
    let config =
        repository.config().map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    let directory = match crate::git_environment::optional_config(
        config.get_path(crate::git_environment::HOOKS_PATH_CONFIG),
        REBASE_EXECUTE_STEP,
    )? {
        Some(path) if path.is_absolute() => path,
        Some(path) => repository
            .workdir()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, DETACHED_HEAD_DETAIL))?
            .join(path),
        None => repository.commondir().join(DEFAULT_HOOKS_DIRECTORY),
    };
    let hook = directory.join(name);
    #[cfg(unix)]
    match rustix::fs::access(&hook, Access::EXEC_OK) {
        Ok(()) => Ok(Some(hook)),
        Err(Errno::NOENT | Errno::ACCESS) => Ok(None),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    #[cfg(not(unix))]
    match fs::metadata(&hook) {
        Ok(metadata) if metadata.is_file() => Ok(Some(hook)),
        Ok(_) => {
            Err(rebase_error(REBASE_EXECUTE_STEP, format!("{} is not a file", hook.display())))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
}

fn rebase_hook_command(
    repository: &Repository,
    hook: PathBuf,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let workdir = repository
        .workdir()
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, DETACHED_HEAD_DETAIL))?;
    let mut command = Command::new(hook);
    command.current_dir(workdir);
    select_repository_location(&mut command, repository, environment)?;
    Ok(command)
}

fn run_pre_rebase_hook(
    repository: &Repository,
    upstream: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let Some(hook) = configured_rebase_hook(repository, PRE_REBASE_HOOK)? else {
        return Ok(());
    };
    let status = rebase_hook_command(repository, hook, environment)?
        .arg(upstream)
        .stdin(Stdio::null())
        .status()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, PRE_REBASE_REFUSED_DETAIL))?;
    if !status.success() {
        return Err(rebase_error(REBASE_EXECUTE_STEP, PRE_REBASE_REFUSED_DETAIL));
    }
    Ok(())
}

fn run_post_rewrite_hook(
    repository: &Repository,
    rewritten: &[(String, String)],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let Some(hook) = configured_rebase_hook(repository, POST_REWRITE_HOOK)? else {
        return Ok(());
    };
    let mut command = rebase_hook_command(repository, hook, environment)?;
    let mut child = command
        .arg(POST_REWRITE_ACTION)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, POST_REWRITE_FAILED_DETAIL))?;
    let input = child
        .stdin
        .take()
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, POST_REWRITE_FAILED_DETAIL))?;
    let mut input = input;
    let mut write_error = None;
    for (old, new) in rewritten {
        match writeln!(input, "{old} {new}") {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => break,
            Err(error) => {
                write_error = Some(error);
                break;
            }
        }
    }
    drop(input);
    let _status =
        child.wait().map_err(|_| rebase_error(REBASE_EXECUTE_STEP, POST_REWRITE_FAILED_DETAIL))?;
    if let Some(error) = write_error {
        return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string()));
    }
    Ok(())
}

fn validate_source_tip(repository: &Repository, branch: &str, expected: Oid) -> Result<(), Error> {
    if source_branch(repository)? != branch
        || repository.refname_to_id(branch).map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?
            != expected
    {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL));
    }
    Ok(())
}

pub(crate) fn source_has_pending_changes(repository: &Repository) -> Result<bool, git2::Error> {
    let mut options = git2::StatusOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let statuses = repository.statuses(Some(&mut options))?;
    Ok(!statuses.is_empty())
}

fn dirty_source_detail(source: &Repository) -> Result<String, Error> {
    let paths = crate::status::dirty_workdir_paths(source, false, true)?
        .into_iter()
        .map(|path| {
            String::from_utf8(path)
                .map_err(|error| rebase_error(REBASE_CHECKOUT_STEP, error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(crate::sequence_state::recovery_paths_detail(DIRTY_SOURCE_DETAIL.to_owned(), &paths))
}

fn require_clean_source(repository: &Repository) -> Result<(), Error> {
    if source_has_pending_changes(repository)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?
        || repository_operation_in_progress(repository)?
    {
        return Err(rebase_error(REBASE_CHECKOUT_STEP, dirty_source_detail(repository)?));
    }
    Ok(())
}

fn checkout_matches(repository: &Repository, tree: &git2::Tree<'_>) -> Result<bool, Error> {
    let mut options = git2::DiffOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let index_diff = repository
        .diff_tree_to_index(Some(tree), None, None)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let workdir_diff = repository
        .diff_index_to_workdir(None, Some(&mut options))
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    Ok(index_diff.deltas().len() == 0 && workdir_diff.deltas().len() == 0)
}

fn recovery_ref(repository: &Repository, suffix: &str) -> Result<String, Error> {
    sequencer_recovery_ref(repository.workdir().ok_or_else(invalid_sequencer_path)?, suffix)
}

fn sequencer_recovery_ref(directory: &Path, suffix: &str) -> Result<String, Error> {
    let name =
        directory.file_name().and_then(|name| name.to_str()).ok_or_else(invalid_sequencer_path)?;
    Ok(format!("{RECOVERY_REF_PREFIX}/{name}/{suffix}"))
}

fn remove_recovery_refs(
    source: &Repository,
    sequencer: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    for suffix in RECOVERY_REF_SUFFIXES {
        let name = sequencer_recovery_ref(sequencer, suffix)?;
        match source.find_reference(&name) {
            Ok(reference) => {
                crate::ref_transaction::delete_reference(source, &reference, environment)?
            }
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(rebase_git_error(REBASE_EXECUTE_STEP, error)),
        }
    }
    Ok(())
}

fn persist_rebase_result(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), SessionFailure> {
    let expected = validated_oid(&session.plan.head_oid)?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL).into());
    }
    let mut transaction = transaction(source_repository, environment, REBASE_CAS_STEP)?;
    transaction.lock_ref(DETACHED_HEAD_REF)?;
    transaction.lock_ref(&session.source_branch)?;
    if source_branch(source_repository)? != session.source_branch {
        return Err(rebase_error(REBASE_CAS_STEP, SOURCE_CHANGED_DETAIL).into());
    }
    let result_ref = recovery_ref(sequencer_repository, RECOVERY_NEW_SUFFIX)?;
    let original_ref = recovery_ref(sequencer_repository, RECOVERY_OLD_SUFFIX)?;
    let recovering = match source_repository.find_reference(&result_ref) {
        Ok(reference) => {
            if reference.target() != Some(head)
                || source_repository
                    .refname_to_id(&original_ref)
                    .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?
                    != expected
            {
                return Err(rebase_error(REBASE_CAS_STEP, SESSION_MISMATCH_DETAIL).into());
            }
            true
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(rebase_git_error(REBASE_CAS_STEP, error).into()),
    };
    let already_checked_out = if recovering {
        let tree = source_repository
            .find_commit(head)
            .and_then(|commit| commit.tree())
            .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
        checkout_matches(source_repository, &tree)?
    } else {
        false
    };
    let actual = source_repository
        .refname_to_id(&session.source_branch)
        .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
    if recovering && actual == head && already_checked_out {
        return require_clean_source(source_repository).map_err(Into::into);
    }
    validate_source_tip(source_repository, &session.source_branch, expected)?;
    if !already_checked_out {
        require_clean_source(source_repository)?;
    }
    let source_objects =
        source_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    let sequencer_objects =
        sequencer_repository.odb().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    persist_commit(&source_objects, &sequencer_objects, sequencer_repository, head)?;
    let result_commit = source_repository
        .find_commit(head)
        .map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let result_tree =
        result_commit.tree().map_err(|err| rebase_git_error(REBASE_CHECKOUT_STEP, err))?;
    let reflog_message = session.effective_reflog_message();
    std::ffi::CString::new(reflog_message)
        .map_err(|_| rebase_error(REBASE_CAS_STEP, INVALID_REFLOG_MESSAGE_DETAIL))?;
    transaction.set_target(
        &session.source_branch,
        head,
        Some(&result_commit.committer()),
        reflog_message,
    )?;
    let transaction = match transaction.prepare() {
        Ok(transaction) => transaction,
        Err(error) if already_checked_out => return Err(error.into()),
        Err(error) => {
            return rollback_checkout_failure(
                source_repository,
                sequencer_repository,
                session,
                error,
                environment,
            );
        }
    };
    let checked_out = (|| {
        for (name, oid) in [(&original_ref, expected), (&result_ref, head)] {
            source_repository
                .reference(name, oid, true, REBASE_RECOVERY_REFLOG)
                .map_err(|err| rebase_git_error(REBASE_CAS_STEP, err))?;
        }
        if !already_checked_out {
            require_unlocked_index(source_repository)?;
            checkout_rebase_tree(
                source_repository,
                &result_tree,
                None,
                session.publication_only,
                false,
            )?;
        }
        if checkout_matches(source_repository, &result_tree)? {
            Ok(())
        } else {
            Err(rebase_error(REBASE_CHECKOUT_STEP, dirty_source_detail(source_repository)?))
        }
    })();
    if let Err(error) = checked_out {
        return rollback_checkout_failure(
            source_repository,
            sequencer_repository,
            session,
            transaction.abort(error),
            environment,
        );
    }
    transaction.finish()?;
    validate_source_tip(source_repository, &session.source_branch, head)?;
    require_clean_source(source_repository).map_err(Into::into)
}

fn require_unlocked_index(source: &Repository) -> Result<(), Error> {
    if path_is_missing(&source.path().join(SOURCE_INDEX_LOCK))? {
        Ok(())
    } else {
        Err(rebase_error(REBASE_CHECKOUT_STEP, SOURCE_INDEX_LOCK_DETAIL))
    }
}

fn restore_original_checkout(
    source: &Repository,
    session: &RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let original = validated_oid(&session.plan.head_oid)?;
    let mut transaction =
        transaction(source, GitEnvironmentPolicy::ScrubInherited, REBASE_CAS_STEP)?;
    transaction.lock_ref(DETACHED_HEAD_REF)?;
    transaction.lock_ref(&session.source_branch)?;
    validate_source_tip(source, &session.source_branch, original)?;
    let tree = |oid| {
        source
            .find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))
    };
    let original = tree(original)?;
    if checkout_matches(source, &original)? {
        return Ok(());
    }
    require_unlocked_index(source)?;
    let head = tree(head)?;
    require_no_staged_changes(source, &head, &original)?;
    checkout_rebase_tree(source, &original, Some(&head), true, false)
}

fn require_no_staged_changes(
    source: &Repository,
    head: &git2::Tree<'_>,
    original: &git2::Tree<'_>,
) -> Result<(), Error> {
    let failed = |error| rebase_git_error(REBASE_CHECKOUT_STEP, error);
    let mut options = git2::DiffOptions::new();
    options.include_typechange(true);
    let diff =
        source.diff_tree_to_tree(Some(head), Some(original), Some(&mut options)).map_err(failed)?;
    let index = source.index().map_err(failed)?;
    let mut blockers = crate::conflicts::conflict_paths(REBASE_CHECKOUT_STEP, &index)?
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    for delta in diff.deltas() {
        let files = [delta.old_file(), delta.new_file()];
        let path = files[1]
            .path()
            .ok_or_else(|| rebase_error(REBASE_CHECKOUT_STEP, DIRTY_SOURCE_DETAIL))?;
        let staged = index.get_path(path, 0).map(|entry| (entry.id, entry.mode));
        if !files
            .iter()
            .any(|file| staged == file.exists().then(|| (file.id(), u32::from(file.mode()))))
        {
            let path = path
                .to_str()
                .ok_or_else(|| rebase_error(REBASE_CHECKOUT_STEP, NON_UTF8_PATH_DETAIL))?;
            blockers.insert(path.to_owned());
        }
    }
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(rebase_error(
            REBASE_CHECKOUT_STEP,
            crate::sequence_state::recovery_paths_detail(
                DIRTY_SOURCE_DETAIL.to_owned(),
                &blockers.into_iter().collect::<Vec<_>>(),
            ),
        ))
    }
}

fn rollback_checkout_failure(
    source: &Repository,
    sequencer: &Repository,
    session: &mut RebaseSession,
    error: Error,
    environment: GitEnvironmentPolicy,
) -> Result<(), SessionFailure> {
    let cleanup = (|| {
        let path = sequencer.workdir().ok_or_else(invalid_sequencer_path)?;
        session.phase = SessionPhase::Replay;
        write_rebase_session(sequencer, session)?;
        remove_recovery_refs(source, path, environment)
    })();
    Err(match cleanup {
        Ok(()) => SessionFailure::SafeRefusal(error),
        Err(cleanup) => {
            SessionFailure::Retained(crate::worktrees::with_rollback(error, Err(cleanup)))
        }
    })
}

fn preflight_rebase_checkout(
    source: &Repository,
    sequencer: &Repository,
    session: &RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let mut present = 0;
    for suffix in RECOVERY_REF_SUFFIXES {
        let reference = recovery_ref(sequencer, suffix)?;
        match source.find_reference(&reference) {
            Ok(_) => present += 1,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(rebase_git_error(REBASE_CHECKOUT_STEP, error)),
        }
    }
    if present == RECOVERY_REF_SUFFIXES.len() {
        return Ok(());
    }
    let source_objects =
        source.odb().map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    let sequencer_objects =
        sequencer.odb().map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    persist_commit(&source_objects, &sequencer_objects, sequencer, head)?;
    let tree = source
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(|error| rebase_git_error(REBASE_CHECKOUT_STEP, error))?;
    checkout_rebase_tree(source, &tree, None, session.publication_only, true)
}

pub(crate) fn checkout_rebase_tree(
    source: &Repository,
    tree: &git2::Tree<'_>,
    baseline: Option<&git2::Tree<'_>>,
    publication_only: bool,
    dry_run: bool,
) -> Result<(), Error> {
    let mut conflicting_paths = Vec::new();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.safe().notify_on(git2::CheckoutNotificationType::CONFLICT);
    if let Some(baseline) = baseline {
        checkout.baseline(baseline);
    }
    if publication_only {
        checkout.overwrite_ignored(false);
    }
    if dry_run {
        checkout.dry_run().update_index(false);
    }
    checkout.notify(|_, path, _, _, _| {
        if let Some(path) = path {
            conflicting_paths.push(path.to_path_buf());
        }
        true
    });
    let result = require_unfiltered_checkout(source, Some(tree.as_object()), None, &checkout)?
        .checkout_tree(tree.as_object(), Some(&mut checkout));
    drop(checkout);
    result.map_err(|error| {
        if conflicting_paths.is_empty() {
            rebase_git_error(REBASE_CHECKOUT_STEP, error)
        } else {
            checkout_collision_error(
                REBASE_CHECKOUT_STEP,
                format!("{OVERWRITE_DETAIL}: {conflicting_paths:?}"),
            )
        }
    })
}

fn persist_commit(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    sequencer_repository: &Repository,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let commit = sequencer_repository
        .find_commit(oid)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    persist_tree(source_objects, sequencer_objects, sequencer_repository, commit.tree_id())?;
    for parent_oid in commit.parent_ids() {
        persist_commit(source_objects, sequencer_objects, sequencer_repository, parent_oid)?;
    }
    persist_object(source_objects, sequencer_objects, oid)
}

fn persist_tree(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    sequencer_repository: &Repository,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let tree = sequencer_repository
        .find_tree(oid)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    for entry in &tree {
        match entry.kind() {
            Some(git2::ObjectType::Tree) => {
                persist_tree(source_objects, sequencer_objects, sequencer_repository, entry.id())?;
            }
            Some(git2::ObjectType::Blob) => {
                persist_object(source_objects, sequencer_objects, entry.id())?;
            }
            _ => {}
        }
    }
    persist_object(source_objects, sequencer_objects, oid)
}

fn persist_object(
    source_objects: &git2::Odb,
    sequencer_objects: &git2::Odb,
    oid: Oid,
) -> Result<(), Error> {
    if source_objects.exists(oid) {
        return Ok(());
    }
    let object =
        sequencer_objects.read(oid).map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    let written_oid = source_objects
        .write(object.kind(), object.data())
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    if written_oid != oid {
        return Err(rebase_error(REBASE_EXECUTE_STEP, DURABLE_OBJECT_DETAIL));
    }
    Ok(())
}

fn commit_cherry_pick(
    source: &Repository,
    repository: &Repository,
    source_commit: &Commit<'_>,
    message: &str,
) -> Result<Oid, Error> {
    let tree = crate::commit::staged_tree(repository, |err| {
        rebase_git_error(REBASE_CHERRY_PICK_STEP, err)
    })?;
    let parent = head_commit_at(repository, REBASE_CHERRY_PICK_STEP)?;
    let committer = source
        .committer_from_env()
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    repository
        .commit(None, &source_commit.author(), &committer, message, &tree, &[&parent])
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))
}

fn amend_cherry_pick(
    repository: &Repository,
    source_commit: &Commit<'_>,
    action: RebaseAction,
) -> Result<Oid, Error> {
    let tree =
        crate::commit::staged_tree(repository, |err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = head_commit_at(repository, REBASE_AMEND_STEP)?;
    let message = match action {
        RebaseAction::Squash => {
            let previous = commit_message(&head, REBASE_AMEND_STEP)?;
            let source = commit_message(source_commit, REBASE_AMEND_STEP)?;
            format!("{previous}{SQUASH_MESSAGE_SEPARATOR}{source}")
        }
        RebaseAction::Fixup => commit_message(&head, REBASE_AMEND_STEP)?.to_string(),
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit | RebaseAction::Drop => {
            return Err(rebase_error(REBASE_AMEND_STEP, SQUASH_POSITION_DETAIL));
        }
    };
    head.amend(None, None, None, None, Some(&message), Some(&tree))
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))
}

fn validate_step_message(step: &RebaseStep, source_subject: Option<&str>) -> Result<(), Error> {
    if let Some(message) = step.message.as_deref()
        && message.contains('\0')
    {
        return Err(Error::Validation {
            reason: "rebase message must not contain NUL".to_string(),
        });
    }
    match step.action {
        RebaseAction::Reword => {
            let message = step
                .message
                .as_deref()
                .ok_or_else(|| rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL))?;
            if message.is_empty() {
                return Err(rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL));
            }
        }
        RebaseAction::Pick
        | RebaseAction::Edit
        | RebaseAction::Squash
        | RebaseAction::Fixup
        | RebaseAction::Drop => {
            if step.message.is_some() && step.message.as_deref() != source_subject {
                return Err(rebase_error(REBASE_PARSE_STEP, UNEXPECTED_MESSAGE_DETAIL));
            }
        }
    }
    Ok(())
}

fn requires_source_message(action: RebaseAction) -> bool {
    matches!(action, RebaseAction::Pick | RebaseAction::Edit | RebaseAction::Squash)
}

fn step_message<'a>(step: &'a RebaseStep, source_commit: &'a Commit<'_>) -> Result<&'a str, Error> {
    match step.action {
        RebaseAction::Reword => step
            .message
            .as_deref()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, REWORD_MESSAGE_DETAIL)),
        RebaseAction::Pick | RebaseAction::Edit => {
            commit_message(source_commit, REBASE_EXECUTE_STEP)
        }
        RebaseAction::Squash | RebaseAction::Fixup | RebaseAction::Drop => {
            Err(rebase_error(REBASE_EXECUTE_STEP, SQUASH_POSITION_DETAIL))
        }
    }
}

fn commit_message<'a>(commit: &'a Commit<'_>, operation: &'static str) -> Result<&'a str, Error> {
    commit.message().map_err(|_| rebase_error(operation, COMMIT_MESSAGE_DETAIL))
}

fn head_commit_at<'repo>(
    repository: &'repo Repository,
    operation: &'static str,
) -> Result<Commit<'repo>, Error> {
    repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|err| rebase_git_error(operation, err))
}

fn rebase_git_error(operation: &'static str, error: git2::Error) -> Error {
    rebase_error(operation, error.message().to_string())
}

fn rebase_error(operation: &'static str, detail: impl Into<String>) -> Error {
    Error::Rebase { step: operation.to_string(), detail: detail.into(), cause: RebaseCause::Other }
}

pub(crate) fn checkout_collision_error(
    operation: &'static str,
    detail: impl Into<String>,
) -> Error {
    Error::Rebase {
        step: operation.to_string(),
        detail: detail.into(),
        cause: RebaseCause::CheckoutCollision,
    }
}

#[cfg(test)]
#[path = "../tests/unit/rebase_session_lock.rs"]
mod session_lock_tests;

#[cfg(test)]
#[path = "../tests/unit/rebase_publication.rs"]
mod publication_tests;
