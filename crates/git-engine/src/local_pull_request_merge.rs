use crate::ref_transaction::transaction;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, Oid, Repository, StatusOptions};
use shared_errors::Error;
pub use shared_types::LocalCheckVerdict;

use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, commit_index,
};
use crate::external_filter::filtered_statuses;
use crate::git_environment::GitEnvironmentPolicy;
use crate::local_pull_request::LOCAL_PULL_REQUEST_REF_PREFIX;
use crate::local_pull_request::{
    LocalPullRequestCorruption, LocalPullRequestForMerge, MarkLocalPullRequestMergedOutcome,
    local_pull_request_for_merge, prepare_local_pull_request_merge,
};
use crate::merge::index_from_tree_merge;
use crate::open_change::OpenChange;
use crate::operation_state::MergeState;
use crate::programs::hooks::{HookCall, HookName, HookOutcome, run_hook};
use crate::repository::{git_err, observed_ref_target, open_repository};
use crate::structural_replay;
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, merge_trees};
use crate::validation::{canonical_oid, local_branch_name_is_valid};
use crate::worktrees::WorktreePlacement;
use crate::worktrees::add_detached_worktree;
use crate::{LocalPullRequestId, LocalPullRequestState, list_worktrees};
use crate::{branch_integration::short_branch_name, ref_prefixes::LOCAL_BRANCH_REF_PREFIX};

pub const MAX_LOCAL_MERGE_CONFLICT_PATHS: usize = 256;
pub const MAX_LOCAL_MERGE_CONFLICT_PATH_BYTES: usize = 4096;
pub const MAX_LOCAL_MERGE_FAILED_CHECKS: usize = 256;
pub const MAX_LOCAL_MERGE_INDEX_ENTRIES: usize = 200_000;
pub const MAX_LOCAL_MERGE_CHECK_NAME_BYTES: usize = 1024;
pub const MAX_LOCAL_MERGE_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES: usize = 1024;
pub const MAX_LOCAL_MERGE_WORKTREES: usize = 1024;
pub const MAX_LOCAL_MERGE_WORKTREE_STATUS_ENTRIES: usize = 200_000;

const UPDATE_MERGE_REFS: &str = "update_local_merge_refs";
const REF_CHANGED: &str = "local merge reference changed while locked";
const MERGE_REFLOG_MESSAGE: &str = "GitVane local pull request merge";
const COMMIT_LOCAL_MERGE_OPERATION: &str = "commit_local_merge";
const MERGE_COMMIT_PREFIX: &str = "Merge local pull request";
const TARGET_EMPTY: &str = "branch name must not be empty";
const TARGET_TOO_LONG: &str = "local branch reference exceeds its byte limit";
const TARGET_NAMESPACE: &str = "reference must be in refs/heads/";
const TARGET_SYNTAX: &str = "branch name does not satisfy Git branch name syntax";
const TARGET_MISSING: &str = "local branch reference does not exist";
const TARGET_SYMBOLIC: &str = "local branch reference must be direct, not symbolic";
const UNRELATED_HISTORIES: &str = "refusing to merge unrelated histories";
const SQUASH_MSG_FILE: &str = "SQUASH_MSG";
const FORCE_OVERRIDE_DIRTY_WORKTREE: u8 = 1;

fn no_checkpoint() -> Result<(), Error> {
    Ok(())
}

enum RefTransactionOutcome {
    Updated,
    Rejected(String),
}

struct RefUpdate<'a> {
    reference: &'a str,
    next: Oid,
    expected: Oid,
}

struct MergeCommit<'a> {
    base_oid: Oid,
    head_oid: Oid,
    tree_oid: Oid,
    strategy: LocalMergeStrategy,
    message: &'a str,
    target_worktree: Option<&'a Path>,
}

const USER_NAME_CONFIG: &str = "user.name";
const USER_EMAIL_CONFIG: &str = "user.email";
const HOOKS_PATH_CONFIG: &str = "core.hooksPath";

