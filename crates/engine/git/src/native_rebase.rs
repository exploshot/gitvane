use std::{
    collections::BTreeSet,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use git2::{Delta, ErrorCode, FileMode, Oid, Repository, RepositoryState};
use shared_errors::{CommitCause, Error, RebaseCause, RebasedLeft, render_conflict_location};
use shared_types::{
    CommitOutcome, DiscardOperation, RebaseExecution, RebaseRecoveryEntry, RebaseStepMessage,
};

use crate::sequence_state::{AbortChoice, abort_keeping, changed_by_hand};
use crate::{
    StructuralPolicy, caller_config,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    git_environment::GitEnvironmentPolicy,
    open_change::OpenChange,
    rebase::{checkout_collision_error, ensure_no_active_rebase_in, list_rebase_recoveries},
    repository::{git_err, open_repository},
    sequence_state::repository_operation_in_progress,
    sequencer::rebase as native_sequencer,
    structural_replay,
    tree_merge::{MergeBase, MergeRequest, MergeSide, merge_trees},
    tree_switch,
    validation::validated_oid,
};

pub const REBASE_MESSAGE_REQUIRED: &str =
    "this step writes a new commit message: write the message, then continue";
const OPERATION: &str = "native_rebase";
const ONTO_FLAG: &str = "--onto";
const NOT_KEPT: &str = "the changes were not kept";
const MERGE_ORIG_HEAD: &str = "rebase-merge/orig-head";
const APPLY_ORIG_HEAD: &str = "rebase-apply/orig-head";
const IGNORE_CASE_CONFIG: &str = "core.ignorecase";
const COLLISION_STEP: &str = "checkout";
const COLLISION_DETAIL: &str = "a file that is not tracked would be overwritten";
const CONTINUE_FLAG: &str = "--continue";
const SKIP_FLAG: &str = "--skip";
const ABORT_FLAG: &str = "--abort";
const MISSING_CONFLICT_PATH: &str = "rebase conflict did not identify a path";
const SOURCE_CHANGED: &str = "the source branch or tip changed before rebase";
const NO_ACTIVE_REBASE: &str = "no paused rebase is recoverable in this repository";
const OPERATION_IN_PROGRESS: &str = "complete the current Git operation before starting a rebase";
const APPLIED_COUNT_OVERFLOW: &str = "applied rebase commit count exceeds the supported range";
const NO_STEPS_APPLIED: u32 = 0;
const PULL_REBASE_REFLOG_ACTION: &str = "pull --rebase";
const HEAD_REFERENCE: &str = "HEAD";
const REBASE_START_REFLOG_MARKER: &str = " (start)";
const REBASE_REFLOG_ACTION_SEPARATOR: &str = ": ";

#[derive(Clone, Copy)]
pub(crate) enum RebaseOrigin {
    Direct,
    Pull,
}

impl RebaseOrigin {
    fn reflog_action(self) -> &'static str {
        match self {
            Self::Direct => "rebase",
            Self::Pull => PULL_REBASE_REFLOG_ACTION,
        }
    }

    fn recorded_in(repo: &Repository) -> Result<Self, Error> {
        let reflog = repo.reflog(HEAD_REFERENCE).map_err(|error| git_err(OPERATION, error))?;
        let start_action = reflog
            .iter()
            .find_map(|entry| match entry.message() {
                Ok(message) => {
                    message.and_then(start_entry_action).map(|action| Ok(action.to_owned()))
                }
                Err(error) => Some(Err(git_err(OPERATION, error))),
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
    let mut repo = caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    if native_rebase_state(&repo) {
        return Err(Error::RebaseInProgress);
    }
    if repository_operation_in_progress(&repo)? {
        return Err(Error::Validation { reason: OPERATION_IN_PROGRESS.to_owned() });
    }
    let actual_head = repo
        .head()
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))?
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
    if let Some(path) = replay_collision(&repo, expected_head, upstream, newbase)? {
        return Err(collision(&path));
    }
    let arguments = match &newbase_text {
        Some(newbase) => vec![ONTO_FLAG, newbase.as_str(), upstream_oid],
        None => vec![upstream_oid],
    };
    match run_with_policy(&mut repo, &arguments, mode, environment, policy) {
        Err(error) if native_rebase_state(&repo) && !commit_not_written(&error) => {
            return Err(translated_step_error(error));
        }
        Err(error) => {
            if native_rebase_state(&repo) {
                abort_native_rebase(repo_path, environment)?;
            }
            if let Some(staged) = staged
                && !unmerged_index(&repo)?
            {
                restore_staged_entries(&repo, staged, environment)?;
            }
            return Err(translated_step_error(error));
        }
        Ok(()) => {}
    }
    if autostash && unmerged_index(&repo)? {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::ConflictsKeptInStash });
    }
    if let Some(staged) = staged {
        restore_staged_entries(&repo, staged, environment)?;
    }
    let after = repo
        .head()
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))?
        .id();
    let replayed_nothing = after == actual_head
        || (newbase.is_none()
            && repo
                .graph_descendant_of(actual_head, upstream)
                .map_err(|error| git_err(OPERATION, error))?);
    let applied_step_count = if replayed_nothing {
        NO_STEPS_APPLIED
    } else {
        let replay_base = match newbase {
            Some(oid) => oid,
            None => upstream,
        };
        let (applied, _) = repo
            .graph_ahead_behind(after, replay_base)
            .map_err(|error| git_err(OPERATION, error))?;
        u32::try_from(applied).map_err(|_| rebase_error(APPLIED_COUNT_OVERFLOW.to_owned()))?
    };
    Ok(RebaseExecution {
        sequencer_head_oid: head_oid(&repo)?,
        applied_step_count,
        conflicted_commit_count: 0,
        pause: None,
    })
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
    let failed = |error: git2::Error| git_err(OPERATION, error);
    let base = match newbase {
        Some(base) => base,
        None => upstream,
    };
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
    Ok(added_path_collisions(repo, head, targets)?.into_iter().next())
}

