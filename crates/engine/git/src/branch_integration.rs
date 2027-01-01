use crate::checkout::safe_checkout;
use crate::checkout_filters::{
    conflicts_are_unmodified, guarded_checkout, materialize_from, require_unfiltered_checkout,
};
use crate::external_filter::{filtered_statuses, finishing};
use crate::open_change::OpenChange;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::Read,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

use git2::{
    CheckoutNotificationType, ErrorCode, MergeOptions, Oid, Reference, Repository, RepositoryState,
    StatusOptions, WorktreeAddOptions, WorktreePruneOptions, build::CheckoutBuilder,
};
use shared_errors::{BranchIntegrationRejection, CheckoutFilterRefusal, Error};
use shared_types::{
    BranchIntegrationBlockReason, BranchIntegrationCandidate, BranchIntegrationOperation,
    BranchIntegrationOutcome, BranchIntegrationPreview, BranchIntegrationRequest,
    BranchIntegrationSession, ConflictResolution, IntegrationLeftover, MergeConflict, RebasePause,
    RebaseRecoveryEntry, RebaseRecoveryPhase,
};

use crate::{
    GitEnvironmentPolicy, StructuralPolicy, list_worktrees,
    rebase::{
        abort_rebase, build_rebase_plan, cleanup_rebase_session, continue_rebase_plan,
        execute_rebase_with_reflog, list_rebase_recoveries,
    },
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    repository::{git_err, open_repository, with_admitted_worktree},
    sequence_state::repository_operation_in_progress,
    structural_replay,
    validation::validated_oid,
    worktrees::with_rollback,
};

const OPERATION: &str = "branch_integration";
const REFLOG_MESSAGE: &str = "gitvane: branch integration";
const MAX_TARGETS: usize = 1024;
const MAX_BRANCH_REF_BYTES: usize = 1024;
const MAX_WORKTREES: usize = 1024;
const MAX_MERGE_INDEX_ENTRIES: usize = 200_000;
const MAX_CONFLICT_PATHS: usize = 256;
const MAX_REPORTED_DIRTY_PATHS: usize = 32;
const NON_UTF8_DIRTY_PATH: &str = "dirty path is not UTF-8";
const MAX_REBASE_COMMITS: usize = 200_000;
const RANDOM_BYTES: usize = 12;
const TEMP_PREFIX: &str = ".gitvane-integration-";
const TEMP_NAME_PREFIX: &str = "gitvane-integration-";
const MAX_MOVED_COMMIT_IDS: usize = 32;
const MAX_MOVED_COMMIT_PAGE: u32 = 256;
const MERGE_MESSAGE_PREFIX: &str = "Merge branch '";
const MERGE_MESSAGE_SUFFIX: &str = "'";
const MERGE_MESSAGE_INFIX: &str = " into ";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const MAX_MERGE_HEAD_BYTES: usize = 64 * 1024;
const SESSION_FILE: &str = "gitvane-branch-integration.json";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const SESSION_VERSION: u32 = 1;
const MAX_SESSION_BYTES: u64 = 16 * 1024;
const INVALID_SESSION: &str = "invalid branch integration session";
const SESSION_TOO_LARGE: &str = "branch integration session exceeds its bound";
const NON_UTF8_SESSION_PATH: &str = "branch integration session path is not UTF-8";
const LOCAL_BRANCH_REQUIRED: &str = "integration requires a local branch reference";
const INVALID_LOCAL_BRANCH: &str = "invalid local branch reference";
const WORKING_REPOSITORY_REQUIRED: &str = "branch integration requires a working repository";
const INVALID_MOVED_PAGE: &str = "invalid moved commit page";
const INVALID_MOVED_OFFSET: &str = "invalid moved commit offset";
const MOVED_OFFSET_EXCEEDS_HISTORY: &str = "moved commit offset exceeds history";
const WORKTREE_COUNT_EXCEEDS_BOUND: &str = "branch integration worktree count exceeds its bound";
const SOURCE_COUNT_EXCEEDS_BOUND: &str = "source commit count exceeds its bound";
const TARGET_COUNT_EXCEEDS_BOUND: &str = "target commit count exceeds its bound";
const PREVIEW_TARGET_COUNT_EXCEEDS_BOUND: &str =
    "branch integration target count exceeds its bound";
const PREVIEW_TARGET_UNAVAILABLE: &str = "target branch is unavailable in the integration preview";
const INVALID_CANDIDATE_STATE: &str = "invalid integration candidate state";
const INVALID_SOURCE_STATE: &str = "invalid source worktree state";
const REBASE_COUNT_EXCEEDS_BOUND: &str = "rebase commit count exceeds its bound";
const INVALID_REBASE_STATE: &str = "invalid rebase state";
const CONFLICT_COUNT_EXCEEDS_BOUND: &str = "integration conflict count exceeds its bound";
const CONFLICT_WITHOUT_PATH: &str = "conflict has no path";
const NON_UTF8_CONFLICT_PATH: &str = "conflict path is not UTF-8";
const REPOSITORY_WITHOUT_PARENT: &str = "repository has no parent directory";
const TEMPORARY_REBASE_SOURCE_REQUIRED: &str =
    "rebase source is not a temporary integration worktree";
const REBASE_SOURCE_NOT_CHECKED_OUT: &str = "rebase source is not checked out";
const REBASE_SOURCE_NOT_REGISTERED: &str = "rebase source is not registered";
const REBASE_SESSION_NOT_REGISTERED: &str = "rebase session is not registered";
const REBASE_CONFLICT_NOT_REGISTERED: &str = "rebase conflict session is not registered";
const MERGE_INDEX_EXCEEDS_BOUND: &str = "branch integration merge index exceeds its bound";
const NON_UTF8_WORKTREE_PATH: &str = "worktree path is not UTF-8";
const TEMPORARY_MERGE_WORKTREE_REQUIRED: &str =
    "merge worktree is not a temporary integration worktree";
const MERGE_TARGET_NOT_CHECKED_OUT: &str = "merge target is not checked out";
const MERGE_STATE_REQUIRED: &str = "worktree is not in merge state";
const MERGE_TARGET_CHANGED: &str = "merge target branch changed";
const MERGE_SOURCE_CHANGED: &str = "merge source changed";
const UNRESOLVED_MERGE_CONFLICTS: &str = "merge conflicts remain unresolved";
const INVALID_CONFLICT_SESSION: &str = "invalid integration conflict session";

fn refusal(reason: BranchIntegrationRejection) -> Error {
    Error::BranchIntegration { reason }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionMarker {
    version: u32,
    request: BranchIntegrationRequest,
}

fn session_path(repo: &Repository) -> PathBuf {
    repo.path().join(SESSION_FILE)
}

fn write_session(repo: &Repository, request: &BranchIntegrationRequest) -> Result<(), Error> {
    if read_session(repo)?.is_some() {
        let path = current_path(repo)?
            .to_str()
            .ok_or_else(|| Error::Validation { reason: NON_UTF8_SESSION_PATH.to_owned() })?;
        if repo.state() != RepositoryState::Clean
            || !list_rebase_recoveries(path)?.entries.is_empty()
        {
            return Err(Error::Validation { reason: INVALID_SESSION.to_owned() });
        }
        remove_session(repo)?;
    }
    let bytes =
        serde_json::to_vec(&SessionMarker { version: SESSION_VERSION, request: request.clone() })
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    crate::atomic_write::publish(&session_path(repo), &bytes, true)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

fn settle_merge_state(repo: &Repository) -> Result<(), Error> {
    repo.cleanup_state().map_err(|error| git_err(OPERATION, error))?;
    crate::operation_state::remove_worktree_ref(
        repo,
        GitEnvironmentPolicy::ScrubInherited,
        crate::operation_state::WorktreeRef::AutoMerge,
    )
}

fn remove_session(repo: &Repository) -> Result<(), Error> {
    fs::remove_file(session_path(repo))
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })
}

fn read_session(repo: &Repository) -> Result<Option<SessionMarker>, Error> {
    read_session_path(&session_path(repo))
}