enum TargetWorktree {
    Clean(PathBuf),
    Dirty(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalMergeStrategy {
    Merge,
    Squash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeLocalPullRequestRequest {
    pub id: LocalPullRequestId,
    pub strategy: LocalMergeStrategy,
    pub expected_head_oid: String,
    pub expected_base_oid: String,
    pub target_branch: String,
    pub squash_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalMergeGate {
    pub checks: LocalCheckVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalMergeRefusal {
    ChecksRed { failed: Vec<String> },
    ChecksNotRun,
    UnresolvedThreads { count: usize },
    Missing,
    NotOpen,
    HeadChanged { expected: String, observed: String },
    BaseChanged { expected: String, observed: String },
    TargetMoved { expected: String, observed: Option<String> },
    Conflicts { paths: Vec<String>, truncated: bool },
    DirtyTargetWorktree { path: String },
    Busy,
    Corrupt { cause: LocalPullRequestCorruption },
    ChangedDuringMerge,
    RevisionExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeLocalPullRequestOutcome {
    Merged { merge_oid: String, target_branch: String },
    Refused(LocalMergeRefusal),
}

pub fn merge_local_pull_request_on_target_with_rendezvous<F>(
    repo_path: &str,
    request: &MergeLocalPullRequestRequest,
    expected_target_oid: &str,
    gate: &LocalMergeGate,
    environment: GitEnvironmentPolicy,
    rendezvous: F,
    policy: crate::StructuralPolicy,
) -> Result<MergeLocalPullRequestOutcome, Error>
where
    F: FnOnce() -> Result<usize, Error>,
{
    merge_local_pull_request_at_target(
        repo_path,
        request,
        expected_target_oid,
        gate,
        environment,
        rendezvous,
        policy,
    )
}

#[doc(hidden)]
pub fn merge_local_pull_request_with_rendezvous<F>(
    repo_path: &str,
    request: &MergeLocalPullRequestRequest,
    gate: &LocalMergeGate,
    environment: GitEnvironmentPolicy,
    rendezvous: F,
    policy: crate::StructuralPolicy,
) -> Result<MergeLocalPullRequestOutcome, Error>
where
    F: FnOnce() -> Result<usize, Error>,
{
    merge_local_pull_request_at_target(
        repo_path,
        request,
        &request.expected_base_oid,
        gate,
        environment,
        rendezvous,
        policy,
    )
}

fn merge_local_pull_request_at_target<F>(
    repo_path: &str,
    request: &MergeLocalPullRequestRequest,
    expected_target_oid: &str,
    gate: &LocalMergeGate,
    environment: GitEnvironmentPolicy,
    rendezvous: F,
    policy: crate::StructuralPolicy,
) -> Result<MergeLocalPullRequestOutcome, Error>
where
    F: FnOnce() -> Result<usize, Error>,
{
    if let Some(refusal) = gate_refusal(gate)? {
        return Ok(MergeLocalPullRequestOutcome::Refused(refusal));
    }
    let target_branch = validate_request(request)?;
    let expected_head = canonical_oid(&request.expected_head_oid, "expected head oid")?;
    let expected_base = canonical_oid(&request.expected_base_oid, "expected base oid")?;
    let expected_target = canonical_oid(expected_target_oid, "expected target oid")?;
    let repository = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repository, environment)?;
    let pull_request = match local_pull_request_for_merge(&repository, &request.id)? {
        LocalPullRequestForMerge::Found(value) => value,
        LocalPullRequestForMerge::Missing => {
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Missing));
        }
        LocalPullRequestForMerge::Corrupt(cause) => {
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Corrupt { cause }));
        }
    };
    if pull_request.state != LocalPullRequestState::Open {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::NotOpen));
    }
    if pull_request.head_oid != request.expected_head_oid {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::HeadChanged {
            expected: request.expected_head_oid.clone(),
            observed: pull_request.head_oid,
        }));
    }
    if pull_request.base_oid != request.expected_base_oid {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::BaseChanged {
            expected: request.expected_base_oid.clone(),
            observed: pull_request.base_oid,
        }));
    }
    let target_reference = match repository.find_reference(&target_branch) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Err(target_validation(&request.target_branch, TARGET_MISSING));
        }
        Err(error) => return Err(git_err("find_local_merge_target", error)),
    };
    if target_reference.symbolic_target_bytes().is_some() {
        return Err(target_validation(&request.target_branch, TARGET_SYMBOLIC));
    }
    let target_oid = target_reference.target();
    if target_oid != Some(expected_target) {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::TargetMoved {
            expected: expected_target_oid.to_owned(),
            observed: target_oid.map(|oid| oid.to_string()),
        }));
    }
    if expected_target != expected_base
        && !repository
            .graph_descendant_of(expected_target, expected_base)
            .map_err(|error| git_err("check_local_merge_target_ancestry", error))?
    {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::TargetMoved {
            expected: request.expected_base_oid.clone(),
            observed: target_oid.map(|oid| oid.to_string()),
        }));
    }
    let target_worktree = match target_worktree(repo_path, &target_branch)? {
        Some(TargetWorktree::Dirty(path)) => {
            return Ok(MergeLocalPullRequestOutcome::Refused(
                LocalMergeRefusal::DirtyTargetWorktree { path },
            ));
        }
        Some(TargetWorktree::Clean(path)) => Some(path),
        None => None,
    };
    let base = repository
        .find_commit(expected_target)
        .map_err(|error| git_err("find_local_merge_base", error))?;
    let head = repository
        .find_commit(expected_head)
        .map_err(|error| git_err("find_local_merge_head", error))?;
    let bases = repository
        .merge_bases(expected_target, expected_head)
        .map_err(|error| git_err("find_local_merge_merge_base", error))?;
    if bases.is_empty() {
        return Err(Error::Validation { reason: UNRELATED_HISTORIES.to_owned() });
    }
    let merge_request = MergeRequest {
        base: MergeBase::Commits(bases.iter().copied().collect()),
        ours: MergeSide { tree: base.tree_id(), label: target_branch.as_str().into() },
        theirs: MergeSide { tree: head.tree_id(), label: pull_request.title.as_str().into() },
        options: crate::merge_options::MergeOptions::default(),
    };
    let mut merged = merge_trees(&repository, environment, &merge_request, &no_checkpoint)?;
    let mut index = index_from_tree_merge(&repository, &merged)?;
    if index.len() > MAX_LOCAL_MERGE_INDEX_ENTRIES {
        return Err(validation("local merge index exceeds its entry limit"));
    }
    if !merged.conflicts.is_empty() && policy.is_enabled() {
        let resolved =
            structural_replay::resolve_merge_conflicts_in_memory(&repository, &mut index)?;
        if !resolved.is_empty() {
            merged = crate::merge::tree_merge_from_index(&repository, &index, merged)?;
        }
    }
    if !merged.conflicts.is_empty() {
        let (paths, truncated) = conflict_paths_from_tree_merge(&merged);
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Conflicts {
            paths,
            truncated,
        }));
    }
    let message = merge_message(request, &pull_request.title)?;
    let change = OpenChange::begin(COMMIT_LOCAL_MERGE_OPERATION)?;
    let merge_oid = commit_local_merge(
        &repository,
        MergeCommit {
            base_oid: expected_target,
            head_oid: expected_head,
            tree_oid: merged.tree,
            strategy: request.strategy,
            message: &message,
            target_worktree: target_worktree.as_deref(),
        },
        environment,
    )?;
    let metadata_oid =
        match prepare_local_pull_request_merge(&repository, &pull_request, merge_oid)? {
            MarkLocalPullRequestMergedOutcome::Prepared(oid) => oid,
            MarkLocalPullRequestMergedOutcome::RevisionExhausted => {
                change.complete();
                return Ok(MergeLocalPullRequestOutcome::Refused(
                    LocalMergeRefusal::RevisionExhausted,
                ));
            }
            MarkLocalPullRequestMergedOutcome::Corrupt(cause) => {
                change.complete();
                return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Corrupt {
                    cause,
                }));
            }
        };
    let unresolved_threads = rendezvous()?;
    if unresolved_threads > 0 {
        change.complete();
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::UnresolvedThreads {
            count: unresolved_threads,
        }));
    }
    let metadata_ref = format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{}", request.id.as_str());
    let expected_metadata = canonical_oid(&pull_request.revision_oid, "local PR revision oid")?;
    if let RefTransactionOutcome::Rejected(detail) = update_merge_refs(
        &repository,
        RefUpdate { reference: &target_branch, next: merge_oid, expected: expected_target },
        RefUpdate { reference: &metadata_ref, next: metadata_oid, expected: expected_metadata },
        environment,
    )? {
        let observed_metadata =
            observed_ref_target(&repository, &metadata_ref, "observe_local_merge_metadata")?;
        if observed_metadata.is_none() {
            change.complete();
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Missing));
        }
        if observed_metadata.as_deref() != Some(pull_request.revision_oid.as_str()) {
            change.complete();
            return Ok(MergeLocalPullRequestOutcome::Refused(
                LocalMergeRefusal::ChangedDuringMerge,
            ));
        }
        let observed =
            observed_ref_target(&repository, &target_branch, "observe_local_merge_target")?;
        if observed.as_deref() != Some(expected_target_oid) {
            change.complete();
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::TargetMoved {
                expected: expected_target_oid.to_owned(),
                observed,
            }));
        }
        return Err(Error::Git { operation: "update_local_merge_refs", detail });
    }
    change.complete();
    Ok(MergeLocalPullRequestOutcome::Merged { merge_oid: merge_oid.to_string(), target_branch })
}

