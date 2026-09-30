use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState, WorktreeLockStatus};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::command_failure::bounded_failure_detail;
use crate::git_environment::GitEnvironmentPolicy;
use crate::merge::command;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};
use crate::status::worktree_ignored_path_count;
use crate::worktrees::{get_worktree_state, list_worktrees};

const OPERATION: &str = "merge_cleanup";
const RECORD: &str = "gitvane-merge-cleanup.json";
const MERGE_HEAD: &str = "MERGE_HEAD";
const CURRENT_BRANCH: &str = "the current branch cannot be cleaned up";
const NOT_LOCAL_BRANCH: &str = "cleanup requires a local branch";
const TIP_MOVED: &str = "the merged branch moved after the merge started";
const NOT_MERGED: &str = "the branch tip is not an ancestor of HEAD";
const CLASSIFICATION_CHANGED: &str = "the branch classification changed after the report was read";
const BASE_MOVED: &str = "the base branch moved after the report was read";
const BASE_BRANCH: &str = "the base branch cannot be cleaned up";
const MULTIPLE_WORKTREES: &str = "the branch is checked out in multiple worktrees";
const MULTIPLE_BRANCHES: &str = "multiple local branches match MERGE_HEAD";
const NO_BRANCH: &str = "no local branch matches MERGE_HEAD";
const OPERATION_ACTIVE: &str = "another worktree has an operation in progress";
const UPDATE_REF: &str = "update-ref";
const NO_DEREF: &str = "--no-deref";
const DELETE_REF: &str = "-d";
const STATUS: &str = "status";
const PORCELAIN: &str = "--porcelain=v1";
const UNTRACKED_ALL: &str = "--untracked-files=all";
const INCLUDE_SUBMODULES: &str = "--ignore-submodules=none";
const STATUS_CONFIG: &str = "status.showUntrackedFiles=all";
const CONFIG: &str = "-c";
const GITLINK: &str = ".git";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCleanupCandidate {
    pub branch_name: String,
    pub tip_oid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BranchCleanupCondition {
    Head,
    Hygiene { base_ref: String, base_tip_oid: String, verdict: Box<BranchHygieneVerdict> },
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

fn linked_worktree_is_dirty(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let output = command(linked, environment)?
        .arg(CONFIG)
        .arg(STATUS_CONFIG)
        .arg(STATUS)
        .arg(PORCELAIN)
        .arg(UNTRACKED_ALL)
        .arg(INCLUDE_SUBMODULES)
        .output()
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if !output.status.success() {
        return Err(Error::Git {
            operation: OPERATION,
            detail: bounded_failure_detail(&output.stdout, &output.stderr),
        });
    }
    Ok(!output.stdout.is_empty())
}

pub(crate) enum CleanupWorktreeBlocker {
    Dirty,
    Ignored { count: usize },
}

pub(crate) fn cleanup_worktree_blocker(
    linked: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<CleanupWorktreeBlocker>, Error> {
    if linked_worktree_is_dirty(linked, environment)? {
        return Ok(Some(CleanupWorktreeBlocker::Dirty));
    }
    let count = worktree_ignored_path_count(linked)?;
    if count > 0 {
        return Ok(Some(CleanupWorktreeBlocker::Ignored { count }));
    }
    Ok(None)
}

fn refuse_worktree_cleanup_blocker(path: &str, blocker: CleanupWorktreeBlocker) -> Error {
    match blocker {
        CleanupWorktreeBlocker::Dirty => {
            Error::WorktreeRemoveDirty { worktree_path: path.to_owned() }
        }
        CleanupWorktreeBlocker::Ignored { count } => {
            Error::WorktreeRemoveIgnored { worktree_path: path.to_owned(), count }
        }
    }
}

fn partial_failure(path: &str, branch_name: &str, detail: String) -> Error {
    Error::WorktreeRemovalPartiallySucceeded {
        worktree_path: path.to_owned(),
        branch_name: branch_name.to_owned(),
        detail,
    }
}

fn remove_linked_worktree(linked: &Repository, path: &str, branch_name: &str) -> Result<(), Error> {
    let registration =
        git2::Worktree::open_from_repository(linked).map_err(|error| git_err(OPERATION, error))?;
    if registration.is_locked().map_err(|error| git_err(OPERATION, error))?
        != WorktreeLockStatus::Unlocked
    {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
    }
    let gitlink = std::path::Path::new(path).join(GITLINK);
    let gitlink_contents = std::fs::read(&gitlink)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if let Err(error) = std::fs::remove_dir_all(path) {
        if std::path::Path::new(path).exists() && !gitlink.exists() {
            std::fs::write(&gitlink, gitlink_contents).map_err(|restore_error| {
                partial_failure(
                    path,
                    branch_name,
                    format!("{error}; linked checkout registration failed: {restore_error}"),
                )
            })?;
        }
        return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
    }
    registration.prune(None).map_err(|error| partial_failure(path, branch_name, error.to_string()))
}

fn prune_missing_worktree(repo: &Repository, path: &str, branch_name: &str) -> Result<(), Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name
            .map_err(|error| git_err(OPERATION, error))?
            .ok_or_else(|| refused(branch_name, MULTIPLE_WORKTREES))?;
        let registration = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if registration.path().to_str() != Some(path) {
            continue;
        }
        if registration.is_locked().map_err(|error| git_err(OPERATION, error))?
            != WorktreeLockStatus::Unlocked
        {
            return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
        }
        if !registration.is_prunable(None).map_err(|error| git_err(OPERATION, error))? {
            return Err(refused(branch_name, OPERATION_ACTIVE));
        }
        return registration
            .prune(None)
            .map_err(|error| partial_failure(path, branch_name, error.to_string()));
    }
    Err(refused(branch_name, OPERATION_ACTIVE))
}

pub fn validate_merge_cleanup_branch(
    repo_path: &str,
    revision: &str,
) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let name = match revision.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(name) => name,
        None => revision,
    };
    if name.is_empty() || name.starts_with("refs/") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let branch = repo.find_branch(name, BranchType::Local).map_err(|error| {
        if error.code() == ErrorCode::NotFound || error.code() == ErrorCode::InvalidSpec {
            refused(revision, NOT_LOCAL_BRANCH)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    let branch_ref = branch.get().name().map_err(|error| git_err(OPERATION, error))?;
    if branch_ref != format!("{LOCAL_BRANCH_REF_PREFIX}{name}") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    if head.name().map_err(|error| git_err(OPERATION, error))? == branch_ref {
        return Err(refused(name, CURRENT_BRANCH));
    }
    let tip = branch.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
    if branch.get().target() != Some(tip.id()) {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    Ok(MergeCleanupCandidate { branch_name: name.to_owned(), tip_oid: tip.id().to_string() })
}

pub fn merge_cleanup_candidate(repo_path: &str) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let merge_head_text = std::fs::read_to_string(repo.path().join(MERGE_HEAD))
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let merge_head =
        Oid::from_str(merge_head_text.trim()).map_err(|error| git_err(OPERATION, error))?;
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    let mut candidate = None;
    for branch in branches {
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        if branch.get().target() != Some(merge_head) {
            continue;
        }
        let name = branch
            .name()
            .map_err(|error| git_err(OPERATION, error))?
            .ok_or_else(|| refused(MERGE_HEAD, NOT_LOCAL_BRANCH))?;
        if candidate.is_some() {
            return Err(refused(MERGE_HEAD, MULTIPLE_BRANCHES));
        }
        candidate = Some(validate_merge_cleanup_branch(repo_path, name)?);
    }
    candidate.ok_or_else(|| refused(MERGE_HEAD, NO_BRANCH))
}

fn record_path(repo: &Repository) -> std::path::PathBuf {
    repo.path().join(RECORD)
}

pub fn record_merge_cleanup(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let data = serde_json::to_vec(candidate)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    std::fs::write(record_path(&repo), data)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn read_merge_cleanup_record(repo_path: &str) -> Result<Option<MergeCleanupCandidate>, Error> {
    let repo = open_repository(repo_path)?;
    let data = match std::fs::read(record_path(&repo)) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Validation { reason: error.to_string() }),
    };
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn clear_merge_cleanup_record(repo_path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    match std::fs::remove_file(record_path(&repo)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::Validation { reason: error.to_string() }),
    }
}

pub fn cleanup_merged_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    cleanup_branch(repo_path, candidate, &BranchCleanupCondition::Head, environment)
}

