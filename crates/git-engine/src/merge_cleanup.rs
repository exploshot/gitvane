use git2::{BranchType, ErrorCode, Oid, Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::MergeCleanup;

use crate::command_failure::bounded_failure_detail;
use crate::git_environment::GitEnvironmentPolicy;
use crate::merge::command;
use crate::repository::{git_err, open_repository};
use crate::status::worktree_has_local_changes;
use crate::worktrees::{get_worktree_state, list_worktrees, remove_worktree};

const OPERATION: &str = "merge_cleanup";
const LOCAL_PREFIX: &str = "refs/heads/";
const RECORD: &str = "gitvane-merge-cleanup.json";
const MERGE_HEAD: &str = "MERGE_HEAD";
const CURRENT_BRANCH: &str = "the current branch cannot be cleaned up";
const NOT_LOCAL_BRANCH: &str = "cleanup requires a local branch";
const TIP_MOVED: &str = "the merged branch moved after the merge started";
const NOT_MERGED: &str = "the branch tip is not an ancestor of HEAD";
const MULTIPLE_BRANCHES: &str = "multiple local branches match MERGE_HEAD";
const NO_BRANCH: &str = "no local branch matches MERGE_HEAD";
const OPERATION_ACTIVE: &str = "another worktree has an operation in progress";
const NO_FORCE: u8 = 0;
const UPDATE_REF: &str = "update-ref";
const NO_DEREF: &str = "--no-deref";
const DELETE_REF: &str = "-d";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCleanupCandidate {
    pub branch_name: String,
    pub tip_oid: String,
}

fn refused(branch_name: &str, detail: &str) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_owned(), detail: detail.to_owned() }
}

pub fn validate_merge_cleanup_branch(
    repo_path: &str,
    revision: &str,
) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let name = match revision.strip_prefix(LOCAL_PREFIX) {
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
    if branch_ref != format!("{LOCAL_PREFIX}{name}") {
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
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Clean {
        return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
    }
    let current = validate_merge_cleanup_branch(repo_path, &candidate.branch_name)?;
    if current.tip_oid != candidate.tip_oid {
        return Err(refused(&candidate.branch_name, TIP_MOVED));
    }
    let tip = Oid::from_str(&candidate.tip_oid).map_err(|error| git_err(OPERATION, error))?;
    let head = repo
        .head()
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))?;
    let merged = head.id() == tip
        || repo.graph_descendant_of(head.id(), tip).map_err(|error| git_err(OPERATION, error))?;
    if !merged {
        return Err(refused(&candidate.branch_name, NOT_MERGED));
    }
    let worktrees = list_worktrees(repo_path)?;
    let mut bound = None;
    for worktree in &worktrees {
        if worktree.path != repo_path {
            let other =
                Repository::open(&worktree.path).map_err(|error| git_err(OPERATION, error))?;
            if other.state() != RepositoryState::Clean {
                return Err(Error::BranchMutationRefused {
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{OPERATION_ACTIVE}: {}", worktree.path),
                });
            }
        }
        if worktree.branch_name.as_deref() == Some(candidate.branch_name.as_str()) {
            let state = get_worktree_state(repo_path, &worktree.path)?;
            if state.is_current {
                return Err(refused(&candidate.branch_name, CURRENT_BRANCH));
            }
            if state.worktree.locked {
                return Err(Error::WorktreeRemoveLocked { worktree_path: worktree.path.clone() });
            }
            if worktree_has_local_changes(&worktree.path)? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: worktree.path.clone() });
            }
            bound = Some(worktree.path.clone());
        }
    }
    let branch_ref = format!("{LOCAL_PREFIX}{}", candidate.branch_name);
    let mut delete = command(&repo, environment)?;
    if let Some(path) = &bound {
        let linked = Repository::open(path).map_err(|error| git_err(OPERATION, error))?;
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
                Err(Error::Git {
                    operation: OPERATION,
                    detail: bounded_failure_detail(&output.stdout, &output.stderr),
                })
            }
        });
    if let Err(error) = deletion {
        if let Some(path) = &bound {
            let linked = Repository::open(path).map_err(|error| git_err(OPERATION, error))?;
            linked.set_head(&branch_ref).map_err(|error| git_err(OPERATION, error))?;
        }
        return Err(error);
    }
    if let Some(path) = &bound {
        if let Err(removal_error) = remove_worktree(repo_path, path, NO_FORCE) {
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
                repo.reference(&branch_ref, tip, false, OPERATION).map_err(|error| {
                    Error::WorktreeRemovalPartiallySucceeded {
                        worktree_path: path.clone(),
                        branch_name: candidate.branch_name.clone(),
                        detail: format!(
                            "{removal_error}; branch restoration failed: {restoration_error}; {}",
                            error
                        ),
                    }
                })?;
            }
            let linked = Repository::open(path).map_err(|error| {
                Error::WorktreeRemovalPartiallySucceeded {
                    worktree_path: path.clone(),
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{removal_error}; linked checkout restoration failed: {error}"),
                }
            })?;
            linked.set_head(&branch_ref).map_err(|error| {
                Error::WorktreeRemovalPartiallySucceeded {
                    worktree_path: path.clone(),
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{removal_error}; linked checkout restoration failed: {error}"),
                }
            })?;
            return Err(removal_error);
        }
    }
    Ok(MergeCleanup { branch_deleted: true, worktree_removed: bound, skipped_reason: None })
}
