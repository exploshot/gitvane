use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Output, Stdio};

use git2::{
    Commit, Delta, Diff, ErrorCode, Index, ObjectType, Oid, Repository, Revwalk, Sort, Tree,
};
use shared_errors::{BranchIntegrationRejection, Error};
use shared_types::{
    CommitNode, CommitOutcome, DestructiveOperation, DiscardCaptureOutcome, DiscardOperation,
    OperationConsequence, ResetMode, ResetOutcome, ResetRequest,
};

use crate::{
    branch_integration::{DirtyScope, blocking_dirty_paths},
    commit_graph::commit_node,
    consequences::MAX_CONSEQUENCE_ENTRIES,
    diff::workdir_diff,
    discard::{DiscardRequest, Files, capture_around, marked_changes, standing},
    git_environment::{
        GitEnvironmentPolicy, select_repository_location, spawn_error, worktree_git_command,
    },
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    repository::{git_err, open_repository},
    sequence_state::repository_operation_in_progress,
    validation::{is_absent, local_branch_name_is_valid, validated_oid},
    worktrees::list_worktrees,
};

const RESET: &str = "reset_branch";
const RESET_CONSEQUENCE: &str = "reset_hard_consequence";
const INVALID_BRANCH: &str = "reset requires a local branch name";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const DETACHED_HEAD: &str = "HEAD is detached; reset moves the checked-out branch only";
const NOT_CHECKED_OUT: &str =
    "branch is not checked out here; reset moves the checked-out branch only";
const CHECKED_OUT_ELSEWHERE: &str = "branch is checked out in another worktree; pass --expected-oid <current tip> to reset it there";
const AMBIGUOUS_HOLDER: &str = "branch is checked out in more than one worktree";
const LOCKED_HOLDER: &str = "worktree holding the branch is locked";
const RESET_REFLOG: &str = "reset: moving to expected tip";
const STALE_TIP: &str = "branch tip is no longer the expected commit";
const MISSING_DELTA_PATH: &str = "diff delta carries neither an old nor a new path";
const PUSHED_COMMIT: &str = "reset would drop a commit already on a remote-tracking ref";
const GIT_RESET: &str = "reset";
const GIT_NO_RECURSE_SUBMODULES: &str = "--no-recurse-submodules";
const GIT_SOFT: &str = "--soft";
const GIT_MIXED: &str = "--mixed";
const GIT_HARD: &str = "--hard";
const RESET_TARGET_CHANGED: &str = "reset target no longer resolves to the requested commit";
const GIT_RESET_FAILED: &str = "git reset failed without diagnostic output";
const HEAD_REF: &str = "HEAD";
const MISSING_RESET_REFLOG_ENTRY: &str = "missing reset reflog entry";
const MAX_ERROR_CHARS: usize = 4096;

pub fn reset_branch(
    repo_path: &str,
    request: &ResetRequest,
    environment: GitEnvironmentPolicy,
) -> Result<ResetOutcome, Error> {
    validate_branch_name(&request.branch_name, &request.target_oid)?;
    let holder = reset_holder(repo_path, request)?;
    let repo_path = match &holder {
        Some(path) => path.as_str(),
        None => repo_path,
    };
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, &request.branch_name, &request.target_oid)?;
    require_checked_out_branch(&repo, &request.branch_name, &request.target_oid)?;
    let expected = require_expected_tip_and_clean_tree(&repo, repo_path, request)?;
    let target = resolve_commit(&repo, &request.target_oid, RESET)?;
    let expression = match request.target_expression.as_deref() {
        Some(expression) => {
            if expression.is_empty() || expression.starts_with('-') || expression.contains('\0') {
                return Err(refused(
                    &request.branch_name,
                    &request.target_oid,
                    RESET_TARGET_CHANGED.to_string(),
                ));
            }
            let resolved = repo
                .revparse_single(expression)
                .map_err(|err| git_err(RESET, err))?
                .peel_to_commit()
                .map_err(|err| git_err(RESET, err))?;
            if resolved.id() != target.id() {
                return Err(refused(
                    &request.branch_name,
                    &request.target_oid,
                    RESET_TARGET_CHANGED.to_string(),
                ));
            }
            expression
        }
        None => &request.target_oid,
    };
    if request.mode != ResetMode::Hard {
        require_dropped_commits_unpushed(&repo, request, target.id())?;
        let commit =
            reset_and_land(&repo, request, environment, expected, target.id(), expression)?;
        return Ok(ResetOutcome { commit, discard: DiscardCaptureOutcome::default() });
    }
    let head_tree = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .and_then(|commit| commit.tree())
        .map_err(|err| git_err(RESET, err))?;
    let target_tree = target.tree().map_err(|err| git_err(RESET, err))?;
    let (workdir_paths, staged_paths) = reset_hard_affected_paths(&repo, &head_tree, &target_tree)?;
    let mut after = Files::new();
    for path in workdir_paths.union(&staged_paths) {
        match target_tree.get_path(Path::new(OsStr::from_bytes(path))) {
            Ok(entry) if entry.kind() != Some(ObjectType::Tree) => {
                after.insert(path.clone(), (entry.id(), entry.filemode() as u32));
            }
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(RESET, error)),
        }
    }
    let (commit, discard) = capture_around(
        &repo,
        DiscardRequest {
            operation: DiscardOperation::ResetHard,
            workdir_paths,
            staged_paths,
            after,
            environment,
            confirm_without_backup: request.confirm_without_backup,
            confirmed_unsaved_paths: request.confirmed_unsaved_paths.clone(),
        },
        || reset_and_land(&repo, request, environment, expected, target.id(), expression),
    )?;
    Ok(ResetOutcome { commit, discard })
}