fn conflict_paths_from_tree_merge(merged: &TreeMerge) -> (Vec<String>, bool) {
    let truncated = merged.conflicts.len() > MAX_LOCAL_MERGE_CONFLICT_PATHS;
    let mut paths: Vec<String> = merged
        .conflicts
        .iter()
        .take(MAX_LOCAL_MERGE_CONFLICT_PATHS)
        .map(|conflict| String::from_utf8_lossy(&conflict.path).into_owned())
        .collect();
    paths.sort();
    paths.dedup();
    (paths, truncated)
}

fn update_merge_refs(
    repository: &Repository,
    target: RefUpdate<'_>,
    metadata: RefUpdate<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<RefTransactionOutcome, Error> {
    let result = (|| {
        let mut transaction = transaction(repository, environment, UPDATE_MERGE_REFS)?;
        let mut updates = [target, metadata];
        updates.sort_by_key(|update| update.reference);
        for update in &updates {
            transaction.lock_ref(update.reference)?;
        }
        for update in updates {
            let reference = repository
                .find_reference(update.reference)
                .map_err(|error| git_err(UPDATE_MERGE_REFS, error))?;
            if reference.target() != Some(update.expected) {
                return Err(Error::Git {
                    operation: UPDATE_MERGE_REFS,
                    detail: REF_CHANGED.to_owned(),
                });
            }
            transaction.set_target(update.reference, update.next, None, MERGE_REFLOG_MESSAGE)?;
        }
        transaction.finish()
    })();
    Ok(match result {
        Ok(()) => RefTransactionOutcome::Updated,
        Err(error @ Error::ReferenceTransactionHookRejected { .. }) => return Err(error),
        Err(error) => RefTransactionOutcome::Rejected(error.to_string()),
    })
}

fn commit_local_merge(
    repository: &Repository,
    merge: MergeCommit<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<Oid, Error> {
    let MergeCommit { base_oid, head_oid, tree_oid, strategy, message, target_worktree } = merge;
    let overrides = match target_worktree {
        Some(path) => target_worktree_commit_config(path, environment)?,
        None => String::new(),
    };
    let directory = tempfile::tempdir().map_err(|error| git_process_error(error.to_string()))?;
    let name = directory
        .path()
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| validation("temporary merge worktree name is not UTF-8"))?
        .to_owned();
    let worktree_path = directory.path().join("checkout");
    let worktree_path_text = worktree_path
        .to_str()
        .ok_or_else(|| validation("temporary merge worktree path is not UTF-8"))?;
    let repo_path = repository
        .workdir()
        .and_then(Path::to_str)
        .ok_or_else(|| validation("local merge requires a worktree"))?;
    add_detached_worktree(
        repo_path,
        &name,
        worktree_path_text,
        &base_oid.to_string(),
        WorktreePlacement::OutsideRepository,
        environment,
    )?;
    let result = commit_in_worktree(
        &worktree_path,
        head_oid,
        tree_oid,
        strategy,
        message,
        &overrides,
        environment,
    );
    let cleanup = crate::worktrees::remove_worktree(
        repo_path,
        worktree_path_text,
        FORCE_OVERRIDE_DIRTY_WORKTREE,
    );
    match (result, cleanup) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(oid), Ok(_)) => Ok(oid),
    }
}

