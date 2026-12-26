mod choose;
mod paths;
mod preview;
mod read;
mod session;

use std::path::Path;

use git2::{ErrorCode, ObjectType, Oid, Repository};
use shared_errors::{BisectRejection, Error};
use shared_types::bisect::{BisectRequest, BisectState, BisectVerdict};

use crate::validation::validated_oid;
use crate::worktrees::WorktreePlacement;
use crate::{GitEnvironmentPolicy, open_change::OpenChange};

pub use preview::preview_bisect;
pub use read::{BisectRangeQuery, read_bisect_states};

pub fn possible_bisect_commits(
    repo_path: &str,
    query: &BisectRangeQuery<'_>,
    skipped: &[String],
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    let repo = crate::repository::open_repository(repo_path)?;
    read::possible_commits(&repo, environment, query, skipped, checkpoint)
}

const START_OPERATION: &str = "start_bisect";
const STEP_OPERATION: &str = "step_bisect";
const STOP_OPERATION: &str = "stop_bisect";
const OWNERSHIP_OPERATION: &str = "bisect_worktree_ownership";
const BISECT_SHORT_OID_CHARS: usize = 12;
const STOP_FORCE_DIRTY: u8 = 1;
const STOP_FORCE_LOCKED: u8 = 2;

pub struct BisectStopOptions<'a> {
    pub force: bool,
    pub confirm_without_backup: bool,
    pub confirmed_unsaved_paths: Option<&'a [String]>,
}

pub(crate) fn validate_bisect_paths(paths: &[String]) -> Result<(), Error> {
    if paths.len() > shared_types::bisect::MAX_BISECT_PATHS {
        return Err(Error::Validation { reason: "too many bisect path limits".to_owned() });
    }
    Ok(())
}

pub(crate) fn classify_pair(
    repo: &Repository,
    good_id: Oid,
    bad_id: Oid,
    operation: &'static str,
) -> Result<bool, Error> {
    if good_id == bad_id {
        return Err(Error::Bisect { reason: BisectRejection::SameCommit });
    }
    if crate::revision::reachable_from_head(repo, good_id, bad_id, operation)? {
        return Err(Error::Bisect { reason: BisectRejection::Swapped });
    }
    match repo.merge_base(good_id, bad_id) {
        Ok(_) => {}
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Err(Error::Bisect { reason: BisectRejection::Unrelated });
        }
        Err(error) => return Err(crate::repository::git_err(operation, error)),
    }
    let good_is_ancestor_of_bad =
        crate::revision::reachable_from_head(repo, bad_id, good_id, operation)?;
    Ok(!good_is_ancestor_of_bad)
}

fn short_oid(oid: Oid) -> String {
    oid.to_string().chars().take(BISECT_SHORT_OID_CHARS).collect()
}

fn initial_merge_base(repo: &Repository, bad: Oid, good: Oid) -> Result<Oid, Error> {
    repo.merge_bases_many(&[bad, good])
        .map_err(|error| crate::repository::git_err(START_OPERATION, error))?
        .first()
        .copied()
        .ok_or(Error::Bisect { reason: BisectRejection::Unrelated })
}

fn bisect_worktree_names(repo: &Repository, bad_id: Oid) -> Result<(String, String), Error> {
    let workdir = repo.workdir().ok_or_else(|| Error::Validation {
        reason: "bisect requires a repository worktree".to_owned(),
    })?;
    let repo_name = workdir.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        Error::Validation { reason: "repository path is not valid UTF-8".to_owned() }
    })?;
    let short = short_oid(bad_id);
    let admin_name = format!("{}{short}", read::BISECT_ADMIN_PREFIX);
    let folder_name = format!("{repo_name}-bisect-{short}");
    Ok((admin_name, folder_name))
}

pub(crate) fn is_own_bisect_worktree(
    repo: &Repository,
    operation: &'static str,
) -> Result<bool, Error> {
    read::bisect_marker_present(repo, operation)
}

