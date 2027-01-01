use git2::{BranchType, ErrorCode, Oid};
use shared_errors::Error;
use shared_types::{BranchFastForwardOutcome, BranchFastForwardRequest};
use std::path::Path;
use text_sources::copy;

use crate::GitEnvironmentPolicy;
use crate::branch_fast_forward_tip::{STALE_BRANCH, confirm_up_to_date};
use crate::merge::fast_forward_merge;
use crate::merge_cleanup::{SubmoduleStatus, linked_worktree_has_changes};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_admitted_linked_worktree, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::validation::local_branch_name_is_valid;
use crate::worktrees::list_worktrees;

const OPERATION: &str = "fast_forward_branch";
const REFLOG_MESSAGE: &str = "gitvane: fast-forward branch";
const MISSING_BRANCH: &str = "the local branch does not exist";
const MISSING_UPSTREAM: &str = "no target was supplied and the branch has no upstream";
const DIRTY_WORKTREE: &str = "the worktree has local changes";
const NON_FAST_FORWARD: &str = "the current tip is not an ancestor of the target";
const INVALID_TIP: &str = "the branch does not point to a commit";
const UNKNOWN_WORKTREE_HEAD: &str = "worktree HEAD cannot be determined";
const WORKTREE_SCAN_FAILED: &str = "worktree scan failed";
const HEAD_REF: &str = "HEAD";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const HEAD_FILE: &str = "HEAD";
const SYMBOLIC_REF_PREFIX: &str = "ref: ";
const UNREADABLE_SEPARATOR: &str = ", ";