// Every directory the target turns into a file is its own collision root;
// checking only the first leaves a half-changed worktree.
pub(crate) fn added_path_collisions(
    repo: &Repository,
    head: Oid,
    targets: &[Oid],
) -> Result<Vec<PathBuf>, Error> {
    let failed = |error: git2::Error| git_err(OPERATION, error);
    let tree = |oid| match repo.find_object(oid, None).and_then(|object| object.peel_to_tree()) {
        Ok(tree) => Ok(tree),
        Err(error) => Err(crate::promisor::object_lookup_error(repo, oid, OPERATION, error)?),
    };
    let workdir = repo.workdir().ok_or_else(|| rebase_error(COLLISION_DETAIL.to_owned()))?;
    let tracked = TrackedPaths::read(repo)?;
    let current = tree(head)?;
    let mut checked = BTreeSet::new();
    let mut collisions = Vec::new();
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
            if let Some(path) =
                occupant(workdir, added, submodule, &|path: &Path| Ok(tracked.contains(path)))?
            {
                collisions.push(path);
            }
        }
    }
    Ok(collisions)
}

struct TrackedPaths {
    folded: bool,
    paths: BTreeSet<Vec<u8>>,
}

impl TrackedPaths {
    fn read(repo: &Repository) -> Result<Self, Error> {
        let failed = |error: git2::Error| git_err(OPERATION, error);
        let folded = match repo.config().map_err(failed)?.get_bool(IGNORE_CASE_CONFIG) {
            Ok(folded) => folded,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(failed(error)),
        };
        let mut tracked = Self { folded, paths: BTreeSet::new() };
        for entry in repo.index().map_err(failed)?.iter() {
            tracked.paths.insert(tracked.key(&entry.path));
        }
        Ok(tracked)
    }

    fn key(&self, path: &[u8]) -> Vec<u8> {
        if self.folded { path.to_ascii_lowercase() } else { path.to_vec() }
    }

    fn contains(&self, path: &Path) -> bool {
        self.paths.contains(&self.key(path.as_os_str().as_bytes()))
    }
}

