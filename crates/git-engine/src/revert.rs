use std::collections::BTreeSet;

use git2::{build::CheckoutBuilder, Commit, Index, Repository, Status, StatusOptions};
use shared_errors::Error;
use shared_types::{
    CommitOutcome, ConsequenceBlocker, DestructiveOperation, OperationConsequence, RevertRequest,
};

use crate::{
    commit_graph::commit_node,
    diff::tree_diff,
    rebase::MERGE_PARENT_THRESHOLD,
    repository::{git_err, open_repository},
    reset::{bounded_diff_paths, resolve_commit},
    validation::repository_operation_in_progress,
};

const REVERT: &str = "revert_commit";
const REVERT_CONSEQUENCE: &str = "revert_commit_consequence";
const HEAD_REF: &str = "HEAD";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const UNBORN_HEAD: &str = "revert requires a committed HEAD";
const DIRTY_WORKTREE: &str = "revert requires a clean index and working tree";
const MISSING_IDENTITY: &str = "commit identity is not configured";
const MISSING_SUMMARY: &str = "reverted commit has no summary";
const PARENT_COUNT_OVERFLOW: &str = "commit parent count exceeds the mainline index range";
const NON_UTF8_CONFLICT_PATH: &str = "conflicted path is not UTF-8";
const SUBJECT_PREFIX: &str = "Revert \"";
const SUBJECT_SUFFIX: &str = "\"";
const BODY_PREFIX: &str = "This reverts commit ";
const BODY_SUFFIX: &str = ".";
const MESSAGE_SEPARATOR: &str = "\n\n";
const MESSAGE_TERMINATOR: &str = "\n";
const FIRST_MAINLINE_INDEX: u32 = 1;
const NON_MERGE_MAINLINE: u32 = 0;

pub fn revert_commit(repo_path: &str, request: &RevertRequest) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, &request.commit_oid)?;
    let target = resolve_commit(&repo, &request.commit_oid, REVERT)?;
    let mainline = validated_mainline(&target, &request.commit_oid, request.mainline_parent_index)?;
    let head = head_commit(&repo, &request.commit_oid)?;
    require_clean_worktree(&repo, &request.commit_oid)?;
    let signature = repo.signature().map_err(|_| refused(&request.commit_oid, MISSING_IDENTITY))?;
    let message = revert_message(&target, &request.commit_oid)?;
    let mut index =
        repo.revert_commit(&target, &head, mainline, None).map_err(|err| git_err(REVERT, err))?;
    if index.has_conflicts() {
        return Err(Error::RevertConflict {
            commit_oid: request.commit_oid.clone(),
            paths: conflict_paths(&index)?,
        });
    }
    let tree_oid = index.write_tree_to(&repo).map_err(|err| git_err(REVERT, err))?;
    let tree = repo.find_tree(tree_oid).map_err(|err| git_err(REVERT, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe();
    repo.checkout_tree(tree.as_object(), Some(&mut checkout))
        .map_err(|err| git_err(REVERT, err))?;
    let oid = repo
        .commit(Some(HEAD_REF), &signature, &signature, &message, &tree, &[&head])
        .map_err(|err| git_err(REVERT, err))?;
    Ok(CommitOutcome { commit_oid: oid.to_string() })
}

pub fn revert_commit_consequence(
    repo_path: &str,
    commit_oid: &str,
    mainline_parent_index: u32,
) -> Result<OperationConsequence, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, commit_oid)?;
    let target = resolve_commit(&repo, commit_oid, REVERT_CONSEQUENCE)?;
    validated_mainline(&target, commit_oid, mainline_parent_index)?;
    let parent = mainline_parent(&target, mainline_parent_index)?;
    let diff = tree_diff(&repo, Some(&target.id().to_string()), &parent.id().to_string(), None)?;
    let (changed_paths, truncated) = bounded_diff_paths(&diff)?;
    let blockers = if has_uncommitted_changes(&repo)? {
        vec![ConsequenceBlocker::DirtyWorktree]
    } else {
        Vec::new()
    };
    Ok(OperationConsequence {
        operation: DestructiveOperation::RevertCommit {
            commit_oid: target.id().to_string(),
            mainline_parent_index,
        },
        discarded_commits: vec![commit_node(&repo, target.id())?],
        deleted_refs: Vec::new(),
        discarded_paths: Vec::new(),
        changed_paths,
        removed_worktree_paths: Vec::new(),
        truncated,
        blockers,
    })
}