pub fn cleanup_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Clean {
        return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
    }
    let current = validate_merge_cleanup_branch(repo_path, &candidate.branch_name)?;
    if current.tip_oid != candidate.tip_oid {
        return Err(refused(&candidate.branch_name, TIP_MOVED));
    }
    let tip = Oid::from_str(&candidate.tip_oid).map_err(|error| git_err(OPERATION, error))?;
    match condition {
        BranchCleanupCondition::Head => {
            let head = repo
                .head()
                .map_err(|error| git_err(OPERATION, error))?
                .peel_to_commit()
                .map_err(|error| git_err(OPERATION, error))?;
            if head.id() != tip
                && !repo
                    .graph_descendant_of(head.id(), tip)
                    .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, NOT_MERGED));
            }
        }
        BranchCleanupCondition::Hygiene { base_ref, base_tip_oid, verdict } => {
            let base_reference = repo
                .resolve_reference_from_short_name(base_ref)
                .map_err(|error| git_err(OPERATION, error))?;
            let resolved_base =
                base_reference.resolve().map_err(|error| git_err(OPERATION, error))?;
            if resolved_base.name().map_err(|error| git_err(OPERATION, error))?
                == format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name)
            {
                return Err(refused(&candidate.branch_name, BASE_BRANCH));
            }
            let base =
                base_reference.peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
            if base.id().to_string() != *base_tip_oid {
                return Err(refused(&candidate.branch_name, BASE_MOVED));
            }
            let classified = crate::branch_hygiene::classify_local_branch(
                repo_path,
                base_ref,
                &candidate.branch_name,
                crate::branch_hygiene::BranchHygieneLimits::standard(),
            )?;
            if &classified != verdict.as_ref() {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if !matches!(
                verdict.as_ref(),
                BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. }
            ) {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
        }
    }
    let worktrees = list_worktrees(repo_path)?;
    let mut bound = None;
    for worktree in &worktrees {
        let missing = match std::fs::symlink_metadata(&worktree.path) {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(Error::Git { operation: OPERATION, detail: error.to_string() })
            }
        };
        if worktree.branch_name.as_deref() == Some(candidate.branch_name.as_str()) {
            if missing {
                if worktree.locked {
                    return Err(Error::WorktreeRemoveLocked {
                        worktree_path: worktree.path.clone(),
                    });
                }
                if !worktree.prunable {
                    return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
                }
                if bound.is_some() {
                    return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
                }
                bound = Some((worktree.path.clone(), true));
                continue;
            }
            let state = get_worktree_state(repo_path, &worktree.path)?;
            let linked = open_repository(&worktree.path)?;
            if state.is_current || !linked.is_worktree() {
                return Err(refused(&candidate.branch_name, CURRENT_BRANCH));
            }
            if state.worktree.locked {
                return Err(Error::WorktreeRemoveLocked { worktree_path: worktree.path.clone() });
            }
            if let Some(blocker) = cleanup_worktree_blocker(&linked, environment)? {
                return Err(refuse_worktree_cleanup_blocker(&worktree.path, blocker));
            }
            if bound.is_some() {
                return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
            }
            bound = Some((worktree.path.clone(), false));
        } else if worktree.path != repo_path && !missing {
            let other = open_repository(&worktree.path)?;
            if other.state() != RepositoryState::Clean {
                return Err(Error::BranchMutationRefused {
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{OPERATION_ACTIVE}: {}", worktree.path),
                });
            }
        }
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name);
    let mut delete = command(&repo, environment)?;
    if let Some((path, false)) = &bound {
        let linked = open_repository(path)?;
        linked.set_head_detached(tip).map_err(|error| git_err(OPERATION, error))?;
    }
    let deletion = delete
        .arg(UPDATE_REF)
        .arg(NO_DEREF)
        .arg(DELETE_REF)
        .arg(&branch_ref)
        .arg(&candidate.tip_oid)
        .output()
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
        .and_then(|output| {
            if output.status.success() {
                Ok(())
            } else {
                match repo.find_reference(&branch_ref) {
                    Ok(reference) if reference.target() != Some(tip) => {
                        return Err(refused(&candidate.branch_name, TIP_MOVED));
                    }
                    Err(error) if error.code() == ErrorCode::NotFound => {
                        return Err(refused(&candidate.branch_name, TIP_MOVED));
                    }
                    Err(error) => return Err(git_err(OPERATION, error)),
                    Ok(_) => {}
                }
                Err(Error::Git {
                    operation: OPERATION,
                    detail: bounded_failure_detail(&output.stdout, &output.stderr),
                })
            }
        });
    if let Err(error) = deletion {
        if let Some((path, false)) = &bound {
            let linked = open_repository(path)?;
            linked.set_head(&branch_ref).map_err(|error| git_err(OPERATION, error))?;
        }
        return Err(error);
    }
    if let Some((path, missing)) = &bound {
        let removal = (|| -> Result<(), Error> {
            if *missing {
                return prune_missing_worktree(&repo, path, &candidate.branch_name);
            }
            let linked = open_repository(path)?;
            if linked.state() != RepositoryState::Clean {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            if let Some(blocker) = cleanup_worktree_blocker(&linked, environment)? {
                return Err(refuse_worktree_cleanup_blocker(path, blocker));
            }
            remove_linked_worktree(&linked, path, &candidate.branch_name)
        })();
        if let Err(removal_error) = removal {
            let restoration = command(&repo, environment).and_then(|mut restore| {
                restore
                    .arg(UPDATE_REF)
                    .arg(NO_DEREF)
                    .arg(&branch_ref)
                    .arg(&candidate.tip_oid)
                    .arg(Oid::ZERO_SHA1.to_string())
                    .output()
                    .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
            });
            let restoration_error = match restoration {
                Ok(output) if output.status.success() => None,
                Ok(output) => Some(bounded_failure_detail(&output.stdout, &output.stderr)),
                Err(error) => Some(error.to_string()),
            };
            if let Some(restoration_error) = restoration_error {
                return Err(partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{removal_error}; branch restoration failed: {restoration_error}"),
                ));
            }
            if !*missing {
                let linked = open_repository(path).map_err(|error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{removal_error}; linked checkout restoration failed: {error}"),
                    )
                })?;
                linked.set_head(&branch_ref).map_err(|error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{removal_error}; linked checkout restoration failed: {error}"),
                    )
                })?;
            }
            return Err(removal_error);
        }
    }
    Ok(MergeCleanup {
        branch_deleted: true,
        worktree_removed: bound.map(|(path, _)| path),
        skipped_reason: None,
    })
}