fn commit_in_worktree(
    path: &Path,
    head_oid: Oid,
    tree_oid: Oid,
    strategy: LocalMergeStrategy,
    message: &str,
    overrides: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Oid, Error> {
    let worktree =
        Repository::open(path).map_err(|error| git_err("open_local_merge_worktree", error))?;
    let config = crate::caller_config::load_with(Some(&worktree), environment, overrides)?;
    worktree
        .set_config(&config)
        .map_err(|error| git_err("open_local_merge_worktree_config", error))?;
    crate::tree_switch::reset_worktree_to(
        &worktree,
        environment,
        tree_oid,
        crate::tree_switch::AssumedUnchanged::Restore,
    )?;
    match strategy {
        LocalMergeStrategy::Merge => {
            MergeState { heads: vec![head_oid], mode: None, message: message.as_bytes().to_vec() }
                .write(&worktree)?;
            let draft = CommitRequestDraft {
                kind: CommitKind::MergeContinue,
                parents: vec![
                    worktree
                        .head()
                        .and_then(|head| head.peel_to_commit())
                        .map(|commit| commit.id())
                        .map_err(|error| git_err(COMMIT_LOCAL_MERGE_OPERATION, error))?,
                    head_oid,
                ],
                author: None,
                committer: None,
                committer_date: None,
                message: message.as_bytes().to_vec(),
                clean_up: CleanUp::Whitespace,
                // `merge --no-commit` + `--continue` uses the pre-commit
                // hook, not pre-merge-commit; post-merge runs only after
                // the commit exists. NGG-4248 (review B M2).
                hooks: HookPolicy {
                    pre: Some(HookName::PreCommit),
                    prepare: Some(PrepareSource::Merge),
                    commit_msg: true,
                    post_commit: true,
                },
                allow_empty: true,
                allow_empty_message: false,
                reflog: b"merge".to_vec(),
                extra_headers: Vec::new(),
            };
            let written = commit_index(&worktree, environment, draft)?;
            run_post_merge_hook(&worktree, environment, false)?;
            Ok(written.oid)
        }
        LocalMergeStrategy::Squash => {
            write_squash_msg(&worktree, message.as_bytes())?;
            run_post_merge_hook(&worktree, environment, true)?;
            let draft = CommitRequestDraft {
                kind: CommitKind::New,
                parents: vec![
                    worktree
                        .head()
                        .and_then(|head| head.peel_to_commit())
                        .map(|commit| commit.id())
                        .map_err(|error| git_err(COMMIT_LOCAL_MERGE_OPERATION, error))?,
                ],
                author: None,
                committer: None,
                committer_date: None,
                message: message.as_bytes().to_vec(),
                clean_up: CleanUp::Whitespace,
                hooks: HookPolicy {
                    pre: Some(HookName::PreCommit),
                    prepare: Some(PrepareSource::Message),
                    commit_msg: true,
                    post_commit: true,
                },
                allow_empty: true,
                allow_empty_message: false,
                reflog: b"commit".to_vec(),
                extra_headers: Vec::new(),
            };
            let written = commit_index(&worktree, environment, draft)?;
            Ok(written.oid)
        }
    }
}

fn run_post_merge_hook(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    squash: bool,
) -> Result<(), Error> {
    let call = HookCall {
        name: HookName::PostMerge,
        arguments: vec![std::ffi::OsString::from(if squash { "1" } else { "0" })],
        input: None,
        environment: Vec::new(),
    };
    match run_hook(repo, environment, call, None)? {
        HookOutcome::Absent | HookOutcome::Ignored(_) | HookOutcome::Passed(_) => Ok(()),
        HookOutcome::Refused(_) => Ok(()),
    }
}

fn write_squash_msg(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(SQUASH_MSG_FILE);
    crate::atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: COMMIT_LOCAL_MERGE_OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn git_process_error(detail: String) -> Error {
    Error::Git { operation: COMMIT_LOCAL_MERGE_OPERATION, detail }
}

fn gate_refusal(gate: &LocalMergeGate) -> Result<Option<LocalMergeRefusal>, Error> {
    match &gate.checks {
        LocalCheckVerdict::Green => {}
        LocalCheckVerdict::NotRun => return Ok(Some(LocalMergeRefusal::ChecksNotRun)),
        LocalCheckVerdict::Red { failed } => {
            validate_failed_checks(failed)?;
            return Ok(Some(LocalMergeRefusal::ChecksRed { failed: failed.clone() }));
        }
    }
    Ok(None)
}

fn validate_failed_checks(failed: &[String]) -> Result<(), Error> {
    if failed.is_empty() || failed.len() > MAX_LOCAL_MERGE_FAILED_CHECKS {
        return Err(validation("failed check collection is invalid"));
    }
    if failed.iter().any(|name| {
        name.is_empty()
            || name.len() > MAX_LOCAL_MERGE_CHECK_NAME_BYTES
            || name.as_bytes().contains(&0)
            || name.chars().any(char::is_control)
    }) {
        return Err(validation("failed check name is invalid"));
    }
    Ok(())
}

fn target_validation(target: &str, condition: &str) -> Error {
    Error::Validation { reason: format!("local merge target branch {target:?}: {condition}") }
}

fn validate_request(request: &MergeLocalPullRequestRequest) -> Result<String, Error> {
    let target = &request.target_branch;
    let branch =
        short_branch_name(target).ok_or_else(|| target_validation(target, TARGET_NAMESPACE))?;
    if branch.is_empty() {
        return Err(target_validation(target, TARGET_EMPTY));
    }
    if branch.len() > MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES - LOCAL_BRANCH_REF_PREFIX.len() {
        return Err(target_validation(target, TARGET_TOO_LONG));
    }
    if !local_branch_name_is_valid(branch)
        .map_err(|error| target_validation(target, &format!("{TARGET_SYNTAX}: {error}")))?
    {
        return Err(target_validation(target, TARGET_SYNTAX));
    }
    if request.strategy == LocalMergeStrategy::Merge && request.squash_message.is_some() {
        return Err(validation("merge strategy cannot carry a squash message"));
    }
    if let Some(message) = &request.squash_message {
        validate_message(message)?;
    }
    Ok(format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"))
}

fn merge_message(request: &MergeLocalPullRequestRequest, title: &str) -> Result<String, Error> {
    let message = match (&request.strategy, &request.squash_message) {
        (LocalMergeStrategy::Squash, Some(message)) => message.clone(),
        (LocalMergeStrategy::Squash, None) => title.to_owned(),
        (LocalMergeStrategy::Merge, _) => {
            format!("{MERGE_COMMIT_PREFIX} {}: {title}", request.id.as_str())
        }
    };
    validate_message(&message)?;
    Ok(message)
}

fn validate_message(message: &str) -> Result<(), Error> {
    if message.is_empty()
        || message.len() > MAX_LOCAL_MERGE_MESSAGE_BYTES
        || message.as_bytes().contains(&0)
    {
        return Err(validation("local merge commit message is invalid"));
    }
    Ok(())
}

fn target_worktree(repo_path: &str, target_branch: &str) -> Result<Option<TargetWorktree>, Error> {
    let branch = target_branch
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| target_validation(target_branch, TARGET_NAMESPACE))?;
    let worktrees = list_worktrees(repo_path)?;
    if worktrees.len() > MAX_LOCAL_MERGE_WORKTREES {
        return Err(validation("local merge worktree count exceeds its limit"));
    }
    for worktree in worktrees {
        if worktree.prunable || worktree.branch_name.as_deref() != Some(branch) {
            continue;
        }
        let repository = open_repository(&worktree.path)?;
        let mut options = StatusOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
        let statuses =
            filtered_statuses(&repository, "inspect_local_merge_worktree", &mut options)?;
        if statuses.len() > MAX_LOCAL_MERGE_WORKTREE_STATUS_ENTRIES {
            return Err(validation("local merge worktree status exceeds its entry limit"));
        }
        if !statuses.is_empty() {
            return Ok(Some(TargetWorktree::Dirty(worktree.path)));
        }
        return Ok(Some(TargetWorktree::Clean(PathBuf::from(worktree.path))));
    }
    Ok(None)
}

fn target_worktree_commit_config(
    path: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repository = Repository::open(path)
        .map_err(|error| git_err("open_local_merge_target_worktree", error))?;
    let overlay = crate::caller_config::load(Some(&repository), environment)?;
    let mut config = String::new();
    for key in [USER_NAME_CONFIG, USER_EMAIL_CONFIG, HOOKS_PATH_CONFIG] {
        let value = match if key == HOOKS_PATH_CONFIG {
            overlay.get_path(key).and_then(|path| {
                path.into_os_string()
                    .into_string()
                    .map_err(|_| git2::Error::from_str("target hook path is not UTF-8"))
            })
        } else {
            overlay.get_string(key)
        } {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => continue,
            Err(error) => return Err(git_err("read_local_merge_target_config", error)),
        };
        let value = if key == HOOKS_PATH_CONFIG && !value.is_empty() {
            let configured = Path::new(&value);
            let resolved = if configured.is_absolute() {
                configured.to_path_buf()
            } else {
                path.join(configured)
            };
            resolved.to_str().ok_or_else(|| validation("target hook path is not UTF-8"))?.to_owned()
        } else {
            value.to_owned()
        };
        crate::caller_config::append(&mut config, key, Some(&value))?;
    }
    Ok(config)
}

fn validation(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