fn validated_mainline(
    target: &Commit<'_>,
    commit_oid: &str,
    mainline_parent_index: u32,
) -> Result<u32, Error> {
    let parent_count = u32::try_from(target.parent_count())
        .map_err(|_| refused(commit_oid, PARENT_COUNT_OVERFLOW))?;
    if mainline_parent_index < FIRST_MAINLINE_INDEX || mainline_parent_index > parent_count {
        return Err(Error::RevertMainlineInvalid {
            commit_oid: commit_oid.to_string(),
            mainline_parent_index,
            parent_count,
        });
    }
    if target.parent_count() > MERGE_PARENT_THRESHOLD {
        return Ok(mainline_parent_index);
    }
    Ok(NON_MERGE_MAINLINE)
}

fn mainline_parent<'repo>(
    target: &Commit<'repo>,
    mainline_parent_index: u32,
) -> Result<Commit<'repo>, Error> {
    let position = usize::try_from(mainline_parent_index - FIRST_MAINLINE_INDEX)
        .map_err(|_| refused(&target.id().to_string(), PARENT_COUNT_OVERFLOW))?;
    target.parent(position).map_err(|err| git_err(REVERT_CONSEQUENCE, err))
}

fn revert_message(target: &Commit<'_>, commit_oid: &str) -> Result<String, Error> {
    let summary = target
        .summary()
        .map_err(|err| git_err(REVERT, err))?
        .ok_or_else(|| refused(commit_oid, MISSING_SUMMARY))?;
    let subject = format!("{SUBJECT_PREFIX}{summary}{SUBJECT_SUFFIX}");
    let body = format!("{BODY_PREFIX}{}{BODY_SUFFIX}", target.id());
    Ok(format!("{subject}{MESSAGE_SEPARATOR}{body}{MESSAGE_TERMINATOR}"))
}

fn head_commit<'repo>(repo: &'repo Repository, commit_oid: &str) -> Result<Commit<'repo>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map_err(|err| git_err(REVERT, err)),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => {
            Err(refused(commit_oid, UNBORN_HEAD))
        }
        Err(err) => Err(git_err(REVERT, err)),
    }
}

fn conflict_paths(index: &Index) -> Result<Vec<String>, Error> {
    let mut paths = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(REVERT, err))? {
        let conflict = conflict.map_err(|err| git_err(REVERT, err))?;
        for entry in [conflict.our, conflict.their, conflict.ancestor].into_iter().flatten() {
            let path = String::from_utf8(entry.path).map_err(|_| Error::Git {
                operation: REVERT,
                detail: NON_UTF8_CONFLICT_PATH.to_string(),
            })?;
            paths.insert(path);
        }
    }
    Ok(paths.into_iter().collect())
}

fn require_clean_operation(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    if repository_operation_in_progress(repo) {
        return Err(refused(commit_oid, ACTIVE_OPERATION));
    }
    Ok(())
}

fn require_clean_worktree(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    if has_uncommitted_changes(repo)? {
        return Err(refused(commit_oid, DIRTY_WORKTREE));
    }
    Ok(())
}

fn has_uncommitted_changes(repo: &Repository) -> Result<bool, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).include_ignored(false).exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut options)).map_err(|err| git_err(REVERT, err))?;
    Ok(statuses.iter().any(|entry| entry.status() != Status::CURRENT))
}

fn refused(commit_oid: &str, detail: &str) -> Error {
    Error::RevertRefused { commit_oid: commit_oid.to_string(), detail: detail.to_string() }
}
