use std::{
    collections::BTreeSet,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use git2::{Delta, DiffOptions, ErrorCode, FileMode, Oid, Repository, RepositoryState};
use shared_errors::{Error, RebaseCause, RebasedLeft};
use shared_types::{CommitOutcome, RebaseExecution, RebaseRecoveryEntry};

use crate::{
    StructuralPolicy,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    git_environment::{
        GitEnvironmentPolicy, capture_drained_output, select_repository_location,
        worktree_git_command,
    },
    rebase::{
        checkout_collision_error, checkout_rebase_tree, ensure_no_active_rebase_in,
        list_rebase_recoveries,
    },
    repository::open_repository,
    sequence_state::repository_operation_in_progress,
    structural_replay,
    validation::validated_oid,
};

const OPERATION: &str = "native_rebase";
const DIRECTORY_FLAG: &str = "-C";
const REBASE_COMMAND: &str = "rebase";
const AUTOSTASH_FLAG: &str = "--autostash";
const ONTO_FLAG: &str = "--onto";
const CONFIG_FLAG: &str = "-c";
const KEEP_OTHER_REFS_CONFIG: &str = "rebase.updateRefs=false";
const IGNORE_CASE_CONFIG: &str = "core.ignorecase";
const COLLISION_STEP: &str = "checkout";
const COLLISION_DETAIL: &str = "a file that is not tracked would be overwritten";
const CONTINUE_FLAG: &str = "--continue";
const SKIP_FLAG: &str = "--skip";
const ABORT_FLAG: &str = "--abort";
const REBASE_HEAD: &str = "REBASE_HEAD";
const EMPTY_DIAGNOSTIC: &str = "git rebase failed without diagnostic output";
const MISSING_CONFLICT_PATH: &str = "rebase conflict did not identify a path";
const SOURCE_CHANGED: &str = "the source branch or tip changed before rebase";
const NO_ACTIVE_REBASE: &str = "no paused rebase is recoverable in this repository";
const OPERATION_IN_PROGRESS: &str = "complete the current Git operation before starting a rebase";
const APPLIED_COUNT_OVERFLOW: &str = "applied rebase commit count exceeds the supported range";
const NO_STEPS_APPLIED: u32 = 0;
const MAX_ERROR_CHARS: usize = 4096;
const MAX_REBASE_STDERR_BYTES: usize = 64 * 1024;
const GIT_EDITOR: &str = "GIT_EDITOR";
const GIT_REFLOG_ACTION: &str = "GIT_REFLOG_ACTION";
const PULL_REBASE_REFLOG_ACTION: &str = "pull --rebase";
const HEAD_REFERENCE: &str = "HEAD";
const REBASE_START_REFLOG_MARKER: &str = " (start)";
const REBASE_REFLOG_ACTION_SEPARATOR: &str = ": ";
const NONINTERACTIVE_EDITOR: &str = "true";

#[derive(Clone, Copy)]
pub(crate) enum RebaseOrigin {
    Direct,
    Pull,
}

impl RebaseOrigin {
    fn reflog_action(self) -> Option<&'static str> {
        match self {
            Self::Direct => None,
            Self::Pull => Some(PULL_REBASE_REFLOG_ACTION),
        }
    }

    fn recorded_in(repo: &Repository) -> Result<Self, Error> {
        let reflog =
            repo.reflog(HEAD_REFERENCE).map_err(|error| rebase_error(error.to_string()))?;
        let start_action = reflog
            .iter()
            .find_map(|entry| match entry.message() {
                Ok(message) => {
                    message.and_then(start_entry_action).map(|action| Ok(action.to_owned()))
                }
                Err(error) => Some(Err(rebase_error(error.to_string()))),
            })
            .transpose()?;
        Ok(match start_action.as_deref() {
            Some(PULL_REBASE_REFLOG_ACTION) => Self::Pull,
            _ => Self::Direct,
        })
    }
}

fn start_entry_action(message: &str) -> Option<&str> {
    let (prefix, _) = message.split_once(REBASE_REFLOG_ACTION_SEPARATOR)?;
    prefix.strip_suffix(REBASE_START_REFLOG_MARKER)
}

#[derive(Clone, Copy)]
struct RebaseMode {
    autostash: bool,
    origin: RebaseOrigin,
    alone: bool,
}