fn read_session_path(path: &Path) -> Result<Option<SessionMarker>, Error> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SESSION_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if bytes.len() as u64 > MAX_SESSION_BYTES {
        return Err(Error::Validation { reason: SESSION_TOO_LARGE.to_owned() });
    }
    let marker: SessionMarker = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: INVALID_SESSION.to_owned() })?;
    if marker.version != SESSION_VERSION {
        return Err(Error::Validation { reason: INVALID_SESSION.to_owned() });
    }
    Ok(Some(marker))
}

fn branch_name(value: &str) -> Result<&str, Error> {
    let name = value
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| Error::Validation { reason: LOCAL_BRANCH_REQUIRED.to_owned() })?;
    if name.is_empty() || value.len() > MAX_BRANCH_REF_BYTES || !Reference::is_valid_name(value) {
        return Err(Error::Validation { reason: INVALID_LOCAL_BRANCH.to_owned() });
    }
    Ok(name)
}

pub(crate) const REF_PREFIX: &str = "refs/";

pub(crate) fn short_branch_name(value: &str) -> Option<&str> {
    value
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .or_else(|| (!value.starts_with(REF_PREFIX)).then_some(value))
}

fn local_branch_ref(value: &str) -> Result<String, Error> {
    let name = short_branch_name(value)
        .ok_or_else(|| Error::Validation { reason: LOCAL_BRANCH_REQUIRED.to_owned() })?;
    let qualified = format!("{LOCAL_BRANCH_REF_PREFIX}{name}");
    branch_name(&qualified)?;
    Ok(qualified)
}

fn merge_message(request: &BranchIntegrationRequest) -> Result<String, Error> {
    Ok(format!(
        "{MERGE_MESSAGE_PREFIX}{}{MERGE_MESSAGE_SUFFIX}{MERGE_MESSAGE_INFIX}{}",
        branch_name(&request.source_ref)?,
        branch_name(&request.target_ref)?
    ))
}

fn tip(repo: &Repository, branch_ref: &str) -> Result<Oid, Error> {
    branch_name(branch_ref)?;
    repo.find_reference(branch_ref)
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))
        .map(|commit| commit.id())
}

fn checked_out_path<'a>(
    worktrees: &'a [shared_types::Worktree],
    branch_ref: &str,
) -> Result<Option<&'a str>, Error> {
    let name = branch_name(branch_ref)?;
    Ok(worktrees
        .iter()
        .find(|tree| !tree.prunable && tree.branch_name.as_deref() == Some(name))
        .map(|tree| tree.path.as_str()))
}

#[derive(Clone, Copy)]
pub(crate) enum DirtyScope {
    Any,
    OverlappingMerge { source: Oid, target: Oid },
}

fn paths_overlap(left: &str, right: &str) -> bool {
    left == right
        || right.strip_prefix(left).is_some_and(|rest| rest.starts_with('/'))
        || left.strip_prefix(right).is_some_and(|rest| rest.starts_with('/'))
}

fn utf8_path(bytes: &[u8]) -> Result<String, Error> {
    String::from_utf8(bytes.to_vec())
        .map_err(|_| Error::Validation { reason: NON_UTF8_DIRTY_PATH.to_owned() })
}

fn dirty_status_paths(repo: &Repository) -> Result<std::collections::BTreeSet<String>, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
    let statuses = filtered_statuses(repo, OPERATION, &mut options)?;
    let mut paths = std::collections::BTreeSet::new();
    for entry in statuses.iter() {
        paths.insert(utf8_path(entry.path_bytes())?);
        for delta in [entry.head_to_index(), entry.index_to_workdir()].into_iter().flatten() {
            for file in [delta.old_file(), delta.new_file()] {
                if let Some(path) = file.path() {
                    paths.insert(utf8_path(path.as_os_str().as_encoded_bytes())?);
                }
            }
        }
    }
    Ok(paths)
}

fn incoming_merge_paths(
    repo: &Repository,
    source: Oid,
    target: Oid,
) -> Result<std::collections::BTreeSet<String>, Error> {
    crate::partial_history::require_common_history(repo, source, target)?;
    let base_tree = match repo.merge_base(source, target) {
        Ok(base) => Some(
            repo.find_commit(base)
                .and_then(|commit| commit.tree())
                .map_err(|error| git_err(OPERATION, error))?,
        ),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let source_tree = repo
        .find_commit(source)
        .and_then(|commit| commit.tree())
        .map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_tree(base_tree.as_ref(), Some(&source_tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let mut paths = std::collections::BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                paths.insert(utf8_path(path.as_os_str().as_encoded_bytes())?);
            }
        }
    }
    Ok(paths)
}

pub(crate) fn blocking_dirty_paths(
    path: &str,
    scope: DirtyScope,
) -> Result<Option<(Vec<String>, usize)>, Error> {
    let repo = open_repository(path)?;
    if repository_operation_in_progress(&repo)? {
        return Ok(Some((Vec::new(), 0)));
    }
    let dirty = dirty_status_paths(&repo)?;
    if dirty.is_empty() {
        return Ok(None);
    }
    let blocking: Vec<String> = match scope {
        DirtyScope::Any => dirty.into_iter().collect(),
        DirtyScope::OverlappingMerge { source, target } => {
            let incoming = incoming_merge_paths(&repo, source, target)?;
            dirty
                .into_iter()
                .filter(|dirty_path| {
                    incoming.iter().any(|incoming_path| paths_overlap(dirty_path, incoming_path))
                })
                .collect()
        }
    };
    if blocking.is_empty() {
        return Ok(None);
    }
    let omitted = blocking.len().saturating_sub(MAX_REPORTED_DIRTY_PATHS);
    Ok(Some((blocking.into_iter().take(MAX_REPORTED_DIRTY_PATHS).collect(), omitted)))
}

fn staged_paths(repo: &Repository) -> Result<(Vec<String>, usize), Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).update_index(false);
    let statuses = filtered_statuses(repo, OPERATION, &mut options)?;
    let mut paths = std::collections::BTreeSet::new();
    for entry in statuses.iter() {
        if entry.head_to_index().is_some() {
            paths.insert(utf8_path(entry.path_bytes())?);
        }
    }
    let omitted = paths.len().saturating_sub(MAX_REPORTED_DIRTY_PATHS);
    Ok((paths.into_iter().take(MAX_REPORTED_DIRTY_PATHS).collect(), omitted))
}

fn current_path(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir()
        .ok_or_else(|| Error::Validation { reason: WORKING_REPOSITORY_REQUIRED.to_owned() })
}

fn canonical_path(path: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(path).map_err(|error| {
        if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
        {
            Error::RepositoryPathUnavailable { path: path.to_path_buf() }
        } else {
            Error::Git { operation: OPERATION, detail: error.to_string() }
        }
    })
}

fn same_path(left: &Path, right: &Path) -> Result<bool, Error> {
    Ok(canonical_path(left)? == canonical_path(right)?)
}

fn source_commits(repo: &Repository, source: Oid, target: Oid) -> Result<Vec<String>, Error> {
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(source).map_err(|error| git_err(OPERATION, error))?;
    walk.hide(target).map_err(|error| git_err(OPERATION, error))?;
    let mut commits = Vec::new();
    for oid in walk.take(MAX_MOVED_COMMIT_IDS) {
        commits.push(oid.map_err(|error| git_err(OPERATION, error))?.to_string());
    }
    Ok(commits)
}

