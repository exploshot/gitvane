use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use git2::{ErrorCode, IndexConflict, MergeOptions, Oid, Repository, StatusOptions};
use shared_errors::Error;
pub use shared_types::LocalCheckVerdict;

use crate::git_environment::{GitEnvironmentPolicy, select_repository_location};
use crate::local_pull_request::LOCAL_PULL_REQUEST_REF_PREFIX;
use crate::local_pull_request::{
    LocalPullRequestForMerge, MarkLocalPullRequestMergedOutcome, local_pull_request_for_merge,
    prepare_local_pull_request_merge, unresolved_local_review_thread_count,
};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, observed_ref_target, open_repository};
use crate::structural_replay;
use crate::validation::{canonical_oid, local_branch_name_is_valid};
use crate::{LocalPullRequestId, LocalPullRequestState, list_worktrees};

pub const MAX_LOCAL_MERGE_CONFLICT_PATHS: usize = 256;
pub const MAX_LOCAL_MERGE_CONFLICT_PATH_BYTES: usize = 4096;
pub const MAX_LOCAL_MERGE_FAILED_CHECKS: usize = 256;
pub const MAX_LOCAL_MERGE_INDEX_ENTRIES: usize = 200_000;
pub const MAX_LOCAL_MERGE_CHECK_NAME_BYTES: usize = 1024;
pub const MAX_LOCAL_MERGE_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES: usize = 1024;
pub const MAX_LOCAL_MERGE_WORKTREES: usize = 1024;
pub const MAX_LOCAL_MERGE_WORKTREE_STATUS_ENTRIES: usize = 200_000;

const MERGE_REFLOG_MESSAGE: &str = "GitVane local pull request merge";
const MERGE_COMMIT_PREFIX: &str = "Merge local pull request";
const GIT_PROGRAM: &str = "git";
const UPDATE_REF: &str = "update-ref";
const UPDATE_REF_STDIN: &str = "--stdin";
const UPDATE_REF_NO_DEREF: &str = "--no-deref";
const UPDATE_REF_REFLOG: &str = "-m";
const MAX_REF_ERROR_CHARS: usize = 4096;
const REF_PREFIX: &str = "refs/";
const TARGET_EMPTY: &str = "branch name must not be empty";
const TARGET_TOO_LONG: &str = "local branch reference exceeds its byte limit";
const TARGET_NAMESPACE: &str = "reference must be in refs/heads/";
const TARGET_SYNTAX: &str = "branch name does not satisfy Git branch name syntax";
const TARGET_MISSING: &str = "local branch reference does not exist";
const TARGET_SYMBOLIC: &str = "local branch reference must be direct, not symbolic";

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

const GIT: &str = "git";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_EDITOR: &str = "GIT_EDITOR";
const NONINTERACTIVE_EDITOR: &str = ":";
const MAX_GIT_ERROR_CHARS: usize = 4096;
const TEMPORARY_WORKTREE: &str = "checkout";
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
    pub unresolved_threads: usize,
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
    Corrupt { cause: String },
    RevisionExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeLocalPullRequestOutcome {
    Merged { merge_oid: String, target_branch: String },
    Refused(LocalMergeRefusal),
}