struct StagedChanges {
    head: Oid,
    tree: Oid,
}

pub fn run_native_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        None,
        expected_head_oid,
        RebaseMode { autostash: false, origin: RebaseOrigin::Direct, alone: false },
        environment,
        policy,
    )
}

pub fn run_native_rebase_alone(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        None,
        expected_head_oid,
        RebaseMode { autostash: false, origin: RebaseOrigin::Direct, alone: true },
        environment,
        policy,
    )
}

pub fn run_native_rebase_onto(
    repo_path: &str,
    upstream_oid: &str,
    newbase_oid: &str,
    expected_head_oid: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        Some(newbase_oid),
        expected_head_oid,
        RebaseMode { autostash: false, origin: RebaseOrigin::Direct, alone: false },
        environment,
        policy,
    )
}

pub(crate) fn run_native_pull_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    autostash: bool,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        None,
        expected_head_oid,
        RebaseMode { autostash, origin: RebaseOrigin::Pull, alone: false },
        environment,
        policy,
    )
}

fn run_native_rebase_with_autostash(
    repo_path: &str,
    upstream_oid: &str,
    newbase_oid: Option<&str>,
    expected_head_oid: &str,
    mode: RebaseMode,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let RebaseMode { autostash, .. } = mode;
    let upstream = validated_oid(upstream_oid)?;
    let newbase = newbase_oid.map(validated_oid).transpose()?;
    let expected_head = validated_oid(expected_head_oid)?;
    let repo = open_repository(repo_path)?;
    if native_rebase_state(&repo) {
        return Err(Error::RebaseInProgress);
    }
    if repository_operation_in_progress(&repo)? {
        return Err(Error::Validation { reason: OPERATION_IN_PROGRESS.to_owned() });
    }
    let actual_head = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    if actual_head != expected_head {
        return Err(rebase_error(SOURCE_CHANGED.to_owned()));
    }
    let recoveries = list_rebase_recoveries(repo_path)?;
    if recoveries.entries.iter().any(|entry| {
        matches!(entry, RebaseRecoveryEntry::Available(recovery) if recovery.can_continue || recovery.can_abort)
    }) {
        return Err(Error::RebaseInProgress);
    }
    ensure_no_active_rebase_in(&repo)?;
    let staged = if autostash { staged_entries(&repo, expected_head)? } else { None };
    let newbase_text = newbase.map(|oid| oid.to_string());
    let replay_base = match newbase {
        Some(oid) => oid,
        None => upstream,
    };
    let replay_base_in_history = replay_base == expected_head
        || repo
            .graph_descendant_of(expected_head, replay_base)
            .map_err(|error| rebase_error(error.to_string()))?;
    if !replay_base_in_history {
        preflight_untracked_collision(&repo, expected_head, replay_base)?;
    }
    if let Some(path) = replay_collision(&repo, expected_head, upstream, newbase)? {
        return Err(collision(&path));
    }
    let arguments = match &newbase_text {
        Some(newbase) => vec![ONTO_FLAG, newbase.as_str(), upstream_oid],
        None => vec![upstream_oid],
    };
    match run_with_policy(&repo, repo_path, &arguments, mode, environment, policy) {
        Err(left @ (Error::RebaseConflict { .. } | Error::OperationTimedOut { .. })) => {
            return Err(left);
        }
        Err(error) => {
            if native_rebase_state(&repo) {
                abort_native_rebase(repo_path, environment)?;
            }
            if let Some(staged) = staged
                && !unmerged_index(&repo)?
            {
                restore_staged_entries(&repo, staged)?;
            }
            return Err(error);
        }
        Ok(()) => {}
    }
    if autostash && unmerged_index(&repo)? {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::ConflictsKeptInStash });
    }
    if let Some(staged) = staged {
        restore_staged_entries(&repo, staged)?;
    }
    let after = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    let replayed_nothing = after == actual_head
        || (newbase.is_none()
            && repo
                .graph_descendant_of(actual_head, upstream)
                .map_err(|error| rebase_error(error.to_string()))?);
    let applied_step_count = if replayed_nothing {
        NO_STEPS_APPLIED
    } else {
        let (applied, _) = repo
            .graph_ahead_behind(after, replay_base)
            .map_err(|error| rebase_error(error.to_string()))?;
        u32::try_from(applied).map_err(|_| rebase_error(APPLIED_COUNT_OVERFLOW.to_owned()))?
    };
    Ok(RebaseExecution { sequencer_head_oid: head_oid(&repo)?, applied_step_count, pause: None })
}