fn reset_and_land(
    repo: &Repository,
    request: &ResetRequest,
    environment: GitEnvironmentPolicy,
    expected: Option<Oid>,
    target: Oid,
    expression: &str,
) -> Result<CommitOutcome, Error> {
    if let Some(expected) = expected {
        swap_tip(repo, request, expected, target)?;
    }
    let mut command = worktree_git_command();
    select_repository_location(&mut command, repo, environment)?;
    let reset = command
        .args([GIT_RESET, reset_flag(request.mode), GIT_NO_RECURSE_SUBMODULES])
        .arg(expression)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| spawn_error(RESET, &err))
        .and_then(|output| require_reset_success(&output));
    if let Err(err) = reset {
        if let Some(expected) = expected {
            swap_tip(repo, request, target, expected)?;
        }
        return Err(err);
    }
    let reflog = repo.reflog(HEAD_REF).map_err(|err| git_err(RESET, err))?;
    let entry = reflog.get(0).ok_or_else(|| Error::Git {
        operation: RESET,
        detail: MISSING_RESET_REFLOG_ENTRY.to_string(),
    })?;
    Ok(CommitOutcome { commit_oid: entry.id_new().to_string(), stdout: None, stderr: None })
}

pub fn reset_holder(repo_path: &str, request: &ResetRequest) -> Result<Option<String>, Error> {
    if request.expected_oid.is_none() {
        return Ok(None);
    }
    let mut holders = list_worktrees(repo_path)?.into_iter().filter(|worktree| {
        !worktree.prunable && worktree.branch_name.as_deref() == Some(&request.branch_name)
    });
    let Some(holder) = holders.next() else {
        return Ok(None);
    };
    if holders.next().is_some() {
        return Err(refused(
            &request.branch_name,
            &request.target_oid,
            AMBIGUOUS_HOLDER.to_string(),
        ));
    }
    if holder.is_current {
        return Ok(None);
    }
    if holder.locked {
        return Err(refused(&request.branch_name, &request.target_oid, LOCKED_HOLDER.to_string()));
    }
    Ok(Some(holder.path))
}

fn swap_tip(
    repo: &Repository,
    request: &ResetRequest,
    expected: Oid,
    target: Oid,
) -> Result<(), Error> {
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.branch_name);
    repo.reference_matching(&branch_ref, target, true, expected, RESET_REFLOG).map_err(|err| {
        if matches!(err.code(), ErrorCode::Modified | ErrorCode::Locked) {
            refused(&request.branch_name, &request.target_oid, STALE_TIP.to_string())
        } else {
            git_err(RESET, err)
        }
    })?;
    Ok(())
}

fn require_expected_tip_and_clean_tree(
    repo: &Repository,
    repo_path: &str,
    request: &ResetRequest,
) -> Result<Option<Oid>, Error> {
    let Some(expected) = request.expected_oid.as_deref() else {
        return Ok(None);
    };
    let expected = validated_oid(expected)?;
    let tip = repo
        .head()
        .map_err(|err| git_err(RESET, err))?
        .peel_to_commit()
        .map_err(|err| git_err(RESET, err))?;
    if tip.id() != expected {
        return Err(refused(
            &request.branch_name,
            &request.target_oid,
            format!("{STALE_TIP}: {tip_id}", tip_id = tip.id()),
        ));
    }
    if let Some((paths, omitted)) = blocking_dirty_paths(repo_path, DirtyScope::Any)? {
        return Err(Error::BranchIntegration {
            reason: BranchIntegrationRejection::DirtyTarget { paths, omitted },
        });
    }
    Ok(Some(expected))
}

