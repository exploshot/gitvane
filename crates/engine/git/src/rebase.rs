pub(crate) use publication::source_has_pending_changes;
use publication::{
    conflict_paths, path_to_str, path_to_string, persist_rebase_result, preflight_rebase_checkout,
    rebase_step_index, remove_recovery_refs, require_clean_source, restore_original_checkout,
    run_post_rewrite_hook, run_pre_rebase_hook, sequencer_recovery_ref, source_branch,
    validate_source_tip,
};
#[cfg(unix)]
pub use recovery::verify_retained_rebase_sequencer_directory;
pub use recovery::{abort_rebase, cleanup_rebase_session, list_rebase_recoveries};
use recovery::{
    complete_recovery_registration, ensure_no_active_rebase, finish_completed_session,
    invalid_recovery, is_pending_registration, journal_record, lock_session, path_is_missing,
    preserved_sequencer_error, read_bounded_regular_file, read_recovery_registration,
    reclaim_recovery_journal, recovery_directory, register_recovery, registration_name,
    release_session, remove_journal_entry, remove_sequencer_directory, retained_recovery,
    sync_recovery_directory, validate_recovery_directory,
};
pub(crate) use recovery::{ensure_no_active_rebase_in, rebase_recovery_metadata_roots};
pub use replay::rebase_availability;
use replay::{
    amend_edit_commit, apply_index, checkpoint_commit, commit_range, encode_rebase_session,
    finish_commit, head_commit_at, read_rebase_session, replay_plan, require_no_unstaged_edits,
    require_nothing_to_lose, validate_rebase_plan, validate_rebase_session,
    validate_sequencer_path, write_rebase_session,
};
use sequencer::canonical_repository_path;
pub use sequencer::is_retained_rebase_sequencer_path;
use sequencer::sequencer_root;
#[cfg(unix)]
pub use sequencer::verify_retained_rebase_sequencer_identity;
use sequencer::{discard_sequencer, invalid_sequencer_path, validate_sequencer_in_root};
pub(crate) use sequencer::{open_sequencer_repository, private_clone_source, source_cleans};
#[cfg(unix)]
use sequencer::{sequencer_identities, sequencer_identity, unregister_sequencer_identity};

mod publication;
mod recovery;
mod replay;
mod sequencer;

use crate::checkout_filters::guarded_checkout;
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
};

use git2::{Commit, Oid, Repository, Sort};
use shared_errors::{Error, RebaseCause};
use shared_types::{
    RebaseAction, RebaseAvailability, RebaseExecution, RebasePause, RebasePlan, RebaseRecovery,
    RebaseRecoveryEntry, RebaseRecoveryListing, RebaseRecoveryPhase, RebaseRecoveryUnavailable,
    RebaseRecoveryUnavailableReason, RebaseStep,
};

use crate::{
    StructuralPolicy,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    git_environment::GitEnvironmentPolicy,
    native_rebase::native_rebase_state,
    repository::open_repository,
    sequence_state::repository_operation_in_progress,
    structural_replay,
    validation::validated_oid,
};

const DETACHED_HEAD_REF: &str = "HEAD";
const REBASE_BUILD_STEP: &str = "build_plan";
const FOLD_PREFIXES: [(&str, RebaseAction); 2] =
    [("fixup! ", RebaseAction::Fixup), ("squash! ", RebaseAction::Squash)];
const MIN_FOLD_OID_LENGTH: usize = 4;
const REBASE_PARSE_STEP: &str = "parse_plan";
const REBASE_EXECUTE_STEP: &str = "execute_plan";
const REBASE_CHERRY_PICK_STEP: &str = "cherry_pick";
const REBASE_AMEND_STEP: &str = "amend";
const SEQUENCER_DIRECTORY_PREFIX: &str = "ngg-rebase-sequencer-";
const REBASE_SESSION_FILE: &str = "ngg-rebase-session.json";
const SEQUENCER_GIT_DIRECTORY: &str = ".git";
const PRIVATE_SEQUENCER_MARKER_FILE: &str = ".git/.ngg-rebase-sequencer";
const INHERITED_SETTINGS: &str = "^(filter\\..*|core\\.attributesfile)$";
const INFO_ATTRIBUTES_FILE: &str = "info/attributes";
const ORIGIN_REMOTE: &str = "origin";
const UNSTAGED_EDITS_DETAIL: &str = "stage or undo these edits first";
const STAGED_EDITS_DETAIL: &str =
    "changes were staged after the step was interrupted, undo them first";
const SEQUENCER_MARKER_CONTENT: &str = "ngg-rebase-sequencer-v1";
const SOURCE_CHANGED_DETAIL: &str = "the source branch or tip changed during rebase";
const SESSION_VERSION: u32 = 2;
const SEQUENCER_ROOT_DIRECTORY: &str = "ngg-rebase-sequencers";
const EARLIER_LOCATION_DETAIL: &str = "earlier temporary session or different repository location requires explicit migration; retained files and journal were not modified";
const MAX_RECOVERY_SESSIONS: usize = 64;
const MAX_SESSION_BYTES: u64 = 4 * 1024 * 1024;
const SESSION_PROGRESS_RESERVE_BYTES: u64 = 256;
const SESSION_SIZE_DETAIL: &str = "rebase session exceeds its recovery storage budget";
const SESSION_OPERATION_LOCK: &str = "ngg-rebase-operation.lock";
const OPEN_SEQUENCER_OPERATION: &str = "open_sequencer";
const ABORTED_DETAIL: &str =
    "rebase was aborted; sequencer edits are retained and the source branch was not moved";
const RECOVERY_LIMIT_DETAIL: &str = "retained rebase recovery limit reached";
const MAX_PENDING_RECOVERY_ENTRIES: usize = MAX_RECOVERY_SESSIONS;
const INTERRUPTED_PICK_DETAIL: &str =
    "interrupted cherry-pick requires inspection of retained sequencer";