pub fn merge_local_pull_request(
    repo_path: &str,
    request: &MergeLocalPullRequestRequest,
    gate: &LocalMergeGate,
    environment: GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<MergeLocalPullRequestOutcome, Error> {
    merge_local_pull_request_with_rendezvous(
        repo_path,
        request,
        gate,
        environment,
        || Ok(()),
        policy,
    )
}

pub fn merge_local_pull_request_on_target(
    repo_path: &str,
    request: &MergeLocalPullRequestRequest,
    expected_target_oid: &str,
    gate: &LocalMergeGate,
    environment: GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<MergeLocalPullRequestOutcome, Error> {
    merge_local_pull_request_on_target_with_rendezvous(
        repo_path,
        request,
        expected_target_oid,
        gate,
        environment,
        || Ok(()),
        policy,
    )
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
    F: FnOnce() -> Result<(), Error>,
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
    F: FnOnce() -> Result<(), Error>,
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
    F: FnOnce() -> Result<(), Error>,
{
    if let Some(refusal) = gate_refusal(gate)? {
        return Ok(MergeLocalPullRequestOutcome::Refused(refusal));
    }
    let target_branch = validate_request(request)?;
    let expected_head = canonical_oid(&request.expected_head_oid, "expected head oid")?;
    let expected_base = canonical_oid(&request.expected_base_oid, "expected base oid")?;
    let expected_target = canonical_oid(expected_target_oid, "expected target oid")?;
    let repository = open_repository(repo_path)?;
    let pull_request = match local_pull_request_for_merge(&repository, &request.id)? {
        LocalPullRequestForMerge::Found(value) => value,
        LocalPullRequestForMerge::Missing => {
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Missing));
        }
        LocalPullRequestForMerge::Corrupt(cause) => {
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Corrupt {
                cause: format!("{cause:?}"),
            }));
        }
    };
    if pull_request.state != LocalPullRequestState::Open {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::NotOpen));
    }
    let unresolved_threads = unresolved_local_review_thread_count(repo_path, &request.id)?;
    if unresolved_threads > 0 {
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::UnresolvedThreads {
            count: unresolved_threads,
        }));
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
    let options = MergeOptions::new();
    let mut index = repository
        .merge_commits(&base, &head, Some(&options))
        .map_err(|error| git_err("merge_local_pull_request_commits", error))?;
    if index.len() > MAX_LOCAL_MERGE_INDEX_ENTRIES {
        return Err(validation("local merge index exceeds its entry limit"));
    }
    if index.has_conflicts() && policy.is_enabled() {
        structural_replay::resolve_merge_conflicts_in_memory(&repository, &mut index)?;
    }
    if index.has_conflicts() {
        let (paths, truncated) = conflict_paths(&index)?;
        return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Conflicts {
            paths,
            truncated,
        }));
    }
    let tree_oid = index
        .write_tree_to(&repository)
        .map_err(|error| git_err("write_local_merge_tree", error))?;
    let tree =
        repository.find_tree(tree_oid).map_err(|error| git_err("find_local_merge_tree", error))?;
    let message = merge_message(request, &pull_request.title)?;
    let merge_oid = commit_local_merge(
        &repository,
        MergeCommit {
            base_oid: expected_target,
            head_oid: expected_head,
            tree_oid: tree.id(),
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
                return Ok(MergeLocalPullRequestOutcome::Refused(
                    LocalMergeRefusal::RevisionExhausted,
                ));
            }
            MarkLocalPullRequestMergedOutcome::Corrupt(cause) => {
                return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Corrupt {
                    cause: format!("{cause:?}"),
                }));
            }
        };
    rendezvous()?;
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
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Missing));
        }
        if observed_metadata.as_deref() != Some(pull_request.revision_oid.as_str()) {
            let count = unresolved_local_review_thread_count(repo_path, &request.id)?;
            if count > 0 {
                return Ok(MergeLocalPullRequestOutcome::Refused(
                    LocalMergeRefusal::UnresolvedThreads { count },
                ));
            }
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::Corrupt {
                cause: "local pull request changed during merge".into(),
            }));
        }
        let observed =
            observed_ref_target(&repository, &target_branch, "observe_local_merge_target")?;
        if observed.as_deref() != Some(expected_target_oid) {
            return Ok(MergeLocalPullRequestOutcome::Refused(LocalMergeRefusal::TargetMoved {
                expected: expected_target_oid.to_owned(),
                observed,
            }));
        }
        return Err(Error::Git { operation: "update_local_merge_refs", detail });
    }
    Ok(MergeLocalPullRequestOutcome::Merged { merge_oid: merge_oid.to_string(), target_branch })
}

fn update_merge_refs(
    repository: &Repository,
    target: RefUpdate<'_>,
    metadata: RefUpdate<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<RefTransactionOutcome, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    select_repository_location(&mut command, repository, environment)?;
    let mut child = command
        .args([
            UPDATE_REF,
            UPDATE_REF_NO_DEREF,
            UPDATE_REF_REFLOG,
            MERGE_REFLOG_MESSAGE,
            UPDATE_REF_STDIN,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Error::Git {
            operation: "start_local_merge_ref_transaction",
            detail: error.to_string(),
        })?;
    let script = format!(
        "start\nupdate {} {} {}\nupdate {} {} {}\nprepare\ncommit\n",
        target.reference,
        target.next,
        target.expected,
        metadata.reference,
        metadata.next,
        metadata.expected,
    );
    let mut input = child.stdin.take().ok_or_else(|| Error::Git {
        operation: "write_local_merge_ref_transaction",
        detail: "Git transaction stdin is unavailable".into(),
    })?;
    let write_result = input.write_all(script.as_bytes());
    drop(input);
    let output = child.wait_with_output().map_err(|error| Error::Git {
        operation: "finish_local_merge_ref_transaction",
        detail: error.to_string(),
    })?;
    write_result.map_err(|error| Error::Git {
        operation: "write_local_merge_ref_transaction",
        detail: error.to_string(),
    })?;
    if output.status.success() {
        return Ok(RefTransactionOutcome::Updated);
    }
    let detail =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_REF_ERROR_CHARS).collect();
    Ok(RefTransactionOutcome::Rejected(detail))
}

