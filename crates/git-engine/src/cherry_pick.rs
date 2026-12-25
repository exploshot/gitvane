use git2::{Oid, Repository, RepositoryState, Status, StatusOptions};
use shared_errors::Error;
use shared_types::{CherryPickOutcome, CommitOutcome};

use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, RawIdentity, commit_index,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::open_change::OpenChange;
use crate::operation_state::SequencerFiles;
use crate::programs::hooks::HookName;
use crate::repository::{git_err, open_repository};
use crate::sequence_state::{
    PendingSequence, pending_sequence, refuse_open_sequence, repository_operation_in_progress,
    sequence_head_moved,
};
use crate::sequencer::{StepAction, StepOptions, StepResult, pick_todo_line, run_step};

pub const OPERATION: &str = "cherry_pick";
const EMPTY_REVISIONS: &str = "cherry-pick requires at least one revision";
const INVALID_REVISION: &str = "cherry-pick revision is invalid";
const MERGE_UNSUPPORTED: &str = "cherry-pick requires a non-merge commit";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const UNBORN_HEAD: &str = "cherry-pick requires a committed HEAD";
const DIRTY_WORKTREE: &str = "cherry-pick requires a clean index and working tree";
const MISSING_IDENTITY: &str = "cherry-pick requires a configured committer identity";
const NO_ACTIVE_CHERRY_PICK: &str = "no paused cherry-pick is recoverable in this repository";
const NO_OPEN_SEQUENCE: &str = "no cherry-pick or revert sequence is waiting in this repository";
const EMPTY_RESULT: &str = "the previous cherry-pick is now empty";
const REFLOG_TAG: &str = "cherry-pick";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const CHERRY_PICK_HEAD_FILE: &str = "CHERRY_PICK_HEAD";
const NOT_REWINDING_NOTE: &str = "Not rewinding, check your HEAD!";
const NO_COMMIT_CONTINUE_UNSUPPORTED: &str =
    "cherry-pick --no-commit cannot continue past a conflict";

fn no_checkpoint() -> Result<(), Error> {
    Ok(())
}

pub fn cherry_pick_commits(
    repo_path: &str,
    revisions: &[String],
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    if revisions.is_empty() {
        return Err(validation_error(EMPTY_REVISIONS));
    }
    let change = OpenChange::begin(OPERATION)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    if repository_operation_in_progress(&repo)? {
        return Err(validation_error(ACTIVE_OPERATION));
    }
    head_outcome(&repo)?;
    let commits = resolve_commits(&repo, revisions)?;
    require_clean_worktree(&repo)?;
    require_identity(&repo, environment)?;
    let multi = commits.len() > 1;
    let outcome = run_sequence(&repo, environment, commits, multi)?;
    change.complete();
    Ok(outcome)
}

pub fn continue_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    let change = OpenChange::begin(OPERATION)?;
    let repo = open_active(repo_path, environment)?;
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    if index.has_conflicts() {
        let paths = open_conflict_paths(&index)?;
        let outcome = CherryPickOutcome {
            commit: head_outcome(&repo)?,
            conflict: Some(conflict_detail(&paths)),
        };
        change.complete();
        return Ok(outcome);
    }
    let outcome = match current_cherry_pick_head(&repo)? {
        Some(current) => continue_with_resolution_commit(&repo, environment, current)?,
        None => continue_resumed_sequence(&repo, environment)?,
    };
    change.complete();
    Ok(outcome)
}

fn continue_with_resolution_commit(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    current: Oid,
) -> Result<CherryPickOutcome, Error> {
    if crate::sequencer::read_sequencer_options(repo)?.no_commit {
        // -n never commits, so nothing marks this step done; the next step
        // would then need the index, not HEAD, as its base, which git
        // itself gets wrong too and refuses (exp-join16/seq/t3, NGG-4248).
        return Err(validation_error(NO_COMMIT_CONTINUE_UNSUPPORTED));
    }
    let remaining = pending_remaining(repo)?;
    let message = read_merge_message(repo)?;
    let head = head_oid(repo)?;
    let draft = CommitRequestDraft {
        kind: CommitKind::PickContinue,
        parents: vec![head],
        author: Some(original_author(repo, current)?),
        committer_date: None,
        message,
        // cherry-pick --continue has no -m escape hatch: it always goes
        // through the editor path, so git strips "# Conflicts:" (NGG-4248).
        clean_up: CleanUp::Strip,
        // --continue runs pre-commit and commit-msg, source "merge" (the
        // MERGE_MSG file), unlike a conflict-free pick: verified against
        // real git 2.54.0 in exp-join15/pick/continue-hooks (NGG-4248).
        hooks: HookPolicy {
            pre: Some(HookName::PreCommit),
            prepare: Some(PrepareSource::Merge),
            commit_msg: true,
            post_commit: true,
        },
        allow_empty: false,
        reflog: Vec::new(),
    };
    let written = commit_index(repo, environment, draft)?;
    let outcome = run_sequence(repo, environment, remaining.clone(), !remaining.is_empty())?;
    Ok(with_hook_output(outcome, written.stderr))
}