pub fn fast_forward_branch(
    repo_path: &str,
    request: &BranchFastForwardRequest,
) -> Result<BranchFastForwardOutcome, Error> {
    let name = &request.branch_name;
    if name.is_empty()
        || name.as_bytes().contains(&0)
        || !local_branch_name_is_valid(name).map_err(|error| git_err(OPERATION, error))?
    {
        return Err(refused(name, copy::INVALID_BRANCH));
    }
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo)? {
        return Err(refused(name, copy::OPERATION_IN_PROGRESS));
    }
    let branch = repo.find_branch(name, BranchType::Local).map_err(|error| {
        if error.code() == ErrorCode::NotFound {
            refused(name, MISSING_BRANCH)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    crate::ref_transaction::refuse_branch_use(&repo, name, |_| true)
        .map_err(|error| refused(name, &error.to_string()))?;
    let scan = scan_worktrees(repo_path, name)?;
    let mut unreadable_worktrees = scan.unreadable;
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
        let expected = crate::validation::parse_repository_oid(&repo, expected)
            .map_err(|_| Error::RevisionInvalid { revision: expected.clone() })?;
        if expected != previous {
            return Err(refused(name, STALE_BRANCH));
        }
    }
    let target = match &request.target {
        Some(target) => {
            let oid = crate::revision::resolve_revision(repo_path, target)?;
            crate::validation::parse_repository_oid(&repo, &oid)
                .map_err(|_| Error::RevisionInvalid { revision: oid })?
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
    if up_to_date {
        confirm_up_to_date(&repo, &branch_ref, name, target)?;
    } else if let Some(path) = scan.occupant {
        fast_forward_occupied(&path, &branch_ref, name, previous, target)?;
    } else {
        unreadable_worktrees = scan_worktrees(repo_path, name)?.unreadable;
        crate::ref_transaction::refuse_checked_out_branch(&repo, name)
            .map_err(|error| refused(name, &error.to_string()))?;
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
        unreadable_worktrees,
    })
}

struct WorktreeScan {
    unreadable: Vec<String>,
    occupant: Option<String>,
}

fn fast_forward_occupied(
    path: &str,
    branch_ref: &str,
    name: &str,
    previous: Oid,
    target: Oid,
) -> Result<(), Error> {
    let linked = open_repository(path)?;
    crate::ref_transaction::refuse_branch_use(&linked, name, |admin| admin == linked.path())
        .map_err(|error| refused(name, &error.to_string()))?;
    if repository_operation_in_progress(&linked)? {
        return Err(refused(
            name,
            &format!(
                "{OPERATION_IN_PROGRESS}: {path}",
                OPERATION_IN_PROGRESS = copy::OPERATION_IN_PROGRESS
            ),
        ));
    }
    let changed = linked_worktree_has_changes(
        &linked,
        GitEnvironmentPolicy::HonourCaller,
        false,
        SubmoduleStatus::Include,
    )?;
    if changed {
        return Err(refused(name, &format!("{DIRTY_WORKTREE}: {path}")));
    }
    if !fast_forward_merge(path, branch_ref, previous, target, GitEnvironmentPolicy::HonourCaller)?
    {
        return Err(refused(name, STALE_BRANCH));
    }
    Ok(())
}

fn occupied(branch_name: &str, path: &str) -> Error {
    refused(branch_name, &format!("branch is checked out in worktree {path}"))
}

fn scan_worktrees(repo_path: &str, branch_name: &str) -> Result<WorktreeScan, Error> {
    let worktrees = list_worktrees(repo_path)
        .map_err(|error| refused(branch_name, &format!("{WORKTREE_SCAN_FAILED}: {error}")))?;
    let mut unreadable = Vec::new();
    let mut unknown_head = Vec::new();
    let mut occupant = None;
    for worktree in worktrees {
        if worktree.branch_name.as_deref() == Some(branch_name) {
            if worktree.unavailable_reason.is_some() {
                return Err(occupied(branch_name, &worktree.path));
            }
            occupant.get_or_insert(worktree.path);
            continue;
        }
        if worktree.unavailable_reason.is_some() {
            if worktree.branch_name.is_none() && worktree.head_oid.is_none() {
                unknown_head.push(worktree.path.clone());
            }
            unreadable.push(worktree.path);
            continue;
        }
        if worktree.branch_name.is_none()
            && worktree.head_oid.is_none()
            && !unborn_main_head_points_elsewhere(&worktree.path, branch_name)?
        {
            return Err(refused(
                branch_name,
                &format!("{UNKNOWN_WORKTREE_HEAD}: {}", worktree.path),
            ));
        }
    }
    if !unknown_head.is_empty() && registrations_may_hold_branch(repo_path, branch_name)? {
        return Err(refused(
            branch_name,
            &format!("{UNKNOWN_WORKTREE_HEAD}: {}", unknown_head.join(UNREADABLE_SEPARATOR)),
        ));
    }
    Ok(WorktreeScan { unreadable, occupant })
}

fn registrations_may_hold_branch(repo_path: &str, branch_name: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let root = repo.commondir().join(WORKTREE_ADMIN_DIR);
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(scan_refusal(branch_name, &root, &error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| scan_refusal(branch_name, &root, &error))?;
        let head_path = entry.path().join(HEAD_FILE);
        let head = std::fs::read_to_string(&head_path).map_err(|error| {
            refused(
                branch_name,
                &format!("{UNKNOWN_WORKTREE_HEAD}: {}: {error}", head_path.display()),
            )
        })?;
        if head_may_hold_branch(head.trim(), branch_name) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn head_may_hold_branch(head: &str, branch_name: &str) -> bool {
    match head.strip_prefix(SYMBOLIC_REF_PREFIX) {
        Some(reference) => reference == format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}"),
        None => crate::validation::parse_oid(head).is_err(),
    }
}

fn unborn_main_head_points_elsewhere(path: &str, branch_name: &str) -> Result<bool, Error> {
    let repo = open_admitted_linked_worktree(Path::new(path), OPERATION).map_err(|error| {
        refused(branch_name, &format!("{UNKNOWN_WORKTREE_HEAD}: {path}: {error}"))
    })?;
    if repo.is_worktree() {
        return Ok(false);
    }
    let symbolic_target = repo
        .find_reference(HEAD_REF)
        .and_then(|head| head.symbolic_target().map(|target| target.map(str::to_owned)))
        .map_err(|error| {
            refused(branch_name, &format!("{UNKNOWN_WORKTREE_HEAD}: {path}: {error}"))
        })?;
    let Some(target) = symbolic_target else {
        return Ok(false);
    };
    if target == format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}") {
        return Ok(false);
    }
    match repo.find_reference(&target) {
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Ok(_) => Ok(false),
        Err(error) => {
            Err(refused(branch_name, &format!("{UNKNOWN_WORKTREE_HEAD}: {path}: {error}")))
        }
    }
}

fn scan_refusal(branch_name: &str, root: &Path, error: &std::io::Error) -> Error {
    refused(branch_name, &format!("{WORKTREE_SCAN_FAILED}: {}: {error}", root.display()))
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchFastForwardRefused {
        branch_name: branch_name.to_owned(),
        detail: detail.to_owned(),
    }
}