fn commit_local_merge(
    repository: &git2::Repository,
    merge: MergeCommit<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<Oid, Error> {
    let MergeCommit { base_oid, head_oid, tree_oid, strategy, message, target_worktree } = merge;
    let config = match target_worktree {
        Some(path) => target_worktree_commit_config(path, environment)?,
        None => Vec::new(),
    };
    let directory = tempfile::tempdir().map_err(|error| git_process_error(error.to_string()))?;
    let worktree_path = directory.path().join(TEMPORARY_WORKTREE);
    git_success(
        repository,
        &[
            "worktree",
            "add",
            "--detach",
            "--",
            worktree_path
                .to_str()
                .ok_or_else(|| validation("temporary merge worktree path is not UTF-8"))?,
            &base_oid.to_string(),
        ],
        environment,
    )?;
    let result = commit_in_worktree(
        &worktree_path,
        head_oid,
        tree_oid,
        strategy,
        message,
        &config,
        environment,
    );
    let cleanup = git_success(
        repository,
        &[
            "worktree",
            "remove",
            "--force",
            "--",
            worktree_path
                .to_str()
                .ok_or_else(|| validation("temporary merge worktree path is not UTF-8"))?,
        ],
        environment,
    );
    match (result, cleanup) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(oid), Ok(())) => Ok(oid),
    }
}