fn require_dropped_commits_unpushed(
    repo: &Repository,
    request: &ResetRequest,
    target: Oid,
) -> Result<(), Error> {
    let head = repo.refname_to_id(HEAD_REF).map_err(|error| git_err(RESET, error))?;
    if crate::branch_containment::published_ranges(repo, &[head], &[target])?.is_empty() {
        return Ok(());
    }
    Err(refused(&request.branch_name, &request.target_oid, PUSHED_COMMIT.to_string()))
}

fn require_reset_success(output: &Output) -> Result<(), Error> {
    if output.status.success() {
        return Ok(());
    }
    let detail: String =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(Error::Git {
        operation: RESET,
        detail: if detail.is_empty() { GIT_RESET_FAILED.to_string() } else { detail },
    })
}

pub fn reset_hard_consequence(
    repo_path: &str,
    branch_name: &str,
    target_oid: &str,
) -> Result<OperationConsequence, Error> {
    validate_branch_name(branch_name, target_oid)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, branch_name, target_oid)?;
    require_checked_out_branch(&repo, branch_name, target_oid)?;
    let target = resolve_commit(&repo, target_oid, RESET_CONSEQUENCE)?;
    let (discarded_commits, commits_truncated) = unreachable_commits(&repo, target.id())?;
    let diff = workdir_diff(&repo, target_oid)?;
    let (discarded_paths, paths_truncated) = bounded_diff_paths(&diff)?;
    Ok(OperationConsequence {
        remote_rewrite: None,
        operation: DestructiveOperation::ResetHard {
            branch_name: branch_name.to_string(),
            target_oid: target.id().to_string(),
        },
        discarded_commits,
        deleted_refs: Vec::new(),
        discarded_paths,
        changed_paths: Vec::new(),
        removed_worktree_paths: Vec::new(),
        truncated: commits_truncated || paths_truncated,
        blockers: Vec::new(),
        loss: None,
        branches_above: Vec::new(),
        landed: Vec::new(),
        signatures: Default::default(),
    })
}

pub(crate) type PathSet = BTreeSet<Vec<u8>>;

pub(crate) fn reset_hard_affected_paths(
    repo: &Repository,
    head_tree: &Tree<'_>,
    target_tree: &Tree<'_>,
) -> Result<(PathSet, PathSet), Error> {
    let index = repo.index().map_err(|err| git_err(RESET, err))?;
    let staged = diff_paths(
        &repo
            .diff_tree_to_index(Some(head_tree), Some(&index), None)
            .map_err(|err| git_err(RESET, err))?,
    );
    let mut dirty = diff_paths(
        &repo
            .diff_tree_to_workdir_with_index(Some(head_tree), None)
            .map_err(|err| git_err(RESET, err))?,
    );
    dirty.extend(staged.iter().cloned());
    dirty.extend(resized_paths(repo, &index)?);
    dirty.extend(marked_changes(repo, &index)?);
    let mut workdir = dirty.clone();
    for path in &dirty {
        workdir.extend(standing(repo, path)?);
    }
    let change = repo
        .diff_tree_to_tree(Some(head_tree), Some(target_tree), None)
        .map_err(|err| git_err(RESET, err))?;
    for delta in change.deltas().filter(|delta| delta.status() == Delta::Added) {
        let Some(path) = delta.new_file().path_bytes().filter(|path| !dirty.contains(*path)) else {
            continue;
        };
        for overwritten in standing(repo, path)? {
            if dirty.contains(&overwritten) || !is_tracked_file(head_tree, &overwritten)? {
                workdir.extend([path.to_vec(), overwritten]);
            }
        }
    }
    Ok((workdir, staged))
}

pub(crate) fn resized_paths(repo: &Repository, index: &Index) -> Result<PathSet, Error> {
    let root = repo.workdir().ok_or_else(|| Error::Validation {
        reason: shared_errors::BARE_REPOSITORY_SENTENCE.to_owned(),
    })?;
    let mut resized = PathSet::new();
    for entry in index.iter().filter(|entry| entry.file_size != 0) {
        match std::fs::symlink_metadata(root.join(OsStr::from_bytes(&entry.path))) {
            Ok(metadata) if metadata.is_dir() || metadata.len() as u32 == entry.file_size => {}
            Ok(_) => {
                resized.insert(entry.path);
            }
            Err(error) if is_absent(&error) => {}
            Err(error) => {
                return Err(Error::Repo {
                    operation: RESET,
                    path: Some(root.to_path_buf()),
                    detail: error.to_string(),
                });
            }
        }
    }
    Ok(resized)
}

fn is_tracked_file(tree: &Tree<'_>, path: &[u8]) -> Result<bool, Error> {
    match tree.get_path(Path::new(OsStr::from_bytes(path))) {
        Ok(entry) => Ok(entry.kind() == Some(ObjectType::Blob)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(RESET, error)),
    }
}