pub(crate) fn refuse_untracked_in_the_way(repo: &Repository, target: Oid) -> Result<(), Error> {
    let failed = |error: git2::Error| git_err(OPERATION, error);
    let workdir = repo.workdir().ok_or_else(|| rebase_error(COLLISION_DETAIL.to_owned()))?;
    let tree = match repo.find_object(target, None).and_then(|object| object.peel_to_tree()) {
        Ok(tree) => tree,
        Err(error) => {
            return Err(crate::promisor::object_lookup_error(repo, target, OPERATION, error)?);
        }
    };
    repo.index().and_then(|mut index| index.read(false)).map_err(failed)?;
    let tracked = TrackedPaths::read(repo)?;
    let diff = repo.diff_tree_to_index(Some(&tree), None, None).map_err(failed)?;
    for delta in diff.deltas() {
        let Some(path) = delta.old_file().path().filter(|path| !tracked.contains(path)) else {
            continue;
        };
        let submodule = delta.old_file().mode() == FileMode::Commit;
        let blocking = occupant(workdir, path, submodule, &|held: &Path| {
            Ok(tracked.contains(held) || repo.status_should_ignore(held).map_err(failed)?)
        })?;
        if let Some(path) = blocking {
            return Err(collision(&path));
        }
    }
    Ok(())
}

fn occupant(
    workdir: &Path,
    added: &Path,
    submodule: bool,
    tracked: &dyn Fn(&Path) -> Result<bool, Error>,
) -> Result<Option<PathBuf>, Error> {
    let mut candidate = PathBuf::new();
    for component in added.components() {
        candidate.push(component);
        match std::fs::symlink_metadata(workdir.join(&candidate)) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Ok((!tracked(&candidate)?).then_some(candidate)),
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
            } else if !tracked(&held)? {
                return Ok(Some(held));
            }
        }
    }
    Ok(None)
}

fn staged_entries(repo: &Repository, head: Oid) -> Result<Option<StagedChanges>, Error> {
    let tree = repo
        .find_commit(head)
        .map_err(|error| git_err(OPERATION, error))?
        .tree()
        .map_err(|error| git_err(OPERATION, error))?;
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_index(Some(&tree), Some(&index), None)
        .map_err(|error| git_err(OPERATION, error))?;
    if diff.deltas().next().is_none() {
        return Ok(None);
    }
    let change = OpenChange::begin(OPERATION)?;
    let tree = crate::commit::staged_tree(repo, |error| git_err(OPERATION, error))?.id();
    change.complete();
    Ok(Some(StagedChanges { head, tree }))
}

fn unmerged_index(repo: &Repository) -> Result<bool, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    Ok(index.has_conflicts())
}

fn restore_staged_entries(
    repo: &Repository,
    staged: StagedChanges,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let old_tree = repo
        .find_commit(staged.head)
        .map_err(|error| git_err(OPERATION, error))?
        .tree()
        .map_err(|error| git_err(OPERATION, error))?;
    let rebased_tree = repo
        .head()
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))?
        .tree()
        .map_err(|error| git_err(OPERATION, error))?;
    let staged_tree = repo.find_tree(staged.tree).map_err(|error| git_err(OPERATION, error))?;
    let change = OpenChange::begin(OPERATION)?;
    let merged = merge_trees(
        repo,
        environment,
        &MergeRequest {
            base: MergeBase::Tree { tree: old_tree.id(), label: "Stash base".into() },
            ours: MergeSide { tree: rebased_tree.id(), label: "Updated upstream".into() },
            theirs: MergeSide { tree: staged_tree.id(), label: "Stashed changes".into() },
            options: crate::merge_options::MergeOptions::default(),
        },
        &|| Ok(()),
    )?;
    if !merged.conflicts.is_empty() {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::StagingNotRestored });
    }
    tree_switch::reset_index_to(repo, environment, merged.tree)?;
    change.complete();
    Ok(())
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

pub fn waiting_rebase_step(repo_path: &str) -> Result<Option<RebaseStepMessage>, Error> {
    let repo = crate::repository::open_repository(repo_path)?;
    if crate::own_head::is_borrowed(&repo) {
        return Ok(None);
    }
    native_sequencer::waiting_step(&repo)
}

pub fn continue_native_rebase_with_message(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
    message: Option<&RebaseStepMessage>,
) -> Result<CommitOutcome, Error> {
    let repo = caller_config::open(repo_path, environment)?;
    require_native_rebase(&repo)?;
    native_sequencer::release_message(&repo)?;
    if let Some(message) = message {
        native_sequencer::hold_message(&repo, message)?;
    }
    let outcome = continue_native_rebase(repo_path, environment, policy);
    native_sequencer::release_message(&repo)?;
    outcome
}