fn continue_resumed_sequence(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    if SequencerFiles::read(repo)?.is_none() {
        return Err(validation_error(NO_ACTIVE_CHERRY_PICK));
    }
    // git never wrote CHERRY_PICK_HEAD for this -n conflict (confirmed:
    // exp-pickoptions), so this path, not continue_with_resolution_commit,
    // is the one a git-started -n sequence resumes through; it needs the
    // same refusal regardless of remaining steps (NGG-4248).
    if crate::sequencer::read_sequencer_options(repo)?.no_commit {
        return Err(validation_error(NO_COMMIT_CONTINUE_UNSUPPORTED));
    }
    let remaining = pending_remaining(repo)?;
    run_sequence(repo, environment, remaining.clone(), !remaining.is_empty())
}

fn with_hook_output(mut outcome: CherryPickOutcome, stderr: Vec<u8>) -> CherryPickOutcome {
    if !stderr.is_empty() {
        outcome.commit.stderr = Some(String::from_utf8_lossy(&stderr).into_owned());
    }
    outcome
}

pub fn abort_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(OPERATION)?;
    let repo = open_active(repo_path, environment)?;
    let moved = sequence_head_moved(&repo)?;
    if moved {
        crate::operation_state::remove_branch_state(&repo, environment)?;
        SequencerFiles::remove(&repo)?;
        let outcome =
            CommitOutcome { stderr: Some(NOT_REWINDING_NOTE.to_owned()), ..head_outcome(&repo)? };
        change.complete();
        return Ok(outcome);
    }
    let restore_to = match crate::sequencer::sequence_start(&repo)? {
        Some(oid) => oid,
        None => head_oid(&repo)?,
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
    SequencerFiles::remove(&repo)?;
    let outcome = CommitOutcome { stderr: None, ..head_outcome(&repo)? };
    change.complete();
    Ok(outcome)
}

pub fn forget_sequence(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let change = OpenChange::begin(OPERATION)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    if pending_sequence(&repo)?.is_none() {
        return Err(validation_error(NO_OPEN_SEQUENCE));
    }
    crate::operation_state::remove_branch_state(&repo, environment)?;
    SequencerFiles::remove(&repo)?;
    let outcome = head_outcome(&repo)?;
    change.complete();
    Ok(outcome)
}

pub fn skip_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    refuse_open_sequence(&open_repository(repo_path)?)?;
    let change = OpenChange::begin(OPERATION)?;
    let repo = open_active(repo_path, environment)?;
    let head = head_oid(&repo)?;
    // A skip discards the failed pick without moving HEAD; it still needs
    // ORIG_HEAD and the conflict-state cleanup abort_cherry_pick does.
    crate::tree_switch::reset_to(
        &repo,
        environment,
        crate::tree_switch::ResetKind::Merge,
        head,
        &head.to_string(),
        None,
    )?;
    crate::operation_state::remove_branch_state(&repo, environment)?;
    let remaining = pending_remaining(&repo)?;
    let outcome = run_sequence(&repo, environment, remaining.clone(), !remaining.is_empty())?;
    change.complete();
    Ok(outcome)
}

pub fn cherry_pick_in_progress(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    is_cherry_pick(&repo)
}

fn run_sequence(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    mut pending: Vec<Oid>,
    multi: bool,
) -> Result<CherryPickOutcome, Error> {
    // sequencer/opts is read once per call: it is fixed for the whole
    // sequence, whichever engine started it (NGG-4248 review D5).
    let sequencer_options = crate::sequencer::read_sequencer_options(repo)?;
    while let Some(oid) = pending.first().copied() {
        let remaining = pending[1..].to_vec();
        if multi {
            let head = head_oid(repo)?;
            let todo = build_todo(repo, &pending)?;
            match crate::sequencer::sequence_start(repo)? {
                Some(_) => crate::sequencer::advance_sequence(repo, head, todo)?,
                None => crate::sequencer::begin_sequence(repo, head, todo)?,
            }
        }
        let options = StepOptions {
            action: StepAction::Pick,
            commit: !sequencer_options.no_commit,
            drop_empty: sequencer_options.drop_redundant_commits,
            allow_empty: sequencer_options.allow_empty,
            allow_fast_forward: sequencer_options.allow_ff,
            record_origin: sequencer_options.record_origin,
            signoff: sequencer_options.signoff,
            reflog: REFLOG_TAG,
            merge_options: sequencer_options.merge_options.clone(),
        };
        match run_step(repo, environment, oid, options, &no_checkpoint)? {
            StepResult::Committed(_) | StepResult::Skipped => {
                pending = remaining;
            }
            StepResult::Conflict { paths, .. } => {
                return Ok(CherryPickOutcome {
                    commit: head_outcome(repo)?,
                    conflict: Some(conflict_detail(&paths)),
                });
            }
            StepResult::Empty { .. } => {
                return Err(Error::Git { operation: OPERATION, detail: EMPTY_RESULT.to_owned() });
            }
        }
    }
    SequencerFiles::remove(repo)?;
    Ok(CherryPickOutcome { commit: head_outcome(repo)?, conflict: None })
}