pub(crate) fn diff_paths(diff: &Diff<'_>) -> PathSet {
    diff.deltas()
        .flat_map(|delta| [delta.old_file().path_bytes(), delta.new_file().path_bytes()])
        .flatten()
        .map(<[u8]>::to_vec)
        .collect()
}

pub(crate) fn bounded_diff_paths(diff: &Diff<'_>) -> Result<(Vec<String>, bool), Error> {
    let mut paths = BTreeSet::new();
    let mut truncated = false;
    for delta in diff.deltas() {
        if paths.len() >= MAX_CONSEQUENCE_ENTRIES {
            truncated = true;
            break;
        }
        let old_path = delta.old_file().path_bytes();
        let new_path = delta.new_file().path_bytes();
        if old_path.is_none() && new_path.is_none() {
            return Err(Error::Diff { detail: MISSING_DELTA_PATH.to_string() });
        }
        for path in old_path.into_iter().chain(new_path) {
            paths.insert(crate::path_identity::encode(path));
        }
    }
    Ok((paths.into_iter().collect(), truncated))
}

pub(crate) fn resolve_commit<'repo>(
    repo: &'repo Repository,
    oid: &str,
    operation: &'static str,
) -> Result<Commit<'repo>, Error> {
    let oid = validated_oid(oid)?;
    repo.find_commit(oid).map_err(|err| git_err(operation, err))
}

const fn reset_flag(mode: ResetMode) -> &'static str {
    match mode {
        ResetMode::Soft => GIT_SOFT,
        ResetMode::Mixed => GIT_MIXED,
        ResetMode::Hard => GIT_HARD,
    }
}

fn dropped_walk<'r>(
    repo: &'r Repository,
    target: Oid,
    operation: &'static str,
) -> Result<Revwalk<'r>, Error> {
    let mut walk = repo.revwalk().map_err(|err| git_err(operation, err))?;
    walk.push_head().map_err(|err| git_err(operation, err))?;
    walk.hide(target).map_err(|err| git_err(operation, err))?;
    Ok(walk)
}

fn unreachable_commits(repo: &Repository, target: Oid) -> Result<(Vec<CommitNode>, bool), Error> {
    bounded_commits(repo, dropped_walk(repo, target, RESET_CONSEQUENCE)?, RESET_CONSEQUENCE)
}

pub(crate) fn bounded_commits(
    repo: &Repository,
    mut walk: Revwalk<'_>,
    operation: &'static str,
) -> Result<(Vec<CommitNode>, bool), Error> {
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|err| git_err(operation, err))?;
    let mut commits = Vec::new();
    for oid in walk {
        if commits.len() >= MAX_CONSEQUENCE_ENTRIES {
            return Ok((commits, true));
        }
        let oid = oid.map_err(|err| git_err(operation, err))?;
        commits.push(commit_node(repo, oid)?);
    }
    Ok((commits, false))
}

fn validate_branch_name(branch_name: &str, target_oid: &str) -> Result<(), Error> {
    if !local_branch_name_is_valid(branch_name).map_err(|err| git_err(RESET, err))? {
        return Err(refused(branch_name, target_oid, INVALID_BRANCH.to_string()));
    }
    Ok(())
}

fn require_clean_operation(
    repo: &Repository,
    branch_name: &str,
    target_oid: &str,
) -> Result<(), Error> {
    crate::ref_transaction::refuse_branch_use(repo, branch_name, |admin| admin == repo.path())
        .map_err(|error| match error {
            Error::WorktreeBranchCheckedOut { worktree_path, .. } => refused(
                branch_name,
                target_oid,
                format!("{CHECKED_OUT_ELSEWHERE}: {worktree_path}"),
            ),
            error => error,
        })?;
    if repository_operation_in_progress(repo)? {
        return Err(refused(branch_name, target_oid, ACTIVE_OPERATION.to_string()));
    }
    Ok(())
}

fn require_checked_out_branch(
    repo: &Repository,
    branch_name: &str,
    target_oid: &str,
) -> Result<(), Error> {
    if repo.head_detached().map_err(|err| git_err(RESET, err))? {
        return Err(refused(branch_name, target_oid, DETACHED_HEAD.to_string()));
    }
    let head = repo.head().map_err(|err| git_err(RESET, err))?;
    let current = head.shorthand().map_err(|err| git_err(RESET, err))?;
    if current == branch_name {
        return Ok(());
    }
    Err(refused(branch_name, target_oid, NOT_CHECKED_OUT.to_string()))
}

fn refused(branch_name: &str, target_oid: &str, detail: String) -> Error {
    Error::ResetRefused {
        branch_name: branch_name.to_string(),
        target_oid: target_oid.to_string(),
        detail,
    }
}
