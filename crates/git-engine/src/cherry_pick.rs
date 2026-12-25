use git2::{Oid, Repository, RepositoryState, Status, StatusOptions};
use shared_errors::Error;
use shared_types::{CherryPickOutcome, CommitOutcome};

use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, RawIdentity, commit_index,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::operation_state::{SequencerFiles, WorktreeRef, remove_worktree_ref};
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
const HEAD_RESTORED_NOTE: &str = "HEAD was restored to its state before the cherry-pick";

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
    let repo = crate::caller_config::open(repo_path, environment)?;
    if repository_operation_in_progress(&repo)? {
        return Err(validation_error(ACTIVE_OPERATION));
    }
    head_outcome(&repo)?;
    let commits = resolve_commits(&repo, revisions)?;
    require_clean_worktree(&repo)?;
    require_identity(&repo, environment)?;
    let multi = commits.len() > 1;
    run_sequence(&repo, environment, commits, multi)
}

pub fn continue_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    let repo = open_active(repo_path)?;
    require_no_conflicts(&repo)?;
    let current = current_cherry_pick_head(&repo)?;
    let message = read_merge_message(&repo)?;
    let head = head_oid(&repo)?;
    let draft = CommitRequestDraft {
        kind: CommitKind::PickContinue,
        parents: vec![head],
        author: Some(original_author(&repo, current)?),
        committer_date: None,
        message,
        clean_up: CleanUp::Strip,
        hooks: HookPolicy {
            pre: None,
            prepare: Some(PrepareSource::Message),
            commit_msg: false,
            post_commit: true,
        },
        allow_empty: false,
        reflog: REFLOG_TAG.to_owned(),
    };
    let remaining = pending_remaining(&repo)?;
    let written = commit_index(&repo, environment, draft)?;
    let outcome = run_sequence(&repo, environment, remaining.clone(), !remaining.is_empty())?;
    Ok(with_hook_output(outcome, written.stderr))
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
    let repo = open_active(repo_path)?;
    let moved = sequence_head_moved(&repo)?;
    let restore_to = match crate::sequencer::sequence_start(&repo)? {
        Some(oid) => oid,
        None => head_oid(&repo)?,
    };
    crate::worktree_update::reset_to(
        &repo,
        environment,
        crate::worktree_update::ResetKind::Hard,
        restore_to,
        &restore_to.to_string(),
        None,
    )?;
    crate::operation_state::remove_branch_state(&repo, environment)?;
    SequencerFiles::remove(&repo)?;
    let after = open_repository(repo_path)?;
    Ok(CommitOutcome {
        stderr: moved.then_some(HEAD_RESTORED_NOTE.to_owned()),
        ..head_outcome(&after)?
    })
}

pub fn forget_sequence(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if pending_sequence(&repo)?.is_none() {
        return Err(validation_error(NO_OPEN_SEQUENCE));
    }
    crate::operation_state::remove_branch_state(&repo, environment)?;
    SequencerFiles::remove(&repo)?;
    head_outcome(&repo)
}

pub fn skip_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    refuse_open_sequence(&open_repository(repo_path)?)?;
    let repo = open_active(repo_path)?;
    let head = head_oid(&repo)?;
    let head_tree = repo.find_commit(head).map_err(|error| git_err(OPERATION, error))?.tree_id();
    crate::worktree_update::reset_merge(&repo, environment, head_tree)?;
    remove_worktree_ref(&repo, environment, WorktreeRef::CherryPickHead)?;
    let remaining = pending_remaining(&repo)?;
    if remaining.is_empty() {
        SequencerFiles::remove(&repo)?;
    }
    run_sequence(&repo, environment, remaining.clone(), !remaining.is_empty())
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
    while let Some(oid) = pending.first().copied() {
        let remaining = pending[1..].to_vec();
        if multi {
            let head = head_oid(repo)?;
            let todo = build_todo(repo, &remaining)?;
            match crate::sequencer::sequence_start(repo)? {
                Some(_) => crate::sequencer::advance_sequence(repo, head, todo)?,
                None => crate::sequencer::begin_sequence(repo, head, todo)?,
            }
        }
        let options = StepOptions {
            action: StepAction::Pick,
            commit: true,
            drop_empty: false,
            allow_fast_forward: false,
            reflog: REFLOG_TAG,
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
    Ok(CherryPickOutcome { commit: head_outcome(repo)?, conflict: None })
}

fn pending_remaining(repo: &Repository) -> Result<Vec<Oid>, Error> {
    match SequencerFiles::read(repo)? {
        Some(files) => Ok(parse_todo_oids(&files.todo)),
        None => Ok(Vec::new()),
    }
}

fn build_todo(repo: &Repository, commits: &[Oid]) -> Result<Vec<u8>, Error> {
    let mut todo = Vec::new();
    for oid in commits {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(OPERATION, error))?;
        todo.extend(pick_todo_line(&commit)?.into_bytes());
    }
    Ok(todo)
}

fn parse_todo_oids(todo: &[u8]) -> Vec<Oid> {
    let text = String::from_utf8_lossy(todo);
    text.lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter_map(|token| Oid::from_str(token).ok())
        .collect()
}

fn conflict_detail(paths: &[Vec<u8>]) -> String {
    let rendered: Vec<String> =
        paths.iter().map(|path| String::from_utf8_lossy(path).into_owned()).collect();
    format!("conflict in: {}", rendered.join(", "))
}

fn current_cherry_pick_head(repo: &Repository) -> Result<Oid, Error> {
    let bytes = std::fs::read(repo.path().join(CHERRY_PICK_HEAD_FILE)).map_err(|error| {
        Error::Repo { operation: OPERATION, path: None, detail: error.to_string() }
    })?;
    let text = String::from_utf8(bytes).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    Oid::from_str(text.trim()).map_err(|error| git_err(OPERATION, error))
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

fn open_active(repo_path: &str) -> Result<Repository, Error> {
    let repo = open_repository(repo_path)?;
    if !is_cherry_pick(&repo)? {
        return Err(validation_error(NO_ACTIVE_CHERRY_PICK));
    }
    Ok(repo)
}

fn require_no_conflicts(repo: &Repository) -> Result<(), Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    if index.has_conflicts() {
        let paths = crate::sequence_state::recovery_conflict_paths(OPERATION, &index)?;
        return Err(Error::Git {
            operation: OPERATION,
            detail: crate::sequence_state::recovery_paths_detail(
                "unresolved conflicts remain".to_owned(),
                &paths,
            ),
        });
    }
    Ok(())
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