fn commit_in_worktree(
    path: &Path,
    head_oid: Oid,
    tree_oid: Oid,
    strategy: LocalMergeStrategy,
    message: &str,
    config: &[(&'static str, String)],
    environment: GitEnvironmentPolicy,
) -> Result<Oid, Error> {
    let worktree = git2::Repository::open(path)
        .map_err(|error| git_err("open_local_merge_worktree", error))?;
    let head = head_oid.to_string();
    let initial = match strategy {
        LocalMergeStrategy::Merge => git_output_with_config(
            &worktree,
            &["merge", "--no-commit", "--no-ff", "-m", message, "--", &head],
            config,
            environment,
        )?,
        LocalMergeStrategy::Squash => git_output_with_config(
            &worktree,
            &["merge", "--squash", "--no-commit", "--", &head],
            config,
            environment,
        )?,
    };
    if !initial.status.success()
        && !worktree.index().map_err(|error| git_err("local_merge_index", error))?.has_conflicts()
    {
        return Err(git_output_error(&initial));
    }
    git_success(&worktree, &["read-tree", "--reset", "-u", &tree_oid.to_string()], environment)?;
    match strategy {
        LocalMergeStrategy::Merge => {
            git_success_with_config(&worktree, &["merge", "--continue"], config, environment)?
        }
        LocalMergeStrategy::Squash => git_success_with_config(
            &worktree,
            &["commit", "--allow-empty", "-m", message],
            config,
            environment,
        )?,
    }
    let reference = worktree.head().map_err(|error| git_err("local_merge_worktree_head", error))?;
    let commit = reference
        .peel_to_commit()
        .map_err(|error| git_err("local_merge_worktree_commit", error))?;
    Ok(commit.id())
}

fn git_output(
    repository: &git2::Repository,
    args: &[&str],
    environment: GitEnvironmentPolicy,
) -> Result<Output, Error> {
    git_output_with_config(repository, args, &[], environment)
}

fn git_output_with_config(
    repository: &git2::Repository,
    args: &[&str],
    config: &[(&'static str, String)],
    environment: GitEnvironmentPolicy,
) -> Result<Output, Error> {
    let workdir =
        repository.workdir().ok_or_else(|| validation("local merge requires a worktree"))?;
    let mut command = Command::new(GIT);
    command.arg(GIT_DIRECTORY_FLAG).arg(workdir);
    for (key, value) in config {
        command.arg("-c").arg(format!("{key}={value}"));
    }
    command.args(args).stdin(Stdio::null());
    select_repository_location(&mut command, repository, environment)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    command.output().map_err(|error| git_process_error(error.to_string()))
}

fn git_success(
    repository: &git2::Repository,
    args: &[&str],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    git_success_with_config(repository, args, &[], environment)
}

fn git_success_with_config(
    repository: &git2::Repository,
    args: &[&str],
    config: &[(&'static str, String)],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let output = git_output_with_config(repository, args, config, environment)?;
    if output.status.success() { Ok(()) } else { Err(git_output_error(&output)) }
}

fn git_output_error(output: &Output) -> Error {
    let detail = String::from_utf8_lossy(&output.stderr);
    git_process_error(detail.chars().take(MAX_GIT_ERROR_CHARS).collect())
}

fn git_process_error(detail: String) -> Error {
    Error::Git { operation: "commit_local_merge", detail }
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
    if gate.unresolved_threads > 0 {
        return Ok(Some(LocalMergeRefusal::UnresolvedThreads { count: gate.unresolved_threads }));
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
    let branch = match target.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(branch) => branch,
        None if target.starts_with(REF_PREFIX) => {
            return Err(target_validation(target, TARGET_NAMESPACE));
        }
        None => target.as_str(),
    };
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
        options.include_untracked(true).recurse_untracked_dirs(true);
        let statuses = repository
            .statuses(Some(&mut options))
            .map_err(|error| git_err("inspect_local_merge_worktree", error))?;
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
) -> Result<Vec<(&'static str, String)>, Error> {
    let repository = git2::Repository::open(path)
        .map_err(|error| git_err("open_local_merge_target_worktree", error))?;
    let mut config = Vec::new();
    for key in [USER_NAME_CONFIG, USER_EMAIL_CONFIG, HOOKS_PATH_CONFIG] {
        let output = if key == HOOKS_PATH_CONFIG {
            git_output(&repository, &["config", "--null", "--path", "--get", key], environment)?
        } else {
            git_output(&repository, &["config", "--null", "--get", key], environment)?
        };
        if output.status.code() == Some(1) && output.stderr.is_empty() {
            continue;
        }
        if !output.status.success() {
            return Err(git_output_error(&output));
        }
        let value = output.stdout.strip_suffix(&[0]).ok_or_else(|| {
            git_process_error("Git config output is missing its terminator".into())
        })?;
        let value =
            std::str::from_utf8(value).map_err(|error| git_process_error(error.to_string()))?;
        let value = if key == HOOKS_PATH_CONFIG && !value.is_empty() {
            let configured = Path::new(value);
            let resolved = if configured.is_absolute() {
                configured.to_path_buf()
            } else {
                path.join(configured)
            };
            resolved.to_str().ok_or_else(|| validation("target hook path is not UTF-8"))?.to_owned()
        } else {
            value.to_owned()
        };
        config.push((key, value));
    }
    Ok(config)
}

fn conflict_paths(index: &git2::Index) -> Result<(Vec<String>, bool), Error> {
    let conflicts =
        index.conflicts().map_err(|error| git_err("read_local_merge_conflicts", error))?;
    let mut paths = Vec::new();
    let mut truncated = false;
    let mut scanned = 0usize;
    for conflict in conflicts {
        scanned = scanned.saturating_add(1);
        if scanned > MAX_LOCAL_MERGE_CONFLICT_PATHS {
            truncated = true;
            break;
        }
        let conflict = conflict.map_err(|error| git_err("read_local_merge_conflict", error))?;
        let path = conflict_path(&conflict)?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok((paths, truncated))
}

fn conflict_path(conflict: &IndexConflict) -> Result<String, Error> {
    let raw = conflict
        .our
        .as_ref()
        .or(conflict.their.as_ref())
        .or(conflict.ancestor.as_ref())
        .ok_or_else(|| validation("merge conflict has no path-bearing entry"))?
        .path
        .as_slice();
    if raw.is_empty() || raw.len() > MAX_LOCAL_MERGE_CONFLICT_PATH_BYTES {
        return Err(validation("merge conflict path is invalid"));
    }
    String::from_utf8(raw.to_vec())
        .map_err(|_| validation("merge conflict path is not valid UTF-8"))
}

fn validation(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