pub fn require_no_ignored_collision(repo_path: &str, target_oid: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let target = validated_oid(target_oid)?;
    let head = head_oid(&repo)?;
    let head = validated_oid(&head)?;
    match replay_collision(&repo, head, target, None)? {
        Some(path) => Err(collision(&path)),
        None => Ok(()),
    }
}

fn collision(path: &Path) -> Error {
    checkout_collision_error(COLLISION_STEP, format!("{COLLISION_DETAIL}: {}", path.display()))
}

fn replay_collision(
    repo: &Repository,
    head: Oid,
    upstream: Oid,
    newbase: Option<Oid>,
) -> Result<Option<PathBuf>, Error> {
    let failed = |error: git2::Error| rebase_error(error.to_string());
    let base = newbase.unwrap_or(upstream);
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.push(head).map_err(failed)?;
    walk.hide(upstream).map_err(failed)?;
    let mut targets = vec![base];
    let mut merges = false;
    for oid in walk {
        let oid = oid.map_err(failed)?;
        merges |= repo.find_commit(oid).map_err(failed)?.parent_count() > 1;
        targets.push(oid);
    }
    let in_history = base == head || repo.graph_descendant_of(head, base).map_err(failed)?;
    if newbase.is_none() && in_history && !merges {
        return Ok(None);
    }
    added_path_collision(repo, head, &targets)
}

