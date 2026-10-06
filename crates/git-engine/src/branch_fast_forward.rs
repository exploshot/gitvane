use git2::{BranchType, ErrorCode, Oid};
use shared_errors::Error;
use shared_types::{BranchFastForwardOutcome, BranchFastForwardRequest};

use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};
use crate::validation::{local_branch_name_is_valid, repository_operation_in_progress};
use crate::worktrees::list_worktrees;

const OPERATION: &str = "fast_forward_branch";
const REFLOG_MESSAGE: &str = "gitvane: fast-forward branch";
const INVALID_BRANCH: &str = "the name is not a valid local branch";
const MISSING_BRANCH: &str = "the local branch does not exist";
const MISSING_UPSTREAM: &str = "no target was supplied and the branch has no upstream";
const OPERATION_IN_PROGRESS: &str = "a repository operation is in progress";
const NON_FAST_FORWARD: &str = "the current tip is not an ancestor of the target";
const STALE_BRANCH: &str = "the branch moved since its tip was observed";
const INVALID_TIP: &str = "the branch does not point to a commit";

pub fn fast_forward_branch(
    repo_path: &str,
    request: &BranchFastForwardRequest,
) -> Result<BranchFastForwardOutcome, Error> {
    let name = &request.branch_name;
    if name.is_empty()
        || name.as_bytes().contains(&0)
        || !local_branch_name_is_valid(name).map_err(|error| git_err(OPERATION, error))?
    {
        return Err(refused(name, INVALID_BRANCH));
    }
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo) {
        return Err(refused(name, OPERATION_IN_PROGRESS));
    }
    let branch = repo.find_branch(name, BranchType::Local).map_err(|error| {
        if error.code() == ErrorCode::NotFound {
            refused(name, MISSING_BRANCH)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    if let Some(worktree) = list_worktrees(repo_path)?
        .into_iter()
        .find(|worktree| worktree.branch_name.as_deref() == Some(name))
    {
        return Err(Error::BranchFastForwardRefused {
            branch_name: name.clone(),
            detail: format!("branch is checked out in worktree {}", worktree.path),
        });
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{name}");
    let previous = branch.get().target().ok_or_else(|| refused(name, INVALID_TIP))?;
    repo.find_commit(previous).map_err(|error| {
        if error.code() == ErrorCode::NotFound || error.code() == ErrorCode::Invalid {
            refused(name, INVALID_TIP)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    if let Some(expected) = &request.expected_tip_oid {
        let expected = Oid::from_str(expected)
            .map_err(|_| Error::RevisionInvalid { revision: expected.clone() })?;
        if expected != previous {
            return Err(refused(name, STALE_BRANCH));
        }
    }
    let target = match &request.target {
        Some(target) => {
            let oid = crate::revision::resolve_revision(repo_path, target)?;
            Oid::from_str(&oid).map_err(|_| Error::RevisionInvalid { revision: oid })?
        }
        None => {
            let upstream = branch.upstream().map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    refused(name, MISSING_UPSTREAM)
                } else {
                    git_err(OPERATION, error)
                }
            })?;
            upstream.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id()
        }
    };
    let up_to_date = previous == target;
    if !up_to_date
        && !repo.graph_descendant_of(target, previous).map_err(|error| git_err(OPERATION, error))?
    {
        return Err(refused(name, NON_FAST_FORWARD));
    }
    if !up_to_date {
        repo.reference_matching(&branch_ref, target, true, previous, REFLOG_MESSAGE).map_err(
            |error| {
                if error.code() == ErrorCode::Modified || error.code() == ErrorCode::Locked {
                    refused(name, STALE_BRANCH)
                } else {
                    git_err(OPERATION, error)
                }
            },
        )?;
    }
    Ok(BranchFastForwardOutcome {
        branch_name: name.clone(),
        previous_oid: previous.to_string(),
        target_oid: target.to_string(),
        up_to_date,
    })
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchFastForwardRefused {
        branch_name: branch_name.to_owned(),
        detail: detail.to_owned(),
    }
}
