use git2::{Commit, Oid, Repository, RepositoryState, Status, StatusOptions};
use shared_errors::{CommitCause, Error};
use shared_types::{
    CommitOutcome, ConsequenceBlocker, DestructiveOperation, OperationConsequence, RevertRequest,
};

use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, commit_index,
};
use crate::diff::tree_diff;
use crate::git_environment::GitEnvironmentPolicy;
use crate::open_change::OpenChange;
use crate::operation_state::WorktreeRef;
use crate::programs::hooks::HookName;
use crate::repository::{git_err, open_repository};
use crate::reset::{bounded_diff_paths, resolve_commit};
use crate::sequence_state::{
    PendingSequence, pending_sequence, repository_operation_in_progress, sequence_head_moved,
};
use crate::sequencer::{StepAction, StepOptions, StepResult, run_step};
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, apply_merge, merge_trees};

const REVERT: &str = "revert_commit";
const REVERT_CONSEQUENCE: &str = "revert_commit_consequence";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const UNBORN_HEAD: &str = "revert requires a committed HEAD";
const DIRTY_WORKTREE: &str = "revert requires a clean index and working tree";
const PARENT_COUNT_OVERFLOW: &str = "commit parent count exceeds the mainline index range";
const MISSING_IDENTITY: &str = "revert requires a configured author and committer identity";
const NO_ACTIVE_REVERT: &str = "no paused revert is recoverable in this repository";
const NO_COMMIT_CONTINUE_UNSUPPORTED: &str = "revert --no-commit cannot continue past a conflict";
const FIRST_MAINLINE_INDEX: u32 = 1;
const NON_MERGE_MAINLINE: u32 = 0;
const REFLOG_TAG: &str = "revert";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const NOT_REWINDING_NOTE: &str = "Not rewinding, check your HEAD!";

fn no_checkpoint() -> Result<(), Error> {
    Ok(())
}

pub fn revert_commit(
    repo_path: &str,
    request: &RevertRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(REVERT)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_clean_operation(&repo, &request.commit_oid)?;
    let target = resolve_commit(&repo, &request.commit_oid, REVERT)?;
    if request.mainline_parent_index.is_none()
        && target.parent_count() > crate::rebase::MERGE_PARENT_THRESHOLD
    {
        return Err(Error::RevertMainlineRequired { commit_oid: target.id().to_string() });
    }
    let requested_mainline = match request.mainline_parent_index {
        Some(value) => value,
        None => FIRST_MAINLINE_INDEX,
    };
    let mainline = validated_mainline(&target, &request.commit_oid, requested_mainline)?;
    head_commit(&repo, &request.commit_oid)?;
    require_clean_worktree(&repo, &request.commit_oid)?;
    require_identity(&repo, &request.commit_oid, environment)?;
    let parent = mainline_parent(&target, mainline)?;
    prepare_revert_checkout(&repo, environment, &target, &parent)?;
    let options = StepOptions {
        action: StepAction::Revert { mainline },
        commit: true,
        drop_empty: false,
        allow_empty: false,
        allow_fast_forward: false,
        record_origin: false,
        signoff: false,
        reflog: REFLOG_TAG,
        merge_options: crate::merge_options::MergeOptions::default(),
    };
    let step = match run_step(&repo, environment, target.id(), options, &no_checkpoint) {
        Ok(step) => step,
        Err(Error::Commit { detail, cause: CommitCause::HookRejected }) => {
            return Err(Error::RevertRefused { commit_oid: request.commit_oid.clone(), detail });
        }
        Err(error) => return Err(error),
    };
    let result = match step {
        StepResult::Committed(_) | StepResult::Skipped => Ok(head_outcome(&repo)?),
        StepResult::Conflict { paths, .. } => Err(Error::RevertConflict {
            commit_oid: request.commit_oid.clone(),
            paths: paths
                .into_iter()
                .map(|path| String::from_utf8_lossy(&path).into_owned())
                .collect(),
        }),
        StepResult::Empty { .. } => Err(Error::RevertRefused {
            commit_oid: request.commit_oid.clone(),
            detail: "the previous revert is now empty".to_owned(),
        }),
    };
    change.complete();
    result
}