pub(crate) fn pending_remaining(repo: &Repository) -> Result<Vec<Oid>, Error> {
    match SequencerFiles::read(repo)? {
        Some(files) => Ok(parse_todo_oids(repo, &files.todo)?.into_iter().skip(1).collect()),
        None => Ok(Vec::new()),
    }
}

fn open_conflict_paths(index: &git2::Index) -> Result<Vec<Vec<u8>>, Error> {
    let mut paths = std::collections::BTreeSet::new();
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            paths.insert(entry.path);
        }
    }
    Ok(paths.into_iter().collect())
}

fn build_todo(repo: &Repository, commits: &[Oid]) -> Result<Vec<u8>, Error> {
    let mut todo = Vec::new();
    for oid in commits {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(OPERATION, error))?;
        todo.extend(pick_todo_line(&commit)?.into_bytes());
    }
    Ok(todo)
}

pub(crate) fn parse_todo_oids(repo: &Repository, todo: &[u8]) -> Result<Vec<Oid>, Error> {
    let text = String::from_utf8_lossy(todo);
    text.lines().filter(|line| !line.trim().is_empty()).map(|line| todo_oid(repo, line)).collect()
}

fn todo_oid(repo: &Repository, line: &str) -> Result<Oid, Error> {
    let invalid = |detail: &str| {
        validation_error(&format!("cherry-pick todo line is invalid: {line} ({detail})"))
    };
    let token = line.split_whitespace().nth(1).ok_or_else(|| invalid("missing oid"))?;
    let object = repo.revparse_single(token).map_err(|error| invalid(error.message()))?;
    object.peel_to_commit().map(|commit| commit.id()).map_err(|error| invalid(error.message()))
}

fn conflict_detail(paths: &[Vec<u8>]) -> String {
    let rendered: Vec<String> =
        paths.iter().map(|path| String::from_utf8_lossy(path).into_owned()).collect();
    format!("conflict in: {}", rendered.join(", "))
}

fn current_cherry_pick_head(repo: &Repository) -> Result<Option<Oid>, Error> {
    let path = repo.path().join(CHERRY_PICK_HEAD_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::Repo {
                operation: OPERATION,
                path: Some(path),
                detail: error.to_string(),
            });
        }
    };
    let text = String::from_utf8(bytes).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    Oid::from_str(text.trim()).map(Some).map_err(|error| git_err(OPERATION, error))
}

fn read_merge_message(repo: &Repository) -> Result<Vec<u8>, Error> {
    std::fs::read(repo.path().join(MERGE_MSG_FILE)).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: None,
        detail: error.to_string(),
    })
}

fn original_author(repo: &Repository, commit_oid: Oid) -> Result<RawIdentity, Error> {
    let commit = repo.find_commit(commit_oid).map_err(|error| git_err(OPERATION, error))?;
    Ok(RawIdentity::from_signature(&commit.author()))
}

fn resolve_commits(repo: &Repository, revisions: &[String]) -> Result<Vec<Oid>, Error> {
    revisions
        .iter()
        .map(|revision| {
            if revision.is_empty()
                || revision.starts_with('-')
                || revision.chars().any(char::is_control)
            {
                return Err(validation_error(INVALID_REVISION));
            }
            let commit = repo
                .revparse_single(revision)
                .map_err(|error| git_err(OPERATION, error))?
                .peel_to_commit()
                .map_err(|error| git_err(OPERATION, error))?;
            if commit.parent_count() > crate::rebase::MERGE_PARENT_THRESHOLD {
                return Err(validation_error(MERGE_UNSUPPORTED));
            }
            Ok(commit.id())
        })
        .collect()
}

fn open_active(repo_path: &str, environment: GitEnvironmentPolicy) -> Result<Repository, Error> {
    let repo = open_repository(repo_path)?;
    crate::promisor::attach(&repo, environment)?;
    if !is_cherry_pick(&repo)? {
        return Err(validation_error(NO_ACTIVE_CHERRY_PICK));
    }
    Ok(repo)
}

pub(crate) fn is_cherry_pick(repo: &Repository) -> Result<bool, Error> {
    Ok(matches!(repo.state(), RepositoryState::CherryPick | RepositoryState::CherryPickSequence)
        || pending_sequence(repo)? == Some(PendingSequence::Pick))
}

fn head_outcome(repo: &Repository) -> Result<CommitOutcome, Error> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
            return Err(validation_error(UNBORN_HEAD));
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let commit = head.peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
    Ok(CommitOutcome { commit_oid: commit.id().to_string(), stdout: None, stderr: None })
}

fn head_oid(repo: &Repository) -> Result<Oid, Error> {
    repo.head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(OPERATION, error))
}

fn require_clean_worktree(repo: &Repository) -> Result<(), Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    crate::tree_switch::index_of_present_files(repo)?;
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(OPERATION, error))?;
    if statuses.iter().any(|entry| entry.status() != Status::CURRENT) {
        return Err(validation_error(DIRTY_WORKTREE));
    }
    Ok(())
}

fn require_identity(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    crate::caller_config::signature(repo, environment, false)
        .map_err(|_| validation_error(MISSING_IDENTITY))?;
    Ok(())
}

fn validation_error(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