pub(crate) fn added_path_collision(
    repo: &Repository,
    head: Oid,
    targets: &[Oid],
) -> Result<Option<PathBuf>, Error> {
    let failed = |error: git2::Error| rebase_error(error.to_string());
    let tree = |oid| repo.find_commit(oid).and_then(|commit| commit.tree()).map_err(failed);
    let workdir = repo.workdir().ok_or_else(|| rebase_error(COLLISION_DETAIL.to_owned()))?;
    let folded = match repo.config().map_err(failed)?.get_bool(IGNORE_CASE_CONFIG) {
        Ok(folded) => folded,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(failed(error)),
    };
    let key = |path: &[u8]| if folded { path.to_ascii_lowercase() } else { path.to_vec() };
    let index = repo.index().map_err(failed)?;
    let tracked: BTreeSet<Vec<u8>> = index.iter().map(|entry| key(&entry.path)).collect();
    let current = tree(head)?;
    let mut checked = BTreeSet::new();
    for target in targets {
        let diff =
            repo.diff_tree_to_tree(Some(&current), Some(&tree(*target)?), None).map_err(failed)?;
        for delta in diff.deltas().filter(|delta| delta.status() == Delta::Added) {
            let added = delta
                .new_file()
                .path()
                .ok_or_else(|| rebase_error(MISSING_CONFLICT_PATH.to_owned()))?;
            let submodule = delta.new_file().mode() == FileMode::Commit;
            if !checked.insert((added.to_path_buf(), submodule)) {
                continue;
            }
            if let Some(path) = occupant(workdir, added, submodule, &|path: &Path| {
                tracked.contains(&key(path.as_os_str().as_bytes()))
            })? {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

fn occupant(
    workdir: &Path,
    added: &Path,
    submodule: bool,
    tracked: &dyn Fn(&Path) -> bool,
) -> Result<Option<PathBuf>, Error> {
    let mut candidate = PathBuf::new();
    for component in added.components() {
        candidate.push(component);
        match std::fs::symlink_metadata(workdir.join(&candidate)) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Ok((!tracked(&candidate)).then_some(candidate)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(rebase_error(error.to_string())),
        }
    }
    if submodule {
        return Ok(None);
    }
    let mut folders = vec![candidate];
    while let Some(folder) = folders.pop() {
        let read = std::fs::read_dir(workdir.join(&folder))
            .map_err(|error| rebase_error(error.to_string()))?;
        for entry in read {
            let entry = entry.map_err(|error| rebase_error(error.to_string()))?;
            let held = folder.join(entry.file_name());
            let kind = entry.file_type().map_err(|error| rebase_error(error.to_string()))?;
            if kind.is_dir() {
                folders.push(held);
            } else if !tracked(&held) {
                return Ok(Some(held));
            }
        }
    }
    Ok(None)
}

fn preflight_untracked_collision(repo: &Repository, head: Oid, target: Oid) -> Result<(), Error> {
    let head_tree = repo
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(|error| rebase_error(error.to_string()))?;
    let staged = repo
        .diff_tree_to_index(Some(&head_tree), None, None)
        .map_err(|error| rebase_error(error.to_string()))?;
    let mut options = DiffOptions::new();
    options.update_index(false);
    let unstaged = repo
        .diff_index_to_workdir(None, Some(&mut options))
        .map_err(|error| rebase_error(error.to_string()))?;
    if staged.deltas().next().is_some() || unstaged.deltas().next().is_some() {
        return Ok(());
    }
    let tree = repo
        .find_object(target, None)
        .and_then(|object| object.peel_to_tree())
        .map_err(|error| rebase_error(error.to_string()))?;
    checkout_rebase_tree(repo, &tree, None, false, true)
}

fn staged_entries(repo: &Repository, head: Oid) -> Result<Option<StagedChanges>, Error> {
    let tree = repo
        .find_commit(head)
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    let diff = repo
        .diff_tree_to_index(Some(&tree), Some(&index), None)
        .map_err(|error| rebase_error(error.to_string()))?;
    if diff.deltas().next().is_none() {
        return Ok(None);
    }
    let tree = crate::commit::staged_tree(repo, |error| rebase_error(error.to_string()))?.id();
    Ok(Some(StagedChanges { head, tree }))
}

fn unmerged_index(repo: &Repository) -> Result<bool, Error> {
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    Ok(index.has_conflicts())
}

fn restore_staged_entries(repo: &Repository, staged: StagedChanges) -> Result<(), Error> {
    let old_tree = repo
        .find_commit(staged.head)
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let rebased_tree = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let staged_tree =
        repo.find_tree(staged.tree).map_err(|error| rebase_error(error.to_string()))?;
    let mut merged = repo
        .merge_trees(&old_tree, &rebased_tree, &staged_tree, None)
        .map_err(|error| rebase_error(error.to_string()))?;
    if merged.has_conflicts() {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::StagingNotRestored });
    }
    let merged_tree_oid =
        merged.write_tree_to(repo).map_err(|error| rebase_error(error.to_string()))?;
    let merged_tree =
        repo.find_tree(merged_tree_oid).map_err(|error| rebase_error(error.to_string()))?;
    let diff = repo
        .diff_tree_to_tree(Some(&rebased_tree), Some(&merged_tree), None)
        .map_err(|error| rebase_error(error.to_string()))?;
    let mut paths = Vec::new();
    for delta in diff.deltas() {
        for path in [delta.old_file().path(), delta.new_file().path()].into_iter().flatten() {
            if !paths.iter().any(|item: &PathBuf| item == path) {
                paths.push(path.to_path_buf());
            }
        }
    }
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    for path in paths {
        match merged.get_path(&path, 0) {
            Some(entry) => index.add(&entry).map_err(|error| rebase_error(error.to_string()))?,
            None if index.get_path(&path, 0).is_some() => {
                index.remove_path(&path).map_err(|error| rebase_error(error.to_string()))?
            }
            None => {}
        }
    }
    index.write().map_err(|error| rebase_error(error.to_string()))
}

pub fn continue_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    run_native_rebase_step(repo_path, CONTINUE_FLAG, environment, policy)
}

pub fn skip_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    run_native_rebase_step(repo_path, SKIP_FLAG, environment, policy)
}

fn run_native_rebase_step(
    repo_path: &str,
    flag: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run_with_policy(
        &repo,
        repo_path,
        &[flag],
        RebaseMode { autostash: false, origin: RebaseOrigin::recorded_in(&repo)?, alone: false },
        environment,
        policy,
    )?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
}

pub fn abort_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    let mode = RebaseMode { autostash: false, origin: RebaseOrigin::Direct, alone: false };
    run(&repo, repo_path, &[ABORT_FLAG], mode, environment)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
}