pub fn revert_no_commit(
    repo_path: &str,
    request: &RevertRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(REVERT)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_clean_operation(&repo, &request.commit_oid)?;
    let target = resolve_commit(&repo, &request.commit_oid, REVERT)?;
    if request.mainline_parent_index.is_none()
        && target.parent_count() > crate::rebase::MERGE_PARENT_THRESHOLD
    {
        return Err(Error::RevertMainlineRequired { commit_oid: target.id().to_string() });
    }
    let requested_mainline = match request.mainline_parent_index {
        Some(value) => value,
        None => FIRST_MAINLINE_INDEX,
    };
    let mainline = validated_mainline(&target, &request.commit_oid, requested_mainline)?;
    head_commit(&repo, &request.commit_oid)?;
    let parent = mainline_parent(&target, mainline)?;
    prepare_revert_checkout(&repo, environment, &target, &parent)?;
    let mut index = repo.index().map_err(|error| git_err(REVERT, error))?;
    let ours_tree_oid = index.write_tree_to(&repo).map_err(|error| git_err(REVERT, error))?;
    let request_tree = MergeRequest {
        base: MergeBase::Tree {
            tree: target.tree_id(),
            label: crate::sequencer::short_oid(target.id()),
        },
        ours: MergeSide { tree: ours_tree_oid, label: "HEAD".to_owned() },
        theirs: MergeSide {
            tree: parent.tree_id(),
            label: crate::sequencer::short_oid(parent.id()),
        },
        options: crate::merge_options::MergeOptions::default(),
    };
    let merged = merge_trees(&repo, environment, &request_tree, &no_checkpoint)?;
    let head = head_commit(&repo, &request.commit_oid)?.id();
    apply_merge(&repo, environment, head, &merged, crate::tree_switch::IgnoredFiles::Overwrite)?;
    crate::operation_state::write_worktree_ref(
        &repo,
        environment,
        WorktreeRef::RevertHead,
        target.id(),
    )?;
    let mut message = revert_message_bytes(&target, mainline)?;
    if !merged.conflicts.is_empty() {
        let paths: Vec<Vec<u8>> =
            merged.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
        let comment_config = repo.config().map_err(|error| git_err(REVERT, error))?;
        let comment = crate::commit_writer::comment_string(&comment_config, &message)?;
        message.extend(crate::commit_message::conflict_comment(&paths, &comment));
        write_state_file(&repo, MERGE_MSG_FILE, &message)?;
        change.complete();
        return Err(Error::RevertConflict {
            commit_oid: request.commit_oid.clone(),
            paths: paths
                .into_iter()
                .map(|path| String::from_utf8_lossy(&path).into_owned())
                .collect(),
        });
    }
    write_state_file(&repo, MERGE_MSG_FILE, &message)?;
    let outcome = head_outcome(&repo)?;
    change.complete();
    Ok(outcome)
}

fn head_outcome(repo: &Repository) -> Result<CommitOutcome, Error> {
    let head = repo.head().and_then(|head| head.peel_to_commit());
    let oid = head.map_err(|err| git_err(REVERT, err))?.id();
    Ok(CommitOutcome { commit_oid: oid.to_string(), stdout: None, stderr: None })
}

fn checkout_tree<'repo>(
    repo: &'repo Repository,
    commit: &Commit<'repo>,
) -> Result<git2::Tree<'repo>, Error> {
    match commit.tree() {
        Ok(tree) => Ok(tree),
        Err(error) => Err(crate::promisor::object_lookup_error(repo, commit.id(), REVERT, error)?),
    }
}

fn prepare_revert_checkout(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    target: &Commit<'_>,
    parent: &Commit<'_>,
) -> Result<(), Error> {
    crate::promisor::prepare_checkout(repo, environment, &checkout_tree(repo, target)?)?;
    crate::promisor::prepare_checkout(repo, environment, &checkout_tree(repo, parent)?)?;
    Ok(())
}

pub fn revert_commit_aborting_conflicts(
    repo_path: &str,
    request: &RevertRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    match revert_commit(repo_path, request, environment) {
        Err(conflict @ Error::RevertConflict { .. }) => {
            abort_revert(repo_path, environment)?;
            Err(conflict)
        }
        result => result,
    }
}