pub fn list_branch_integration_moved_commits(
    repo_path: &str,
    source_oid: &str,
    target_oid: &str,
    offset: u32,
    limit: u32,
) -> Result<Vec<String>, Error> {
    if limit == 0 || limit > MAX_MOVED_COMMIT_PAGE {
        return Err(Error::Validation { reason: INVALID_MOVED_PAGE.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let source = validated_oid(source_oid)?;
    let target = validated_oid(target_oid)?;
    repo.find_commit(source).map_err(|error| git_err(OPERATION, error))?;
    repo.find_commit(target).map_err(|error| git_err(OPERATION, error))?;
    let (ahead, _) =
        repo.graph_ahead_behind(source, target).map_err(|error| git_err(OPERATION, error))?;
    if usize::try_from(offset)
        .map_err(|_| Error::Validation { reason: INVALID_MOVED_OFFSET.to_owned() })?
        > ahead
    {
        return Err(Error::Validation { reason: MOVED_OFFSET_EXCEEDS_HISTORY.to_owned() });
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(source).map_err(|error| git_err(OPERATION, error))?;
    walk.hide(target).map_err(|error| git_err(OPERATION, error))?;
    let start = usize::try_from(offset)
        .map_err(|_| Error::Validation { reason: INVALID_MOVED_OFFSET.to_owned() })?;
    walk.skip(start)
        .take(limit as usize)
        .map(|oid| oid.map(|oid| oid.to_string()).map_err(|error| git_err(OPERATION, error)))
        .collect()
}

fn replay_merge_commits(
    repo: &Repository,
    source_oid: Oid,
    target_oid: Oid,
) -> Result<bool, Error> {
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(source_oid).map_err(|error| git_err(OPERATION, error))?;
    walk.hide(target_oid).map_err(|error| git_err(OPERATION, error))?;
    for oid in walk {
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        if commit.parent_count() > 1 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rebase_replay_reason(
    repo: &Repository,
    source_oid: Oid,
    target_oid: Oid,
    source_commit_count: u32,
) -> Result<Option<BranchIntegrationBlockReason>, Error> {
    if source_commit_count as usize > MAX_REBASE_COMMITS {
        return Ok(Some(BranchIntegrationBlockReason::RebaseCommitLimit));
    }
    if replay_merge_commits(repo, source_oid, target_oid)? {
        return Ok(Some(BranchIntegrationBlockReason::MergeCommitReplay));
    }
    Ok(None)
}

struct BranchTip<'a> {
    name: &'a str,
    oid: Oid,
}

fn candidate(
    repo: &Repository,
    repo_path: &Path,
    source: BranchTip<'_>,
    target: BranchTip<'_>,
    worktrees: &[shared_types::Worktree],
    source_worktree_reason: &Option<BranchIntegrationBlockReason>,
    include_warning: bool,
) -> Result<BranchIntegrationCandidate, Error> {
    let BranchTip { name: source_ref, oid: source_oid } = source;
    let BranchTip { name: target_ref, oid: target_oid } = target;
    if worktrees.len() > MAX_WORKTREES {
        return Err(Error::Validation { reason: WORKTREE_COUNT_EXCEEDS_BOUND.to_owned() });
    }
    let (ahead, behind) = repo
        .graph_ahead_behind(source_oid, target_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    let source_commit_count = u32::try_from(ahead)
        .map_err(|_| Error::Validation { reason: SOURCE_COUNT_EXCEEDS_BOUND.to_owned() })?;
    let target_commit_count = u32::try_from(behind)
        .map_err(|_| Error::Validation { reason: TARGET_COUNT_EXCEEDS_BOUND.to_owned() })?;
    let fast_forward = source_oid != target_oid
        && repo
            .graph_descendant_of(source_oid, target_oid)
            .map_err(|error| git_err(OPERATION, error))?;
    let target_path = checked_out_path(worktrees, target_ref)?;
    let blocked_reason = if source_ref == target_ref {
        Some(BranchIntegrationBlockReason::InvalidPair)
    } else if source_commit_count == 0 {
        Some(BranchIntegrationBlockReason::Empty)
    } else if let Some(path) = target_path {
        if !same_path(Path::new(path), repo_path)? {
            Some(BranchIntegrationBlockReason::CheckedOutElsewhere {
                branch_ref: target_ref.to_owned(),
                path: path.to_owned(),
            })
        } else {
            blocking_dirty_paths(
                path,
                DirtyScope::OverlappingMerge { source: source_oid, target: target_oid },
            )?
            .map(|(paths, omitted)| BranchIntegrationBlockReason::DirtyTarget { paths, omitted })
        }
    } else {
        None
    };
    let rebase_reason = if source_ref == target_ref {
        Some(BranchIntegrationBlockReason::InvalidPair)
    } else if source_commit_count == 0 {
        Some(BranchIntegrationBlockReason::Empty)
    } else if source_worktree_reason.is_some() {
        source_worktree_reason.clone()
    } else {
        rebase_replay_reason(repo, source_oid, target_oid, source_commit_count)?
    };
    Ok(BranchIntegrationCandidate {
        target_ref: target_ref.to_owned(),
        target_oid: target_oid.to_string(),
        fast_forward,
        blocked_reason,
        source_commit_count,
        target_commit_count,
        moved_commit_ids: source_commits(repo, source_oid, target_oid)?,
        remote_rewrite: if include_warning && rebase_reason.is_none() {
            Some(
                crate::consequences::remote_rewrite(
                    repo_path.to_str().ok_or_else(|| Error::Validation {
                        reason: NON_UTF8_SESSION_PATH.to_owned(),
                    })?,
                    repo,
                    (source_ref, source_oid),
                    &[target_oid],
                    &|| Ok(()),
                )?
                .0,
            )
        } else {
            None
        },
        rebase_reason,
    })
}

fn source_worktree_reason(
    repo_path: &Path,
    source_ref: &str,
    worktrees: &[shared_types::Worktree],
) -> Result<Option<BranchIntegrationBlockReason>, Error> {
    let Some(path) = checked_out_path(worktrees, source_ref)? else {
        return Ok(None);
    };
    if !same_path(Path::new(path), repo_path)? {
        return Ok(Some(BranchIntegrationBlockReason::CheckedOutElsewhere {
            branch_ref: source_ref.to_owned(),
            path: path.to_owned(),
        }));
    }
    Ok(blocking_dirty_paths(path, DirtyScope::Any)?
        .map(|(paths, omitted)| BranchIntegrationBlockReason::DirtySource { paths, omitted }))
}

pub fn preview_branch_integration(
    repo_path: &str,
    source_ref: &str,
) -> Result<BranchIntegrationPreview, Error> {
    preview_branch_integration_scoped(repo_path, source_ref, None)
}

pub fn preview_branch_integration_scoped(
    repo_path: &str,
    source_ref: &str,
    target_ref: Option<&str>,
) -> Result<BranchIntegrationPreview, Error> {
    let source_ref = &local_branch_ref(source_ref)?;
    let repo = open_repository(repo_path)?;
    crate::own_head::require_own(&repo)?;
    let repo_root = canonical_path(current_path(&repo)?)?;
    let source_oid = tip(&repo, source_ref)?;
    let worktrees = list_worktrees(repo_path)?;
    let source_reason = source_worktree_reason(&repo_root, source_ref, &worktrees)?;
    if let Some(target_ref) = target_ref {
        let target_ref = &local_branch_ref(target_ref)?;
        let target = repo.find_reference(target_ref).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                Error::Validation { reason: PREVIEW_TARGET_UNAVAILABLE.to_owned() }
            } else {
                git_err(OPERATION, error)
            }
        })?;
        let target_oid = target.peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id();
        return Ok(BranchIntegrationPreview {
            source_ref: source_ref.to_owned(),
            source_oid: source_oid.to_string(),
            candidates: vec![candidate(
                &repo,
                &repo_root,
                BranchTip { name: source_ref, oid: source_oid },
                BranchTip { name: target_ref, oid: target_oid },
                &worktrees,
                &source_reason,
                true,
            )?],
        });
    }
    let mut candidates = Vec::new();
    let refs =
        repo.branches(Some(git2::BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    for branch in refs {
        if candidates.len() == MAX_TARGETS {
            return Err(Error::Validation {
                reason: PREVIEW_TARGET_COUNT_EXCEEDS_BOUND.to_owned(),
            });
        }
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        let target_ref = branch.get().name().map_err(|error| git_err(OPERATION, error))?;
        let target_oid =
            branch.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id();
        candidates.push(candidate(
            &repo,
            &repo_root,
            BranchTip { name: source_ref, oid: source_oid },
            BranchTip { name: target_ref, oid: target_oid },
            &worktrees,
            &source_reason,
            false,
        )?);
    }
    candidates.sort_by(|left, right| left.target_ref.cmp(&right.target_ref));
    Ok(BranchIntegrationPreview {
        source_ref: source_ref.to_owned(),
        source_oid: source_oid.to_string(),
        candidates,
    })
}

fn require_candidate(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<(Oid, Oid, BranchIntegrationCandidate), Error> {
    if request.source_ref == request.target_ref {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    let moving_ref = if request.operation == BranchIntegrationOperation::Rebase {
        &request.source_ref
    } else {
        &request.target_ref
    };
    require_available_branch(repo, moving_ref)?;
    let expected_source = validated_oid(&request.expected_source_oid)?;
    let expected_target = validated_oid(&request.expected_target_oid)?;
    let source_oid = tip(repo, &request.source_ref)?;
    let target_oid = tip(repo, &request.target_ref)?;
    if source_oid != expected_source {
        return Err(refusal(BranchIntegrationRejection::Stale {
            branch_ref: request.source_ref.clone(),
        }));
    }
    if target_oid != expected_target {
        return Err(refusal(BranchIntegrationRejection::Stale {
            branch_ref: request.target_ref.clone(),
        }));
    }
    crate::partial_history::require_common_history(repo, source_oid, target_oid)?;
    let worktrees = list_worktrees(repo_path)?;
    let repo_root = canonical_path(current_path(repo)?)?;
    let source_reason = source_worktree_reason(&repo_root, &request.source_ref, &worktrees)?;
    let candidate = candidate(
        repo,
        &repo_root,
        BranchTip { name: &request.source_ref, oid: source_oid },
        BranchTip { name: &request.target_ref, oid: target_oid },
        &worktrees,
        &source_reason,
        false,
    )?;
    if candidate.source_commit_count == 0 {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    if request.operation != BranchIntegrationOperation::Rebase && candidate.blocked_reason.is_some()
    {
        if checked_out_path(&worktrees, &request.target_ref)?.is_some() {
            return match candidate.blocked_reason {
                Some(BranchIntegrationBlockReason::DirtyTarget { paths, omitted }) => {
                    Err(refusal(BranchIntegrationRejection::DirtyTarget { paths, omitted }))
                }
                _ => Err(Error::Validation { reason: INVALID_CANDIDATE_STATE.to_owned() }),
            };
        }
        return Err(Error::Validation { reason: INVALID_CANDIDATE_STATE.to_owned() });
    }
    if request.operation == BranchIntegrationOperation::FastForward && !candidate.fast_forward {
        return Err(refusal(BranchIntegrationRejection::NonFastForward {
            source_ref: request.source_ref.clone(),
            target_ref: request.target_ref.clone(),
        }));
    }
    if request.operation == BranchIntegrationOperation::Rebase {
        if let Some(reason) = source_reason {
            return Err(refusal(match reason {
                BranchIntegrationBlockReason::CheckedOutElsewhere { branch_ref, path } => {
                    BranchIntegrationRejection::CheckedOutElsewhere { branch_ref, path }
                }
                BranchIntegrationBlockReason::DirtySource { paths, omitted } => {
                    BranchIntegrationRejection::DirtySource { paths, omitted }
                }
                _ => return Err(Error::Validation { reason: INVALID_SOURCE_STATE.to_owned() }),
            }));
        }
        if let Some(reason) = candidate.rebase_reason.as_ref() {
            return Err(match reason {
                BranchIntegrationBlockReason::MergeCommitReplay => {
                    refusal(BranchIntegrationRejection::MergeCommitReplay)
                }
                BranchIntegrationBlockReason::RebaseCommitLimit => {
                    Error::Validation { reason: REBASE_COUNT_EXCEEDS_BOUND.to_owned() }
                }
                BranchIntegrationBlockReason::Empty => refusal(BranchIntegrationRejection::Empty),
                BranchIntegrationBlockReason::InvalidPair => {
                    refusal(BranchIntegrationRejection::InvalidPair)
                }
                _ => Error::Validation { reason: INVALID_REBASE_STATE.to_owned() },
            });
        }
    }
    Ok((source_oid, target_oid, candidate))
}

fn require_available_branch(repo: &Repository, branch_ref: &str) -> Result<(), Error> {
    crate::ref_transaction::refuse_branch_use(repo, branch_name(branch_ref)?, |admin| {
        admin == repo.path()
    })
    .map_err(|error| match error {
        Error::WorktreeBranchCheckedOut { worktree_path, .. } => {
            refusal(BranchIntegrationRejection::CheckedOutElsewhere {
                branch_ref: branch_ref.to_owned(),
                path: worktree_path,
            })
        }
        error => error,
    })
}

fn update_ref(
    repo: &Repository,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
) -> Result<(), Error> {
    require_available_branch(repo, branch_ref)?;
    match repo.reference_matching(branch_ref, result, true, previous, REFLOG_MESSAGE) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == ErrorCode::Locked => {
            Err(refusal(BranchIntegrationRejection::Locked { branch_ref: branch_ref.to_owned() }))
        }
        Err(error) if error.code() == ErrorCode::Modified => {
            Err(refusal(BranchIntegrationRejection::Stale { branch_ref: branch_ref.to_owned() }))
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn restore_checkout(
    repo: &Repository,
    result: Oid,
    previous: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let applied = repo
        .find_commit(result)
        .and_then(|commit| commit.tree())
        .map_err(|error| git_err(OPERATION, error))?;
    let object = repo.find_object(previous, None).map_err(|error| git_err(OPERATION, error))?;
    let tree = object.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
    let mut paths = Vec::new();
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().baseline(&applied).notify_on(CheckoutNotificationType::CONFLICT);
    checkout.notify(|_, path, _, _, _| {
        if let Some(path) = path {
            paths.push(path.to_path_buf());
        }
        true
    });
    let result = match require_unfiltered_checkout(repo, Some(&object), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable {
            reason: CheckoutFilterRefusal::Libgit2Checkout,
            ..
        }) => {
            return materialize_from(
                repo,
                Some(&applied),
                &tree,
                environment,
                &[],
                &BTreeSet::new(),
            );
        }
        gated => gated?,
    }
    .checkout_tree(&object, Some(&mut checkout));
    drop(checkout);
    if result.is_err() && conflicts_are_unmodified(repo, &paths)? {
        return materialize_from(repo, Some(&applied), &tree, environment, &[], &BTreeSet::new());
    }
    result.map_err(|error| git_err(OPERATION, error))
}

fn merge_scoped_checkout(
    repo: &Repository,
    source: Oid,
    target: Oid,
) -> Result<CheckoutBuilder<'static>, Error> {
    let ancestor = repo.merge_base(source, target).map_err(|error| git_err(OPERATION, error))?;
    let ancestor_tree = repo
        .find_commit(ancestor)
        .map_err(|error| git_err(OPERATION, error))?
        .tree()
        .map_err(|error| git_err(OPERATION, error))?;
    let source_tree = repo
        .find_commit(source)
        .map_err(|error| git_err(OPERATION, error))?
        .tree()
        .map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_tree(Some(&ancestor_tree), Some(&source_tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let mut paths = std::collections::BTreeSet::new();
    for delta in diff.deltas() {
        if let Some(path) = delta.old_file().path() {
            paths.insert(path.to_path_buf());
        }
        if let Some(path) = delta.new_file().path() {
            paths.insert(path.to_path_buf());
        }
    }
    if paths.is_empty() {
        return Err(Error::Validation { reason: INVALID_CONFLICT_SESSION.to_owned() });
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.force().disable_pathspec_match(true);
    for path in paths {
        checkout.path(path).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(checkout)
}

fn restore_merge_paths(repo: &Repository, source: Oid, target: Oid) -> Result<(), Error> {
    let object = repo.find_object(target, None).map_err(|error| git_err(OPERATION, error))?;
    let mut checkout = merge_scoped_checkout(repo, source, target)?;
    match require_unfiltered_checkout(repo, Some(&object), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable {
            reason: CheckoutFilterRefusal::Libgit2Checkout,
            ..
        }) => return abort_filtered_merge(repo),
        gated => gated?,
    }
    .checkout_tree(&object, Some(&mut checkout))
    .map_err(|error| git_err(OPERATION, error))
}

fn abort_filtered_merge(repo: &Repository) -> Result<(), Error> {
    let path = repo
        .workdir()
        .and_then(Path::to_str)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_WORKTREE_PATH.to_owned() })?;
    crate::merge::abort_merge(path, GitEnvironmentPolicy::ScrubInherited).map(|_| ())
}

fn publish_result(
    repo: &Repository,
    repo_path: &str,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let current = checked_out_path(&list_worktrees(repo_path)?, branch_ref)?
        .map(|path| same_path(Path::new(path), current_path(repo)?))
        .transpose()?
        .is_some_and(|same| same);
    let _change = OpenChange::begin(OPERATION)?;
    if current {
        if tip(repo, branch_ref)? != previous {
            return Err(refusal(BranchIntegrationRejection::Stale {
                branch_ref: branch_ref.to_owned(),
            }));
        }
        let object = repo.find_object(result, None).map_err(|error| git_err(OPERATION, error))?;
        safe_checkout(repo, &object, branch_ref, environment)?;
    }
    if let Err(error) = update_ref(repo, branch_ref, previous, result) {
        if !current {
            return Err(error);
        }
        let restored = finishing(|| restore_checkout(repo, result, previous, environment));
        return Err(match restored {
            Ok(()) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        });
    }
    Ok(())
}

fn applied(
    operation: BranchIntegrationOperation,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
    moved_commits: u32,
    moved_commit_ids: Vec<String>,
) -> BranchIntegrationOutcome {
    BranchIntegrationOutcome::Applied {
        operation,
        branch_ref: branch_ref.to_owned(),
        previous_oid: previous.to_string(),
        result_oid: result.to_string(),
        moved_commits,
        moved_commit_ids,
        leftover: None,
    }
}

fn retire_session(
    repo: &Repository,
    worktree_path: &str,
    temporary: Option<&str>,
) -> Result<(), Error> {
    match temporary {
        Some(name) => prune_temporary(repo, name),
        None => remove_session(&open_repository(worktree_path)?),
    }
}

fn with_leftover(
    mut outcome: BranchIntegrationOutcome,
    worktree_path: &str,
    retired: Result<(), Error>,
) -> BranchIntegrationOutcome {
    if let (BranchIntegrationOutcome::Applied { leftover, .. }, Err(error)) =
        (&mut outcome, retired)
    {
        *leftover = Some(IntegrationLeftover {
            worktree_path: worktree_path.to_owned(),
            reason: error.to_string(),
        });
    }
    outcome
}

fn fast_forward(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
    environment: GitEnvironmentPolicy,
) -> Result<BranchIntegrationOutcome, Error> {
    let moved_ids = source_commits(repo, source, target)?;
    publish_result(repo, repo_path, &request.target_ref, target, source, environment)?;
    Ok(applied(request.operation, &request.target_ref, target, source, moved, moved_ids))
}

fn conflict_paths(index: &git2::Index) -> Result<Vec<String>, Error> {
    let mut paths = Vec::new();
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        if paths.len() == MAX_CONFLICT_PATHS {
            return Err(Error::Validation { reason: CONFLICT_COUNT_EXCEEDS_BOUND.to_owned() });
        }
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        let entry = crate::conflicts::first_conflict_side_entry(&conflict)
            .ok_or_else(|| Error::Validation { reason: CONFLICT_WITHOUT_PATH.to_owned() })?;
        paths.push(
            String::from_utf8(entry.path.clone())
                .map_err(|_| Error::Validation { reason: NON_UTF8_CONFLICT_PATH.to_owned() })?,
        );
    }
    Ok(paths)
}

fn temporary_worktree(
    repo: &Repository,
    branch_ref: &str,
) -> Result<(Repository, PathBuf, String), Error> {
    let mut random = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut random)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("{TEMP_NAME_PREFIX}{suffix}");
    let root = current_path(repo)?;
    let parent = root
        .parent()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_WITHOUT_PARENT.to_owned() })?;
    let path = parent.join(format!("{TEMP_PREFIX}{suffix}"));
    let branch = repo.find_reference(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&branch));
    {
        let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
        repo.worktree(&name, &path, Some(&options)).map_err(|error| git_err(OPERATION, error))?;
    }
    let opened = match crate::repository::open_admitted_linked_worktree(&path, OPERATION) {
        Ok(opened) => opened,
        Err(error) => return Err(with_rollback(error, prune_temporary(repo, &name))),
    };
    Ok((opened, path, name))
}

fn prune_temporary(repo: &Repository, name: &str) -> Result<(), Error> {
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    prune_reserved(repo, name)
}

fn prune_reserved(repo: &Repository, name: &str) -> Result<(), Error> {
    let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.prune(Some(&mut options)).map_err(|error| git_err(OPERATION, error))
}

fn temporary_name(repo: &Repository, path: &Path) -> Result<Option<String>, Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        if !name.starts_with(TEMP_NAME_PREFIX) {
            continue;
        }
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if same_path(worktree.path(), path)? {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

fn require_registered_integration_rebase(
    repo_path: &str,
    source_worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: &RebasePause,
) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let source = canonical_path(Path::new(source_worktree_path))?;
    let root = canonical_path(current_path(&repo)?)?;
    let name = if source == root {
        None
    } else {
        Some(temporary_name(&repo, &source)?.ok_or_else(|| Error::Validation {
            reason: TEMPORARY_REBASE_SOURCE_REQUIRED.to_owned(),
        })?)
    };
    let worktrees = list_worktrees(repo_path)?;
    let checked_out = checked_out_path(&worktrees, &request.source_ref)?
        .ok_or_else(|| Error::Validation { reason: REBASE_SOURCE_NOT_CHECKED_OUT.to_owned() })?;
    if !same_path(Path::new(checked_out), &source)? {
        return Err(Error::Validation { reason: REBASE_SOURCE_NOT_REGISTERED.to_owned() });
    }
    let source_repo = open_repository(source_worktree_path)?;
    if !read_session(&source_repo)?.is_some_and(|marker| &marker.request == request) {
        return Err(Error::Validation { reason: INVALID_SESSION.to_owned() });
    }
    let recoveries = list_rebase_recoveries(source_worktree_path)?;
    if !recoveries.entries.iter().any(|entry| {
        matches!(entry,
            RebaseRecoveryEntry::Available(recovery)
                if recovery.plan.head_oid == request.expected_source_oid
                    && recovery.plan.upstream_oid == request.expected_target_oid
                    && recovery.execution.pause.as_ref() == Some(pause)
        )
    }) {
        return Err(Error::Validation { reason: REBASE_SESSION_NOT_REGISTERED.to_owned() });
    }
    Ok(name)
}

pub fn continue_branch_integration_rebase(
    repo_path: &str,
    source_worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<BranchIntegrationOutcome, Error> {
    if request.operation != BranchIntegrationOperation::Rebase {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    branch_name(&request.source_ref)?;
    branch_name(&request.target_ref)?;
    let source = validated_oid(&request.expected_source_oid)?;
    let target = validated_oid(&request.expected_target_oid)?;
    let name =
        require_registered_integration_rebase(repo_path, source_worktree_path, request, &pause)?;
    let execution =
        match continue_rebase_plan(source_worktree_path, pause.clone(), environment, policy) {
            Ok(execution) => execution,
            Err(Error::RebaseConflict { sequencer_path, paths, .. }) => {
                let recoveries = list_rebase_recoveries(source_worktree_path)?;
                for entry in recoveries.entries {
                    if let RebaseRecoveryEntry::Available(recovery) = entry
                        && let Some(pause) = recovery.execution.pause
                        && same_path(Path::new(&pause.sequencer_path), &sequencer_path)?
                    {
                        return Ok(BranchIntegrationOutcome::Conflicted {
                            operation: BranchIntegrationOperation::Rebase,
                            worktree_path: pause.sequencer_path.clone(),
                            source_worktree_path: Some(source_worktree_path.to_owned()),
                            paths,
                            pause: Some(pause),
                        });
                    }
                }
                return Err(Error::Validation {
                    reason: REBASE_CONFLICT_NOT_REGISTERED.to_owned(),
                });
            }
            Err(error) => {
                // a rebase that can continue keeps what was solved.
                let kept =
                    list_rebase_recoveries(source_worktree_path)?.entries.iter().any(|entry| {
                        matches!(entry, RebaseRecoveryEntry::Available(recovery)
                        if recovery.can_continue && recovery.execution.pause.as_ref()
                            .is_some_and(|open| open.sequencer_path == pause.sequencer_path))
                    });
                if kept {
                    return Err(error);
                }
                let cleanup = abort_rebase(source_worktree_path, pause.clone())
                    .and_then(|_| cleanup_rebase_session(source_worktree_path, pause, environment))
                    .and_then(|()| open_repository(repo_path))
                    .and_then(|repo| retire_session(&repo, source_worktree_path, name.as_deref()));
                return Err(with_rollback(error, cleanup));
            }
        };
    if let Some(pause) = execution.pause {
        let sequencer = open_repository(&pause.sequencer_path)?;
        let paths = conflict_paths(&sequencer.index().map_err(|error| git_err(OPERATION, error))?)?;
        return Ok(BranchIntegrationOutcome::Conflicted {
            operation: BranchIntegrationOperation::Rebase,
            worktree_path: pause.sequencer_path.clone(),
            source_worktree_path: Some(source_worktree_path.to_owned()),
            paths,
            pause: Some(pause),
        });
    }
    let repo = open_repository(repo_path)?;
    let (moved, _) =
        repo.graph_ahead_behind(source, target).map_err(|error| git_err(OPERATION, error))?;
    let moved = u32::try_from(moved)
        .map_err(|_| Error::Validation { reason: SOURCE_COUNT_EXCEEDS_BOUND.to_owned() })?;
    let moved_ids = source_commits(&repo, source, target)?;
    let result = validated_oid(&execution.sequencer_head_oid)?;
    let outcome = applied(
        BranchIntegrationOperation::Rebase,
        &request.source_ref,
        source,
        result,
        moved,
        moved_ids,
    );
    let retired = retire_session(&repo, source_worktree_path, name.as_deref());
    Ok(with_leftover(outcome, source_worktree_path, retired))
}

pub fn abort_branch_integration_rebase(
    repo_path: &str,
    source_worktree_path: &str,
    request: &BranchIntegrationRequest,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    if request.operation != BranchIntegrationOperation::Rebase {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    branch_name(&request.source_ref)?;
    branch_name(&request.target_ref)?;
    validated_oid(&request.expected_source_oid)?;
    validated_oid(&request.expected_target_oid)?;
    let name =
        require_registered_integration_rebase(repo_path, source_worktree_path, request, &pause)?;
    let repo = open_repository(repo_path)?;
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    abort_rebase(source_worktree_path, pause.clone())?;
    cleanup_rebase_session(source_worktree_path, pause, environment)?;
    match name {
        Some(name) => prune_reserved(&repo, &name),
        None => remove_session(&open_repository(source_worktree_path)?),
    }
}

fn merge(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
    mode: IntegrationMode,
) -> Result<BranchIntegrationOutcome, Error> {
    if source == target {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    let base = repo.find_commit(target).map_err(|error| git_err(OPERATION, error))?;
    let head = repo.find_commit(source).map_err(|error| git_err(OPERATION, error))?;
    let mut index = repo
        .merge_commits(&base, &head, Some(&MergeOptions::new()))
        .map_err(|error| git_err(OPERATION, error))?;
    if index.len() > MAX_MERGE_INDEX_ENTRIES {
        return Err(Error::Validation { reason: MERGE_INDEX_EXCEEDS_BOUND.to_owned() });
    }
    if index.has_conflicts() && mode.policy.is_enabled() {
        structural_replay::resolve_merge_conflicts_in_memory(repo, &mut index)?;
    }
    if index.has_conflicts() {
        let target_path =
            checked_out_path(&list_worktrees(repo_path)?, &request.target_ref)?.map(str::to_owned);
        let (worktree, path, name) = if let Some(path) = target_path {
            let checked_out = open_repository(&path)?;
            let (staged, omitted) = staged_paths(&checked_out)?;
            if !staged.is_empty() {
                return Err(refusal(BranchIntegrationRejection::DirtyTarget {
                    paths: staged,
                    omitted,
                }));
            }
            (checked_out, PathBuf::from(path), None)
        } else {
            let (worktree, path, name) = temporary_worktree(repo, &request.target_ref)?;
            (worktree, path, Some(name))
        };
        let mut marked = false;
        let mut stopped = false;
        let merged = (|| -> Result<(String, Vec<String>), Error> {
            let path = path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: NON_UTF8_WORKTREE_PATH.to_owned() })?;
            let annotated = worktree
                .find_annotated_commit(source)
                .map_err(|error| git_err(OPERATION, error))?;
            let guarded = if name.is_none() {
                let incoming = worktree
                    .find_object(source, None)
                    .map_err(|error| git_err(OPERATION, error))?;
                let probe = merge_scoped_checkout(&worktree, source, target)?;
                let merged_ids = index
                    .iter()
                    .map(|entry| (PathBuf::from(OsString::from_vec(entry.path)), entry.id))
                    .collect();
                let guarded = guarded_checkout(&worktree, Some(&incoming), None, &probe)?;
                Some(guarded.also_writing(merged_ids))
            } else {
                None
            };
            let mut checkout = CheckoutBuilder::new();
            checkout.safe();
            write_session(&worktree, request)?;
            marked = true;
            let mut write = || {
                worktree
                    .merge(&[&annotated], Some(&mut MergeOptions::new()), Some(&mut checkout))
                    .map_err(|error| git_err(OPERATION, error))
            };
            match guarded {
                Some(guarded) => guarded.run(write)?,
                None => write()?,
            }
            stopped = true;
            let mut worktree_index = worktree.index().map_err(|error| git_err(OPERATION, error))?;
            if let Err(error) =
                structural_replay::record_stop_files(&worktree, mode.environment, &worktree_index)
            {
                tracing::warn!(%error, "the files of the stopped integration were not recorded");
            }
            if worktree_index.has_conflicts() && mode.policy.is_enabled() {
                let resolved =
                    structural_replay::resolve_merge_conflicts(&worktree, &mut worktree_index)?;
                record_resolutions(&worktree, mode.environment, resolved);
            }
            Ok((path.to_owned(), conflict_paths(&worktree_index)?))
        })();
        let (path, paths) = match merged {
            Ok(merged) => merged,
            Err(error) => {
                let cleanup = match &name {
                    Some(name) => {
                        drop(worktree);
                        prune_temporary(repo, name)
                    }
                    None if marked && !stopped => remove_session(&worktree),
                    None => Ok(()),
                };
                return Err(with_rollback(error, cleanup));
            }
        };
        if paths.is_empty() {
            drop(worktree);
            return continue_branch_integration_merge(repo_path, &path, request, mode.policy);
        }
        return Ok(BranchIntegrationOutcome::Conflicted {
            operation: request.operation,
            worktree_path: path,
            source_worktree_path: None,
            paths,
            pause: None,
        });
    }
    let tree_oid = index.write_tree_to(repo).map_err(|error| git_err(OPERATION, error))?;
    let tree = repo.find_tree(tree_oid).map_err(|error| git_err(OPERATION, error))?;
    let signature = repo.signature().map_err(|error| git_err(OPERATION, error))?;
    let message = merge_message(request)?;
    let moved_ids = source_commits(repo, source, target)?;
    let result = repo
        .commit(None, &signature, &signature, &message, &tree, &[&base, &head])
        .map_err(|error| git_err(OPERATION, error))?;
    publish_result(repo, repo_path, &request.target_ref, target, result, mode.environment)?;
    Ok(applied(request.operation, &request.target_ref, target, result, moved, moved_ids))
}

#[derive(Clone, Copy)]
struct IntegrationMode {
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
}

fn rebase(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
    mode: IntegrationMode,
) -> Result<BranchIntegrationOutcome, Error> {
    if moved == 0 {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    let moved_ids = source_commits(repo, source, target)?;
    let current = checked_out_path(&list_worktrees(repo_path)?, &request.source_ref)?
        .map(|path| same_path(Path::new(path), current_path(repo)?))
        .transpose()?
        .is_some_and(|same| same);
    let (source_path, temporary_name) = if current {
        (repo_path.to_owned(), None)
    } else {
        let (worktree, path, name) = temporary_worktree(repo, &request.source_ref)?;
        drop(worktree);
        let Some(path) = path.to_str() else {
            let error = Error::Validation { reason: NON_UTF8_WORKTREE_PATH.to_owned() };
            return Err(with_rollback(error, prune_temporary(repo, &name)));
        };
        (path.to_owned(), Some(name))
    };
    let mut marked = false;
    let execution = (|| -> Result<BranchIntegrationOutcome, Error> {
        let plan = build_rebase_plan(&source_path, &target.to_string(), &source.to_string())?;
        if plan.steps.is_empty() {
            return Err(refusal(BranchIntegrationRejection::Empty));
        }
        let source_repo = open_repository(&source_path)?;
        write_session(&source_repo, request)?;
        marked = true;
        let execution = execute_rebase_with_reflog(
            &source_path,
            &request.source_ref,
            plan,
            REFLOG_MESSAGE,
            mode.environment,
            mode.policy,
        )?;
        if let Some(pause) = execution.pause {
            let sequencer = crate::rebase::open_sequencer_repository(
                Path::new(&pause.sequencer_path),
                OPERATION,
            )?;
            let paths =
                conflict_paths(&sequencer.index().map_err(|error| git_err(OPERATION, error))?)?;
            return Ok(BranchIntegrationOutcome::Conflicted {
                operation: request.operation,
                worktree_path: pause.sequencer_path.clone(),
                source_worktree_path: Some(source_path.clone()),
                paths,
                pause: Some(pause),
            });
        }
        let result =
            crate::validation::parse_repository_oid(&source_repo, &execution.sequencer_head_oid)
                .map_err(|error| git_err(OPERATION, error))?;
        Ok(applied(request.operation, &request.source_ref, source, result, moved, moved_ids))
    })();
    let retire = || {
        if marked || temporary_name.is_some() {
            retire_session(repo, &source_path, temporary_name.as_deref())
        } else {
            Ok(())
        }
    };
    match execution {
        Ok(outcome @ BranchIntegrationOutcome::Conflicted { .. }) => Ok(outcome),
        Ok(outcome) => Ok(with_leftover(outcome, &source_path, retire())),
        Err(error) => Err(with_rollback(error, retire())),
    }
}

pub fn integrate_branches(
    repo_path: &str,
    request: &BranchIntegrationRequest,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<BranchIntegrationOutcome, Error> {
    let request = &BranchIntegrationRequest {
        source_ref: local_branch_ref(&request.source_ref)?,
        target_ref: local_branch_ref(&request.target_ref)?,
        ..request.clone()
    };
    let repo = open_repository(repo_path)?;
    current_path(&repo)?;
    let (source, target, candidate) = require_candidate(&repo, repo_path, request)?;
    match request.operation {
        BranchIntegrationOperation::FastForward => fast_forward(
            &repo,
            repo_path,
            request,
            source,
            target,
            candidate.source_commit_count,
            environment,
        ),
        BranchIntegrationOperation::Merge => merge(
            &repo,
            repo_path,
            request,
            source,
            target,
            candidate.source_commit_count,
            IntegrationMode { environment, policy },
        ),
        BranchIntegrationOperation::Rebase => rebase(
            &repo,
            repo_path,
            request,
            source,
            target,
            candidate.source_commit_count,
            IntegrationMode { environment, policy },
        ),
    }
}

pub fn list_branch_integration_sessions(
    repo_path: &str,
) -> Result<Vec<BranchIntegrationSession>, Error> {
    let repo = open_repository(repo_path)?;
    let worktrees = list_worktrees(repo_path)?;
    if worktrees.len() > MAX_WORKTREES {
        return Err(Error::Validation { reason: WORKTREE_COUNT_EXCEEDS_BOUND.to_owned() });
    }
    let mut sessions = Vec::new();
    for tree in &worktrees {
        if let Some(reason) = tree.unavailable_reason {
            let marker = match unavailable_session_marker(&repo, &tree.path) {
                Ok(marker) => marker,
                Err(_) => continue,
            };
            if let Some(marker) = marker {
                sessions.push(BranchIntegrationSession {
                    source_worktree_path: (marker.request.operation
                        == BranchIntegrationOperation::Rebase)
                        .then(|| tree.path.clone()),
                    request: marker.request,
                    worktree_path: tree.path.clone(),
                    pause: None,
                    unavailable_reason: Some(reason),
                });
            }
            continue;
        }
        if tree.prunable {
            continue;
        }
        let worktree = open_repository(&tree.path)?;
        let Some(marker) = read_session(&worktree)? else {
            continue;
        };
        let path = canonical_path(current_path(&worktree)?)?;
        let path = path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: NON_UTF8_SESSION_PATH.to_owned() })?;
        match marker.request.operation {
            BranchIntegrationOperation::Merge if worktree.state() == RepositoryState::Merge => {
                require_merge_session(repo_path, path, &marker.request)?;
                sessions.push(BranchIntegrationSession {
                    request: marker.request,
                    worktree_path: path.to_owned(),
                    source_worktree_path: None,
                    pause: None,
                    unavailable_reason: None,
                });
            }
            BranchIntegrationOperation::Rebase => {
                let recoveries = list_rebase_recoveries(path)?;
                for entry in recoveries.entries {
                    let RebaseRecoveryEntry::Available(recovery) = entry else {
                        continue;
                    };
                    if recovery.plan.head_oid != marker.request.expected_source_oid
                        || recovery.plan.upstream_oid != marker.request.expected_target_oid
                    {
                        continue;
                    }
                    let Some(pause) = recovery.execution.pause else {
                        continue;
                    };
                    require_registered_integration_rebase(
                        repo_path,
                        path,
                        &marker.request,
                        &pause,
                    )?;
                    sessions.push(BranchIntegrationSession {
                        request: marker.request.clone(),
                        worktree_path: pause.sequencer_path.clone(),
                        source_worktree_path: Some(path.to_owned()),
                        pause: Some(pause),
                        unavailable_reason: None,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(sessions)
}

fn unavailable_session_marker(
    repo: &Repository,
    worktree_path: &str,
) -> Result<Option<SessionMarker>, Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if worktree.path().to_str() == Some(worktree_path) {
            let marker_path =
                repo.commondir().join(WORKTREE_ADMIN_DIR).join(name).join(SESSION_FILE);
            return read_session_path(&marker_path);
        }
    }
    Ok(None)
}

fn require_merge_session(
    repo_path: &str,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<(Repository, Oid, Oid, Option<String>), Error> {
    if request.operation != BranchIntegrationOperation::Merge {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    branch_name(&request.source_ref)?;
    branch_name(&request.target_ref)?;
    if request.source_ref == request.target_ref {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    let source = validated_oid(&request.expected_source_oid)?;
    let target = validated_oid(&request.expected_target_oid)?;
    let root = open_repository(repo_path)?;
    let worktree_path = canonical_path(Path::new(worktree_path))?;
    let root_path = canonical_path(current_path(&root)?)?;
    let temporary = if worktree_path == root_path {
        None
    } else {
        Some(temporary_name(&root, &worktree_path)?.ok_or_else(|| Error::Validation {
            reason: TEMPORARY_MERGE_WORKTREE_REQUIRED.to_owned(),
        })?)
    };
    let worktrees = list_worktrees(repo_path)?;
    let registered = checked_out_path(&worktrees, &request.target_ref)?
        .ok_or_else(|| Error::Validation { reason: MERGE_TARGET_NOT_CHECKED_OUT.to_owned() })?;
    if !same_path(Path::new(registered), &worktree_path)? {
        return Err(refusal(BranchIntegrationRejection::CheckedOutElsewhere {
            branch_ref: request.target_ref.clone(),
            path: registered.to_owned(),
        }));
    }
    let worktree = open_repository(
        worktree_path
            .to_str()
            .ok_or_else(|| Error::Validation { reason: NON_UTF8_WORKTREE_PATH.to_owned() })?,
    )?;
    if !read_session(&worktree)?.is_some_and(|marker| &marker.request == request) {
        return Err(Error::Validation { reason: INVALID_SESSION.to_owned() });
    }
    if worktree.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: MERGE_STATE_REQUIRED.to_owned() });
    }
    let head = worktree.head().map_err(|error| git_err(OPERATION, error))?;
    if head.name().map_err(|error| git_err(OPERATION, error))? != request.target_ref.as_str() {
        return Err(Error::Validation { reason: MERGE_TARGET_CHANGED.to_owned() });
    }
    if head.peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id() != target
        || tip(&worktree, &request.target_ref)? != target
    {
        return Err(refusal(BranchIntegrationRejection::Stale {
            branch_ref: request.target_ref.clone(),
        }));
    }
    let mut merge_head = String::new();
    fs::File::open(worktree.path().join(MERGE_HEAD_FILE))
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?
        .take(MAX_MERGE_HEAD_BYTES as u64 + 1)
        .read_to_string(&mut merge_head)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if merge_head.len() > MAX_MERGE_HEAD_BYTES {
        return Err(Error::OutputLimitExceeded {
            operation: OPERATION,
            limit: MAX_MERGE_HEAD_BYTES,
        });
    }
    if merge_head.lines().count() != 1 || merge_head.trim() != source.to_string() {
        return Err(Error::Validation { reason: MERGE_SOURCE_CHANGED.to_owned() });
    }
    drop(head);
    Ok((worktree, source, target, temporary))
}

fn record_resolutions(
    worktree: &Repository,
    environment: GitEnvironmentPolicy,
    resolved: Vec<String>,
) {
    let paths: Vec<Vec<u8>> = resolved.into_iter().map(String::into_bytes).collect();
    crate::sequence_state::record_automatic_resolutions(worktree, environment, &paths);
}

pub fn continue_branch_integration_merge(
    repo_path: &str,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
    policy: StructuralPolicy,
) -> Result<BranchIntegrationOutcome, Error> {
    let (worktree, source, target, temporary) =
        require_merge_session(repo_path, worktree_path, request)?;
    let mut index = worktree.index().map_err(|error| git_err(OPERATION, error))?;
    if index.has_conflicts() && policy.is_enabled() {
        let resolved = structural_replay::resolve_untouched_merge_conflicts(&worktree, &mut index)?;
        record_resolutions(&worktree, GitEnvironmentPolicy::ScrubInherited, resolved);
    }
    if index.has_conflicts() {
        return Err(Error::Validation { reason: UNRESOLVED_MERGE_CONFLICTS.to_owned() });
    }
    let tree = crate::commit::staged_tree(&worktree, |error| git_err(OPERATION, error))?;
    let base = worktree.find_commit(target).map_err(|error| git_err(OPERATION, error))?;
    let head = worktree.find_commit(source).map_err(|error| git_err(OPERATION, error))?;
    let signature = worktree.signature().map_err(|error| git_err(OPERATION, error))?;
    let message = merge_message(request)?;
    let result = worktree
        .commit(None, &signature, &signature, &message, &tree, &[&base, &head])
        .map_err(|error| git_err(OPERATION, error))?;
    let (moved, _) =
        worktree.graph_ahead_behind(source, target).map_err(|error| git_err(OPERATION, error))?;
    let moved = u32::try_from(moved)
        .map_err(|_| Error::Validation { reason: SOURCE_COUNT_EXCEEDS_BOUND.to_owned() })?;
    let moved_ids = source_commits(&worktree, source, target)?;
    update_ref(&worktree, &request.target_ref, target, result)?;
    let outcome = applied(
        BranchIntegrationOperation::Merge,
        &request.target_ref,
        target,
        result,
        moved,
        moved_ids,
    );
    let settled = settle_merge_state(&worktree);
    drop((tree, base, head));
    drop(worktree);
    let retired = open_repository(repo_path)
        .and_then(|root| retire_session(&root, worktree_path, temporary.as_deref()));
    let retired = if temporary.is_some() { retired } else { settled.and(retired) };
    Ok(with_leftover(outcome, worktree_path, retired))
}

pub fn abort_branch_integration_merge(
    repo_path: &str,
    worktree_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<(), Error> {
    let (worktree, source, target, temporary) =
        require_merge_session(repo_path, worktree_path, request)?;
    let root = open_repository(repo_path)?;
    let _reservation = crate::checkout_reservations::lock_common(root.commondir())?;
    match temporary {
        Some(name) => {
            drop(worktree);
            prune_reserved(&root, &name)
        }
        None => {
            let _change = OpenChange::begin(OPERATION)?;
            finishing(|| restore_merge_paths(&worktree, source, target))?;
            settle_merge_state(&worktree)?;
            remove_session(&worktree)
        }
    }
}

fn require_active_rebase_conflict(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
    request: &BranchIntegrationRequest,
    pause: &RebasePause,
) -> Result<bool, Error> {
    if request.operation != BranchIntegrationOperation::Rebase
        || !same_path(Path::new(&pause.sequencer_path), Path::new(sequencer_path))?
    {
        return Err(Error::Validation { reason: INVALID_CONFLICT_SESSION.to_owned() });
    }
    require_registered_integration_rebase(repo_path, source_worktree_path, request, pause)?;
    let recoveries = list_rebase_recoveries(source_worktree_path)?;
    let conflicting = recoveries.entries.iter().find_map(|entry| match entry {
        RebaseRecoveryEntry::Available(recovery)
            if recovery.execution.pause.as_ref() == Some(pause) =>
        {
            let conflicting = recovery.phase == RebaseRecoveryPhase::Conflict;
            (conflicting || recovery.can_continue).then_some(conflicting)
        }
        _ => None,
    });
    conflicting.ok_or_else(conflict_not_registered)
}

fn conflict_not_registered() -> Error {
    Error::Validation { reason: REBASE_CONFLICT_NOT_REGISTERED.to_owned() }
}

pub fn get_branch_integration_conflicts(
    repo_path: &str,
    source_worktree_path: Option<&str>,
    sequencer_path: &str,
    request: &BranchIntegrationRequest,
    pause: Option<&RebasePause>,
) -> Result<Vec<MergeConflict>, Error> {
    let read = |conflicting: bool| {
        if conflicting { crate::get_merge_conflicts(sequencer_path) } else { Ok(Vec::new()) }
    };
    with_conflict_session(repo_path, source_worktree_path, sequencer_path, request, pause, read)
}

pub fn resolve_branch_integration_conflicts(
    repo_path: &str,
    source_worktree_path: Option<&str>,
    sequencer_path: &str,
    request: &BranchIntegrationRequest,
    pause: Option<&RebasePause>,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    let resolve = |conflicting: bool| {
        if !conflicting {
            return Err(conflict_not_registered());
        }
        crate::resolve_merge_conflicts(sequencer_path, resolutions)
    };
    with_conflict_session(repo_path, source_worktree_path, sequencer_path, request, pause, resolve)
}

fn with_conflict_session<T>(
    repo_path: &str,
    source_worktree_path: Option<&str>,
    sequencer_path: &str,
    request: &BranchIntegrationRequest,
    pause: Option<&RebasePause>,
    action: impl FnOnce(bool) -> Result<T, Error>,
) -> Result<T, Error> {
    match (source_worktree_path, pause) {
        (Some(source), Some(pause)) => {
            let conflicting =
                require_active_rebase_conflict(repo_path, source, sequencer_path, request, pause)?;
            with_admitted_worktree(Path::new(source), OPERATION, || action(conflicting))
        }
        (None, None) => {
            require_merge_session(repo_path, sequencer_path, request)?;
            action(true)
        }
        _ => Err(Error::Validation { reason: INVALID_CONFLICT_SESSION.to_owned() }),
    }
}