fn require_native_rebase(repo: &Repository) -> Result<(), Error> {
    if !native_rebase_state(repo) {
        return Err(Error::Validation { reason: NO_ACTIVE_REBASE.to_owned() });
    }
    Ok(())
}

pub(crate) fn native_rebase_state(repo: &Repository) -> bool {
    matches!(
        repo.state(),
        RepositoryState::Rebase
            | RepositoryState::RebaseInteractive
            | RepositoryState::RebaseMerge
            | RepositoryState::ApplyMailboxOrRebase
    )
}

fn run(
    repo: &Repository,
    repo_path: &str,
    arguments: &[&str],
    mode: RebaseMode,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let RebaseMode { autostash, origin, alone } = mode;
    let mut command = git_command(repo, environment)?;
    if let Some(action) = origin.reflog_action() {
        command.env(GIT_REFLOG_ACTION, action);
    }
    if alone {
        command.args([CONFIG_FLAG, KEEP_OTHER_REFS_CONFIG]);
    }
    command.arg(REBASE_COMMAND);
    if autostash {
        command.arg(AUTOSTASH_FLAG);
    }
    command.args(arguments).stdout(Stdio::null());
    let captured = capture_drained_output(&mut command, OPERATION, None, MAX_REBASE_STDERR_BYTES)?;
    let Output { status, stderr, .. } = captured.output;
    if status.success() {
        return Ok(());
    }
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    if index.has_conflicts() {
        let paths = conflicted_index_paths(&index, OPERATION).map_err(|error| match error {
            ConflictPathsError::Git { detail, .. } => rebase_error(detail),
            ConflictPathsError::NonUtf8(error) => rebase_error(error.to_string()),
        })?;
        if paths.is_empty() {
            return Err(rebase_error(MISSING_CONFLICT_PATH.to_string()));
        }
        let commit_oid = repo
            .revparse_single(REBASE_HEAD)
            .map_err(|error| rebase_error(error.to_string()))?
            .id()
            .to_string();
        return Err(Error::RebaseConflict {
            commit_oid,
            paths: paths.into_iter().collect(),
            sequencer_path: PathBuf::from(repo_path),
        });
    }
    let detail: String =
        String::from_utf8_lossy(&stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(rebase_error(if detail.is_empty() { EMPTY_DIAGNOSTIC.to_string() } else { detail }))
}

fn run_with_policy(
    repo: &Repository,
    repo_path: &str,
    arguments: &[&str],
    mode: RebaseMode,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<(), Error> {
    let continuation = [CONTINUE_FLAG];
    let mut continuing = false;
    loop {
        let requested = if continuing { &continuation[..] } else { arguments };
        let mode = RebaseMode { autostash: mode.autostash && !continuing, ..mode };
        match run(repo, repo_path, requested, mode, environment) {
            Err(Error::RebaseConflict { commit_oid, sequencer_path, .. })
                if policy.is_enabled() =>
            {
                let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
                structural_replay::resolve_merge_conflicts(repo, &mut index)?;
                if index.has_conflicts() {
                    return Err(Error::RebaseConflict {
                        commit_oid,
                        sequencer_path,
                        paths: conflicted_index_paths(&index, OPERATION)
                            .map_err(|error| match error {
                                ConflictPathsError::Git { detail, .. } => rebase_error(detail),
                                ConflictPathsError::NonUtf8(error) => {
                                    rebase_error(error.to_string())
                                }
                            })?
                            .into_iter()
                            .collect(),
                    });
                }
                continuing = true;
            }
            result => return result,
        }
    }
}

fn git_command(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Command, Error> {
    let mut command = worktree_git_command();
    command
        .arg(DIRECTORY_FLAG)
        .arg(repo.workdir().ok_or_else(|| rebase_error("rebase requires a worktree".to_owned()))?);
    select_repository_location(&mut command, repo, environment)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    command.stdin(Stdio::null());
    Ok(command)
}

fn head_oid(repo: &Repository) -> Result<String, Error> {
    Ok(repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id()
        .to_string())
}

fn rebase_error(detail: String) -> Error {
    Error::Rebase { step: OPERATION.to_owned(), detail, cause: RebaseCause::Other }
}