pub fn continue_revert(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(REVERT)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_revert(&repo)?;
    require_no_conflicts(&repo)?;
    // Sibling of cherry_pick.rs continue_with_resolution_commit: -n never
    // commits, so continuing past a conflict needs the index, not HEAD, as
    // the base; real git refuses the same way (NGG-4248).
    if crate::sequencer::read_sequencer_options(&repo)?.no_commit {
        return Err(Error::Validation { reason: NO_COMMIT_CONTINUE_UNSUPPORTED.to_owned() });
    }
    let message = read_merge_message(&repo)?;
    let head = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(REVERT, error))?;
    let draft = CommitRequestDraft {
        kind: CommitKind::RevertContinue,
        parents: vec![head],
        author: None,
        committer_date: None,
        message,
        // revert --continue has no -m escape hatch either; see cherry_pick.rs
        // continue_with_resolution_commit and NGG-4248.
        clean_up: CleanUp::Strip,
        // --continue runs pre-commit and commit-msg, source "merge" (the
        // MERGE_MSG file): verified against real git 2.54.0 in
        // exp-join15/pick/continue-hooks (NGG-4248 review D6).
        hooks: HookPolicy {
            pre: Some(HookName::PreCommit),
            prepare: Some(PrepareSource::Merge),
            commit_msg: true,
            post_commit: true,
        },
        allow_empty: false,
        reflog: Vec::new(),
    };
    let remaining = crate::cherry_pick::pending_remaining(&repo)?;
    let written = commit_index(&repo, environment, draft)?;
    let mut outcome = continue_revert_sequence(&repo, environment, remaining)?;
    if !written.stderr.is_empty() {
        outcome.stderr = Some(String::from_utf8_lossy(&written.stderr).into_owned());
    }
    change.complete();
    Ok(outcome)
}

fn continue_revert_sequence(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    remaining: Vec<Oid>,
) -> Result<CommitOutcome, Error> {
    // sequencer/opts is read once per call: it is fixed for the whole
    // sequence, whichever engine started it (NGG-4248 review D5).
    let sequencer_options = crate::sequencer::read_sequencer_options(repo)?;
    let mainline = match sequencer_options.mainline {
        Some(mainline) => mainline,
        None => NON_MERGE_MAINLINE,
    };
    for oid in remaining {
        let options = StepOptions {
            action: StepAction::Revert { mainline },
            commit: !sequencer_options.no_commit,
            drop_empty: sequencer_options.drop_redundant_commits,
            allow_empty: sequencer_options.allow_empty,
            allow_fast_forward: sequencer_options.allow_ff,
            record_origin: false,
            signoff: sequencer_options.signoff,
            reflog: REFLOG_TAG,
            merge_options: sequencer_options.merge_options.clone(),
        };
        match run_step(repo, environment, oid, options, &no_checkpoint)? {
            StepResult::Committed(_) | StepResult::Skipped => {}
            StepResult::Conflict { paths, .. } => {
                return Err(Error::RevertConflict {
                    commit_oid: oid.to_string(),
                    paths: paths
                        .into_iter()
                        .map(|path| String::from_utf8_lossy(&path).into_owned())
                        .collect(),
                });
            }
            StepResult::Empty { .. } => {
                return Err(Error::RevertRefused {
                    commit_oid: oid.to_string(),
                    detail: "the previous revert is now empty".to_owned(),
                });
            }
        }
    }
    // git removes sequencer/ once the last queued step lands; a git-started
    // sequence we finish must leave the same clean state (NGG-4248 join16).
    crate::operation_state::SequencerFiles::remove(repo)?;
    head_outcome(repo)
}

pub fn abort_revert(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(REVERT)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_revert(&repo)?;
    // Safe to rewind only when HEAD still matches the sequencer's recorded
    // abort-safety; otherwise git prints "Not rewinding, check your HEAD!"
    // and only cleans the state, never resetting (NGG-4248 review D2/D7).
    if sequence_head_moved(&repo)? {
        crate::operation_state::remove_branch_state(&repo, environment)?;
        crate::operation_state::SequencerFiles::remove(&repo)?;
        let outcome =
            CommitOutcome { stderr: Some(NOT_REWINDING_NOTE.to_owned()), ..head_outcome(&repo)? };
        change.complete();
        return Ok(outcome);
    }
    let restore_to = match crate::sequencer::sequence_start(&repo)? {
        Some(oid) => oid,
        None => repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| git_err(REVERT, error))?,
    };
    // git writes ORIG_HEAD and a "reset: moving to <oid>" reflog entry even
    // when HEAD does not move (exp-join16/seq/t1, t2; NGG-4248).
    crate::tree_switch::reset_to(
        &repo,
        environment,
        crate::tree_switch::ResetKind::Merge,
        restore_to,
        &restore_to.to_string(),
        None,
    )?;
    crate::operation_state::remove_branch_state(&repo, environment)?;
    crate::operation_state::SequencerFiles::remove(&repo)?;
    let outcome = CommitOutcome { stderr: None, ..head_outcome(&repo)? };
    change.complete();
    Ok(outcome)
}