const RETAINED_SEQUENCER_HINT: &str = "retained sequencer";
const SESSION_MISMATCH_DETAIL: &str = "rebase pause does not match its session";
const REBASE_CAS_STEP: &str = "compare_and_swap";
const REBASE_REFLOG: &str = "rebase (finish): apply sequencer result";
const LEGACY_REBASE_REFLOG: &str = "rebase: apply sequencer result [NGG-50]";
const PULL_FAST_FORWARD_REFLOG: &str = "pull: Fast-forward";
pub(crate) const RECOVERY_REF_PREFIX: &str = "refs/ngg/rebase";
const RECOVERY_OLD_SUFFIX: &str = "original";
const RECOVERY_NEW_SUFFIX: &str = "result";
const NON_UTF8_PATH_DETAIL: &str = "the repository git directory must be valid UTF-8";
#[cfg(unix)]
const SEQUENCER_RANDOM_BYTES: usize = 16;
#[cfg(unix)]
const SEQUENCER_TOKEN_FILE: &str = ".ngg-creation-token";
#[cfg(unix)]
const SEQUENCER_IDENTITY_REGISTRY_DETAIL: &str =
    "the retained sequencer identity registry is unavailable";

pub(crate) const MERGE_PARENT_THRESHOLD: usize = 1;
const INITIAL_APPLIED_STEP_COUNT: u32 = 0;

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
    crate::partial_history::require_common_history(&repository, upstream, head)?;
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

pub fn autosquash_rebase_plan(plan: RebasePlan) -> RebasePlan {
    let RebasePlan { upstream_oid, head_oid, steps } = plan;
    let mut groups: Vec<Vec<RebaseStep>> = Vec::with_capacity(steps.len());
    for mut step in steps {
        let marked = step.message.as_deref().and_then(fold_target);
        let target = marked
            .and_then(|(action, wanted)| fold_group(&groups, wanted).map(|group| (action, group)));
        match target {
            Some((action, group)) => {
                step.action = action;
                groups[group].push(step);
            }
            None => groups.push(vec![step]),
        }
    }
    RebasePlan { upstream_oid, head_oid, steps: groups.into_iter().flatten().collect() }
}

fn fold_target(subject: &str) -> Option<(RebaseAction, &str)> {
    let (action, mut wanted) = FOLD_PREFIXES
        .iter()
        .find_map(|(prefix, action)| subject.strip_prefix(prefix).map(|rest| (*action, rest)))?;
    while let Some(rest) = FOLD_PREFIXES.iter().find_map(|(prefix, _)| wanted.strip_prefix(prefix))
    {
        wanted = rest;
    }
    Some((action, wanted))
}

fn fold_group(groups: &[Vec<RebaseStep>], wanted: &str) -> Option<usize> {
    let find = |matches: &dyn Fn(&RebaseStep) -> bool| {
        groups.iter().position(|group| group.first().is_some_and(matches))
    };
    let named =
        wanted.len() >= MIN_FOLD_OID_LENGTH && wanted.bytes().all(|b| b.is_ascii_hexdigit());
    find(&|head| head.message.as_deref() == Some(wanted))
        .or_else(|| find(&|head| named && head.commit_oid.starts_with(wanted)))
        .or_else(|| {
            find(&|head| head.message.as_deref().is_some_and(|subject| subject.starts_with(wanted)))
        })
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
            require_no_unstaged_edits(&repository)?;
            let previous = session
                .rewritten
                .last()
                .filter(|entry| entry.0.as_str() == session.edit_commit_oid.as_str())
                .ok_or_else(|| rebase_error(REBASE_AMEND_STEP, SESSION_MISMATCH_DETAIL))?
                .1
                .clone();
            let amended = amend_edit_commit(source, &repository, environment)?.to_string();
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
                structural_replay::resolve_untouched_merge_conflicts(&repository, &mut index)?;
            }
            if index.has_conflicts() {
                return Err(Error::RebaseConflict {
                    commit_oid: session.edit_commit_oid.clone(),
                    paths: conflict_paths(&index)?,
                    sequencer_path: path,
                });
            }
            require_no_unstaged_edits(&repository)?;
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            let commit = repository
                .find_commit(validated_oid(&step.commit_oid)?)
                .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
            let head = apply_index(source, &repository, environment, step, &commit)?;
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
            require_nothing_to_lose(&repository, head)?;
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
            conflicted_commit_count: 0,
            pause: None,
        }),
        SessionPhase::Replay if session.publication_only => {
            ReplayResult::Completed(RebaseExecution {
                sequencer_head_oid: session.plan.upstream_oid.clone(),
                applied_step_count: session.applied_step_count,
                conflicted_commit_count: 0,
                pause: None,
            })
        }
        _ => match replay_plan(source, repository, environment, session, policy) {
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
        Error::Commit { detail, cause } => Error::Commit {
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
        conflicted_commit_count: 0,
        pause: Some(RebasePause {
            sequencer_path: path_to_string(path)?,
            edit_commit_oid: session.edit_commit_oid.clone(),
            next_step_index: rebase_step_index(session.next_step_index)?,
        }),
    })
}

enum RecoveryRecord {
    Valid { path: PathBuf, registration: RecoveryRegistration },
    Completed { path: PathBuf, registration: RecoveryRegistration },
    Invalid { path: PathBuf, error: Error },
}

struct SessionOperationLock {
    file: fs::File,
    released: bool,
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

fn recovery_ref(repository: &Repository, suffix: &str) -> Result<String, Error> {
    sequencer_recovery_ref(repository.workdir().ok_or_else(invalid_sequencer_path)?, suffix)
}