pub fn is_own_bisect_worktree_path(repo_path: &str, worktree_path: &str) -> Result<bool, Error> {
    let linked = crate::repository::open_admitted_linked_worktree(
        Path::new(worktree_path),
        OWNERSHIP_OPERATION,
    )?;
    require_same_repository(repo_path, &linked, OWNERSHIP_OPERATION)?;
    is_own_bisect_worktree(&linked, OWNERSHIP_OPERATION)
}

pub fn validate_bisect_run_worktree(
    repo_path: &str,
    worktree_path: &str,
    expected_commit_oid: Option<&str>,
) -> Result<(), Error> {
    let linked = crate::repository::open_admitted_linked_worktree(
        Path::new(worktree_path),
        OWNERSHIP_OPERATION,
    )?;
    require_same_repository(repo_path, &linked, OWNERSHIP_OPERATION)?;
    if !linked.is_worktree() || !is_own_bisect_worktree(&linked, OWNERSHIP_OPERATION)? {
        return Err(Error::Bisect { reason: BisectRejection::RunRequiresOwnWorktree });
    }
    if !read::bisect_is_running(&linked)? {
        return Err(Error::Bisect { reason: BisectRejection::NotRunning });
    }
    if read::bisect_without_checkout(&linked)? {
        return Err(Error::Bisect { reason: BisectRejection::WithoutCheckout });
    }
    if let Some(expected) = expected_commit_oid {
        let expected = validated_oid(expected)?.to_string();
        if read::current_head_oid(&linked)?.as_deref() != Some(expected.as_str()) {
            return Err(Error::Bisect { reason: BisectRejection::CommitMoved });
        }
    }
    Ok(())
}

const RUN_MARK_FILE: &str = "gitvane-bisect-run";

fn run_mark(worktree_path: &str) -> Result<std::path::PathBuf, Error> {
    let linked = crate::repository::open_admitted_linked_worktree(
        Path::new(worktree_path),
        OWNERSHIP_OPERATION,
    )?;
    Ok(linked.path().join(RUN_MARK_FILE))
}

pub fn mark_bisect_run(worktree_path: &str) -> Result<(), Error> {
    std::fs::write(run_mark(worktree_path)?, [])
        .map_err(|error| Error::Git { operation: OWNERSHIP_OPERATION, detail: error.to_string() })
}

pub fn take_bisect_run_mark(worktree_path: &str) -> Result<bool, Error> {
    match std::fs::remove_file(run_mark(worktree_path)?) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Git { operation: OWNERSHIP_OPERATION, detail: error.to_string() }),
    }
}

fn require_same_repository(
    repo_path: &str,
    linked: &Repository,
    operation: &'static str,
) -> Result<(), Error> {
    let repo = crate::repository::open_repository(repo_path)?;
    let canonicalize = |path: &Path| {
        path.canonicalize().map_err(|error| Error::Git { operation, detail: error.to_string() })
    };
    if canonicalize(repo.commondir())? == canonicalize(linked.commondir())? {
        Ok(())
    } else {
        Err(Error::Worktree {
            operation,
            detail: "worktree does not belong to this repository".to_owned(),
        })
    }
}