fn require_identity(
    repo: &Repository,
    commit_oid: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    for author in [true, false] {
        crate::caller_config::signature(repo, environment, author)
            .map_err(|_| refused(commit_oid, MISSING_IDENTITY))?;
    }
    Ok(())
}

pub(crate) fn is_revert(repo: &Repository) -> Result<bool, Error> {
    Ok(matches!(repo.state(), RepositoryState::Revert | RepositoryState::RevertSequence)
        || pending_sequence(repo)? == Some(PendingSequence::Revert))
}

fn require_revert(repo: &Repository) -> Result<(), Error> {
    if !is_revert(repo)? {
        return Err(Error::Validation { reason: NO_ACTIVE_REVERT.to_string() });
    }
    Ok(())
}

fn require_no_conflicts(repo: &Repository) -> Result<(), Error> {
    let mut index = repo.index().map_err(|error| git_err(REVERT, error))?;
    index.read(true).map_err(|error| git_err(REVERT, error))?;
    if index.has_conflicts() {
        let paths = crate::sequence_state::recovery_conflict_paths(REVERT, &index)?;
        return Err(Error::Git {
            operation: REVERT,
            detail: crate::sequence_state::recovery_paths_detail(
                "unresolved conflicts remain".to_owned(),
                &paths,
            ),
        });
    }
    Ok(())
}

fn read_merge_message(repo: &Repository) -> Result<Vec<u8>, Error> {
    std::fs::read(repo.path().join(MERGE_MSG_FILE)).map_err(|error| Error::Repo {
        operation: REVERT,
        path: None,
        detail: error.to_string(),
    })
}

fn write_state_file(repo: &Repository, file: &str, bytes: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(file);
    crate::atomic_write::publish(&path, bytes, false).map_err(|error| Error::Repo {
        operation: REVERT,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn revert_message_bytes(target: &Commit<'_>, mainline: u32) -> Result<Vec<u8>, Error> {
    let parent = if target.parent_count() > crate::rebase::MERGE_PARENT_THRESHOLD {
        Some(mainline_parent(target, mainline)?)
    } else {
        None
    };
    crate::sequencer::revert_message(target, parent.as_ref())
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
    let diff = tree_diff(&repo, Some(&target.id().to_string()), &parent.id().to_string(), true)?;
    let (changed_paths, truncated) = bounded_diff_paths(&diff)?;
    let blockers = if has_uncommitted_changes(&repo)? {
        vec![ConsequenceBlocker::DirtyWorktree]
    } else {
        Vec::new()
    };
    Ok(OperationConsequence {
        remote_rewrite: None,
        operation: DestructiveOperation::RevertCommit {
            commit_oid: target.id().to_string(),
            mainline_parent_index,
        },
        discarded_commits: Vec::new(),
        deleted_refs: Vec::new(),
        discarded_paths: Vec::new(),
        changed_paths,
        removed_worktree_paths: Vec::new(),
        truncated,
        blockers,
        loss: None,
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
    if target.parent_count() > crate::rebase::MERGE_PARENT_THRESHOLD {
        return Ok(mainline_parent_index);
    }
    Ok(NON_MERGE_MAINLINE)
}

fn mainline_parent<'repo>(
    target: &Commit<'repo>,
    mainline_parent_index: u32,
) -> Result<Commit<'repo>, Error> {
    let index = if mainline_parent_index == NON_MERGE_MAINLINE {
        0
    } else {
        mainline_parent_index - FIRST_MAINLINE_INDEX
    };
    let position = usize::try_from(index)
        .map_err(|_| refused(&target.id().to_string(), PARENT_COUNT_OVERFLOW))?;
    target.parent(position).map_err(|err| git_err(REVERT_CONSEQUENCE, err))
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

fn require_clean_operation(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    if repository_operation_in_progress(repo)? {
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
    options
        .include_untracked(false)
        .include_ignored(false)
        .exclude_submodules(true)
        .update_index(false);
    crate::tree_switch::index_of_present_files(repo)?;
    let statuses = repo.statuses(Some(&mut options)).map_err(|err| git_err(REVERT, err))?;
    Ok(statuses.iter().any(|entry| entry.status() != Status::CURRENT))
}

fn refused(commit_oid: &str, detail: &str) -> Error {
    Error::RevertRefused { commit_oid: commit_oid.to_string(), detail: detail.to_string() }
}
