use crate::repository::git_err;
use crate::validation::validated_oid;
use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, Result};
use shared_types::{
    DestructiveOperation, OperationConsequence, RefKind, RemoteRewrite,
    WorktreeRemoveWithBranchRequest,
};

use crate::{
    history_edit::preview_drop_commit, reset::reset_hard_consequence,
    revert::revert_commit_consequence, worktrees::preview_worktree_removal_with_branch,
};

pub(crate) const MAX_CONSEQUENCE_ENTRIES: usize = 5_000;

pub fn preview_destructive_operation(
    repo_path: &str,
    operation: &DestructiveOperation,
) -> Result<OperationConsequence> {
    let mut preview = match operation {
        DestructiveOperation::HistoryEdit { .. } | DestructiveOperation::RewriteRange { .. } => {
            Ok(OperationConsequence {
                operation: operation.clone(),
                remote_rewrite: None,
                discarded_commits: Vec::new(),
                deleted_refs: Vec::new(),
                discarded_paths: Vec::new(),
                changed_paths: Vec::new(),
                removed_worktree_paths: Vec::new(),
                truncated: false,
                blockers: Vec::new(),
            })
        }
        DestructiveOperation::ResetHard { branch_name, target_oid } => {
            reset_hard_consequence(repo_path, branch_name, target_oid)
        }
        DestructiveOperation::DropCommit { commit_oid } => {
            preview_drop_commit(repo_path, commit_oid)
        }
        DestructiveOperation::RevertCommit { commit_oid, mainline_parent_index } => {
            revert_commit_consequence(repo_path, commit_oid, *mainline_parent_index)
        }
        DestructiveOperation::RemoveWorktreeWithBranch { worktree_path, branch_name } => {
            preview_worktree_removal_with_branch(
                repo_path,
                &WorktreeRemoveWithBranchRequest {
                    worktree_path: worktree_path.clone(),
                    branch_name: branch_name.clone(),
                },
            )
        }
    }?;
    let repo = crate::repository::open_repository(repo_path)?;
    let range = match operation {
        DestructiveOperation::DropCommit { commit_oid } => {
            let commit = repo.find_commit(validated_oid(commit_oid)?).map_err(git_error)?;
            Some((
                repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?.id(),
                commit.parent_ids().next().into_iter().collect(),
            ))
        }
        DestructiveOperation::HistoryEdit { edit } => {
            let target = validated_oid(crate::history_edit::edit_commit_oid(edit))?;
            let base = crate::history_edit::rewrite_base(&repo, edit, target)?;
            Some((
                repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?.id(),
                vec![base],
            ))
        }
        DestructiveOperation::RewriteRange { upstream_oid, head_oid } => {
            let head = validated_oid(head_oid)?;
            let base = match upstream_oid {
                Some(base) => vec![validated_oid(base)?],
                None => repo.find_commit(head).map_err(git_error)?.parent_ids().collect(),
            };
            Some((head, base))
        }
        _ => None,
    };
    if let Some((head, base)) = range {
        preview.remote_rewrite = Some(remote_rewrite(repo_path, &repo, head, &base)?);
    }
    Ok(preview)
}

const PREVIEW: &str = "preview_destructive_operation";
const RANGE_LIMIT: &str = "rewrite preview exceeds the commit limit";
const FETCH_HEAD: &str = "FETCH_HEAD";
const FETCH_TIME_FORMAT: &str = "%Y-%m-%d %H:%M UTC";

fn remote_rewrite(path: &str, repo: &Repository, head: Oid, base: &[Oid]) -> Result<RemoteRewrite> {
    use crate::branch_containment::range_walk;
    let commits = range_walk(repo, head, base, &[])?
        .take(MAX_CONSEQUENCE_ENTRIES + 1)
        .map(|oid| oid.map_err(git_error))
        .collect::<Result<Vec<_>>>()?;
    if commits.len() > MAX_CONSEQUENCE_ENTRIES {
        return Err(Error::Validation { reason: RANGE_LIMIT.to_owned() });
    }
    let identity = crate::get_commit_identity(path, crate::GitEnvironmentPolicy::ScrubInherited)?;
    let mut own_branch = identity.is_some() && !commits.is_empty();
    for oid in &commits {
        let commit = repo.find_commit(*oid).map_err(git_error)?;
        let author = commit.author();
        let name = author.name().map_err(git_error)?;
        let email = author.email().map_err(git_error)?;
        own_branch &= identity
            .as_ref()
            .is_some_and(|identity| identity.name == name && identity.email == email);
    }
    let refs = crate::branches::list_branch_refs(path)?;
    let mut tips = Vec::new();
    let mut branches = std::collections::BTreeMap::new();
    let mut touches_default_branch = false;
    let mut has_default_ref = false;
    let head_ref = repo.head().map_err(git_error)?;
    let head_name = head_ref.shorthand().map_err(git_error)?;
    for branch in refs.iter().filter(|branch| matches!(branch.kind, RefKind::RemoteBranch)) {
        let tip = validated_oid(&branch.target_sha)?;
        let unpublished = count_walk(range_walk(repo, head, base, &[tip])?)?;
        let count = commits.len().saturating_sub(unpublished);
        tips.push(tip);
        if let Some(remote) = &branch.remote_name {
            match repo.find_reference(&format!("refs/remotes/{remote}/HEAD")) {
                Ok(reference) => {
                    let target = reference.symbolic_target().map_err(git_error)?;
                    has_default_ref |= target.is_some();
                    let local =
                        branch.name.strip_prefix(remote).and_then(|name| name.strip_prefix('/'));
                    touches_default_branch |= target == Some(branch.full_name.as_str())
                        && (count > 0 || local == Some(head_name))
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(PREVIEW, error)),
            }
        }
        if count > 0 {
            branches.insert(branch.name.clone(), count);
        }
    }
    let unpublished = count_walk(range_walk(repo, head, base, &tips)?)?;
    let last_fetched_at = match std::fs::metadata(repo.commondir().join(FETCH_HEAD)) {
        Ok(metadata) => {
            let seconds = metadata
                .modified()
                .map_err(preview_error)?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(preview_error)?
                .as_secs();
            let moment =
                jiff::Timestamp::from_second(i64::try_from(seconds).map_err(preview_error)?)
                    .map_err(preview_error)?
                    .to_zoned(jiff::tz::TimeZone::UTC);
            Some(jiff::fmt::strtime::format(FETCH_TIME_FORMAT, &moment).map_err(preview_error)?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(Error::Git { operation: PREVIEW, detail: error.to_string() }),
    };
    Ok(RemoteRewrite {
        published_commits: commits.len().saturating_sub(unpublished),
        branches,
        last_fetched_at,
        touches_default_branch: has_default_ref.then_some(touches_default_branch),
        own_branch: own_branch && has_default_ref && !touches_default_branch,
    })
}

fn count_walk(mut walk: git2::Revwalk<'_>) -> Result<usize> {
    walk.try_fold(0, |count, oid| {
        oid.map_err(git_error)?;
        Ok(count + 1)
    })
}

fn git_error(error: git2::Error) -> Error {
    git_err(PREVIEW, error)
}

fn preview_error(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: PREVIEW, detail: error.to_string() }
}