fn existing_own_bisect(repo_path: &str) -> Result<bool, Error> {
    for record in crate::worktrees::list_worktrees(repo_path)? {
        if record.unavailable_reason.is_some() || record.prunable {
            continue;
        }
        let checkout = Path::new(&record.path);
        if !read::worktree_bisect_interesting(checkout, START_OPERATION)? {
            continue;
        }
        let linked = crate::repository::open_admitted_linked_worktree(checkout, START_OPERATION)?;
        if is_own_bisect_worktree(&linked, START_OPERATION)? && read::bisect_is_running(&linked)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn cleanup_failure_note<T>(result: Result<T, Error>) -> Option<String> {
    result.err().map(|error| error.to_string())
}

fn with_cleanup_failures(error: Error, notes: &[Option<String>]) -> Error {
    let joined: Vec<&str> = notes.iter().filter_map(|note| note.as_deref()).collect();
    if joined.is_empty() {
        return error;
    }
    Error::Bisect {
        reason: BisectRejection::Git {
            detail: format!("{error}; cleanup also failed: {}", joined.join("; ")),
        },
    }
}

fn with_removal_cleanup(error: Error, repo_path: &str, worktree_path: &str) -> Error {
    let removal_result = crate::worktrees::remove_worktree(
        repo_path,
        worktree_path,
        STOP_FORCE_DIRTY | STOP_FORCE_LOCKED,
    );
    with_cleanup_failures(error, &[cleanup_failure_note(removal_result)])
}

fn cleanup_start_worktree(
    linked: &Repository,
    repo_path: &str,
    worktree_path: &str,
    environment: GitEnvironmentPolicy,
) -> Vec<Option<String>> {
    let reset_result = reset_bisect(linked, environment, START_OPERATION, true);
    let removal_result = crate::worktrees::remove_worktree(
        repo_path,
        worktree_path,
        STOP_FORCE_DIRTY | STOP_FORCE_LOCKED,
    );
    vec![cleanup_failure_note(reset_result), cleanup_failure_note(removal_result)]
}

fn reset_bisect(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    operation: &'static str,
    target_head: bool,
) -> Result<(), Error> {
    session::reset(repo, environment, operation, target_head)
}

pub fn start_bisect(
    repo_path: &str,
    request: &BisectRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BisectState, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    validate_bisect_paths(&request.paths)?;
    let good_id = crate::revision::revparse_peeled(&repo, &request.good, ObjectType::Commit)?.id();
    let bad_id = crate::revision::revparse_peeled(&repo, &request.bad, ObjectType::Commit)?.id();
    let merge_base_first = classify_pair(&repo, good_id, bad_id, START_OPERATION)?;
    if existing_own_bisect(repo_path)? {
        return Err(Error::Bisect { reason: BisectRejection::AlreadyRunning });
    }
    let first_commit = if merge_base_first {
        initial_merge_base(&repo, bad_id, good_id)?
    } else {
        let bad_text = bad_id.to_string();
        let good_text = vec![good_id.to_string()];
        let query = BisectRangeQuery {
            bad: &bad_text,
            good: &good_text,
            first_parent: request.first_parent,
            paths: &request.paths,
        };
        let vars = read::bisect_vars(&repo, environment, &query, &|| Ok(()))?;
        let Some(next) = vars.next_commit else {
            return Err(Error::Bisect { reason: BisectRejection::NothingToTest });
        };
        validated_oid(&next)?
    };
    let (admin_name, folder_name) = bisect_worktree_names(&repo, bad_id)?;
    let change = OpenChange::begin(START_OPERATION)?;
    let created = crate::worktrees::add_detached_worktree(
        repo_path,
        &admin_name,
        &folder_name,
        &first_commit.to_string(),
        WorktreePlacement::OutsideRepository,
        environment,
    )?;
    let worktree_path = created.worktree.path;
    let target = Path::new(&worktree_path);
    let linked = crate::repository::open_admitted_linked_worktree(target, START_OPERATION)
        .map_err(|error| with_removal_cleanup(error, repo_path, &worktree_path))?;
    read::write_bisect_marker(&linked, START_OPERATION)
        .map_err(|error| with_removal_cleanup(error, repo_path, &worktree_path))?;
    let outcome = (|| -> Result<BisectState, Error> {
        let end = session::start(&linked, request, bad_id, good_id, environment)?;
        tracing::debug!(commit = ?end.commit(), "bisect started");
        read::read_one_worktree_bisect_state(
            &linked,
            &worktree_path,
            true,
            environment,
            &|| Ok(()),
        )?
        .ok_or_else(|| Error::Bisect {
            reason: BisectRejection::Git { detail: "bisect start produced no state".to_owned() },
        })
    })();
    let state = outcome.map_err(|error| {
        let notes = cleanup_start_worktree(&linked, repo_path, &worktree_path, environment);
        with_cleanup_failures(error, &notes)
    })?;
    change.complete();
    Ok(state)
}

pub fn step_bisect(
    repo_path: &str,
    worktree_path: &str,
    expected_commit_oid: &str,
    verdict: BisectVerdict,
    environment: GitEnvironmentPolicy,
) -> Result<BisectState, Error> {
    let target = Path::new(worktree_path);
    let linked = crate::repository::open_admitted_linked_worktree(target, STEP_OPERATION)?;
    require_same_repository(repo_path, &linked, STEP_OPERATION)?;
    let is_ours = is_own_bisect_worktree(&linked, STEP_OPERATION)?;
    if !read::bisect_is_running(&linked)? {
        return Err(Error::Bisect { reason: BisectRejection::NotRunning });
    }
    if read::bisect_without_checkout(&linked)? {
        return Err(Error::Bisect { reason: BisectRejection::WithoutCheckout });
    }
    let expected = validated_oid(expected_commit_oid)?;
    let current = read::current_head_oid(&linked)?;
    if current.as_deref() != Some(expected.to_string().as_str()) {
        return Err(Error::Bisect { reason: BisectRejection::CommitMoved });
    }
    if !matches!(verdict, BisectVerdict::Next) {
        let entries = crate::status::worktree_status_entries(&linked)?;
        let modified: Vec<String> = entries
            .iter()
            .filter(|entry| {
                !matches!(entry.worktree_status, shared_types::WorkingTreeStatus::Untracked)
            })
            .map(|entry| entry.path.clone())
            .collect();
        if !modified.is_empty() {
            let total = modified.len();
            let paths =
                modified.into_iter().take(shared_errors::MAX_DISPLAYED_CONFLICT_PATHS).collect();
            return Err(Error::Bisect { reason: BisectRejection::LocalChanges { paths, total } });
        }
    }
    let change = OpenChange::begin(STEP_OPERATION)?;
    let end = session::step(&linked, expected, verdict, environment)?;
    tracing::debug!(commit = ?end.commit(), "bisect advanced");
    let state = read::read_one_worktree_bisect_state(
        &linked,
        worktree_path,
        is_ours,
        environment,
        &|| Ok(()),
    )?
    .ok_or(Error::Bisect { reason: BisectRejection::NotRunning })?;
    change.complete();
    Ok(state)
}

pub fn stop_bisect(
    repo_path: &str,
    worktree_path: &str,
    options: BisectStopOptions<'_>,
    staged: &mut Option<crate::StagedWorktreeRemoval>,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let target = Path::new(worktree_path);
    let linked = crate::repository::open_admitted_linked_worktree(target, STOP_OPERATION)?;
    require_same_repository(repo_path, &linked, STOP_OPERATION)?;
    let is_ours = is_own_bisect_worktree(&linked, STOP_OPERATION)?;
    if !is_ours {
        if !read::bisect_is_running(&linked)? {
            return Err(Error::Bisect { reason: BisectRejection::NotRunning });
        }
        let change = OpenChange::begin(STOP_OPERATION)?;
        reset_bisect(&linked, environment, STOP_OPERATION, false)?;
        change.complete();
        return Ok(None);
    }
    let (modified, untracked) = crate::worktrees::worktree_dirty_counts(repo_path, worktree_path)?;
    let confirmed = options.force
        || options.confirm_without_backup
        || options.confirmed_unsaved_paths.is_some();
    if modified + untracked > 0 && !confirmed {
        return Err(Error::WorktreeRemoveDirtyCounts {
            worktree_path: worktree_path.to_owned(),
            modified,
            untracked,
        });
    }
    let empty_confirmation: &[String] = &[];
    let confirmation = options
        .confirmed_unsaved_paths
        .or(options.confirm_without_backup.then_some(empty_confirmation));
    let force_level =
        if options.force { STOP_FORCE_DIRTY | STOP_FORCE_LOCKED } else { STOP_FORCE_DIRTY };
    let change = OpenChange::begin(STOP_OPERATION)?;
    let state = crate::worktrees::stage_worktree_removal(
        repo_path,
        worktree_path,
        force_level,
        confirmation,
        staged,
    )?;
    change.complete();
    Ok(Some(state.worktree.path))
}