fn run_native_rebase_step(
    repo_path: &str,
    flag: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    let mut repo = caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_native_rebase(&repo)?;
    let origin = RebaseOrigin::recorded_in(&repo)?;
    run_with_policy(
        &mut repo,
        &[flag],
        RebaseMode { autostash: false, origin, alone: false },
        environment,
        policy,
    )?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
}

pub fn abort_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let mut repo = caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_native_rebase(&repo)?;
    let mode = RebaseMode { autostash: false, origin: RebaseOrigin::Direct, alone: false };
    run(&mut repo, &[ABORT_FLAG], mode, environment)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
}

pub fn abort_native_rebase_keeping(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    choice: &AbortChoice,
) -> Result<CommitOutcome, Error> {
    let mut repo = caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_native_rebase(&repo)?;
    let changed = changed_by_hand(&mut repo, environment, true)?;
    let start = crate::sequence_state::sequence_file_start(&repo, MERGE_ORIG_HEAD)?;
    let start = match start {
        Some(start) => Some(start),
        None => crate::sequence_state::sequence_file_start(&repo, APPLY_ORIG_HEAD)?,
    };
    let failed = |error| git_err(OPERATION, error);
    let target = match start {
        Some(start) => {
            let start = validated_oid(start.trim())?;
            repo.find_commit(start).and_then(|commit| commit.tree()).map_err(failed)?
        }
        None => repo.head().and_then(|head| head.peel_to_tree()).map_err(failed)?,
    };
    let (mut outcome, discard) = abort_keeping(
        &repo,
        environment,
        choice,
        DiscardOperation::Rebase,
        &changed,
        &target,
        || abort_native_rebase(repo_path, environment),
    )?;
    let lost = match discard.not_saved {
        Some(_) => changed.iter().map(|path| String::from_utf8_lossy(path).into_owned()).collect(),
        None => discard.unsaved_paths,
    };
    if !lost.is_empty() {
        outcome.stderr = Some(format!("{NOT_KEPT}{}", render_conflict_location(&lost)));
    }
    Ok(outcome)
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
    repo: &mut Repository,
    arguments: &[&str],
    mode: RebaseMode,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let action = mode.origin.reflog_action();
    match arguments {
        [CONTINUE_FLAG] => native_sequencer::resume(repo, environment, false, action),
        [SKIP_FLAG] => native_sequencer::resume(repo, environment, true, action),
        [ABORT_FLAG] => native_sequencer::abort(repo, environment, action),
        [upstream] => {
            let upstream = validated_oid(upstream)?;
            native_sequencer::start(
                repo,
                environment,
                native_sequencer::Start {
                    upstream,
                    onto: upstream,
                    autostash: mode.autostash,
                    alone: mode.alone,
                    action,
                },
            )
        }
        [ONTO_FLAG, onto, upstream] => native_sequencer::start(
            repo,
            environment,
            native_sequencer::Start {
                upstream: validated_oid(upstream)?,
                onto: validated_oid(onto)?,
                autostash: mode.autostash,
                alone: mode.alone,
                action,
            },
        ),
        _ => Err(rebase_error("invalid rebase invocation".to_owned())),
    }
}

fn run_with_policy(
    repo: &mut Repository,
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
        match run(repo, requested, mode, environment) {
            Err(Error::RebaseConflict { commit_oid, sequencer_path, .. })
                if policy.is_enabled() =>
            {
                let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
                let change = OpenChange::begin(OPERATION)?;
                let resolved: Vec<Vec<u8>> =
                    structural_replay::resolve_untouched_merge_conflicts(repo, &mut index)?
                        .into_iter()
                        .map(String::into_bytes)
                        .collect();
                crate::sequence_state::record_automatic_resolutions(repo, environment, &resolved);
                change.complete();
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

fn head_oid(repo: &Repository) -> Result<String, Error> {
    Ok(repo
        .head()
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))?
        .id()
        .to_string())
}

fn rebase_error(detail: String) -> Error {
    Error::Rebase { step: OPERATION.to_owned(), detail, cause: RebaseCause::Other }
}

fn commit_not_written(error: &Error) -> bool {
    matches!(error, Error::Commit { cause: CommitCause::Other, .. })
}

fn translated_step_error(error: Error) -> Error {
    match error {
        Error::Commit { .. } | Error::ProgramMissing { .. } | Error::SigningFailed { .. } => {
            rebase_error(error.to_string())
        }
        error => error,
    }
}
