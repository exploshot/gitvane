pub(crate) mod cherry;
mod messages;
mod pick;
mod plan;
pub(crate) mod rebase;
pub(crate) mod todo;

pub(crate) use messages::{
    commit_label, parent_label, pick_todo_line, replay_author, revert_message,
};
pub(crate) use pick::{SequencerOptions, read_sequencer_options, run_step};

use git2::{Commit, Oid, Repository};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::merge_options::MergeOptions;
use crate::operation_state::{SequencerFiles, WorktreeRef};
use crate::repository::git_err;

const DRIVE_OPERATION: &str = "sequencer_drive";

pub(crate) enum StepResult {
    Committed(Oid),
    Skipped,
    Conflict { oid: Oid, paths: Vec<Vec<u8>> },
    Empty { oid: Oid },
}

pub(crate) enum SequenceProgress {
    Done,
    Conflict { oid: Oid, paths: Vec<Vec<u8>> },
    Empty { oid: Oid },
}

#[derive(Clone, Copy)]
pub(crate) enum StepAction {
    Pick { mainline: Option<u32> },
    Revert { mainline: u32 },
}

pub(crate) struct StepOptions<'a> {
    pub(crate) action: StepAction,
    pub(crate) commit: bool,
    pub(crate) drop_empty: bool,
    pub(crate) allow_empty: bool,
    pub(crate) allow_fast_forward: bool,
    pub(crate) record_origin: bool,
    pub(crate) signoff: bool,
    pub(crate) reflog: &'a str,
    pub(crate) merge_options: MergeOptions,
    pub(crate) gpg_sign: Option<String>,
    pub(crate) allow_rerere_auto: bool,
    pub(crate) message_cleanup: crate::commit_writer::CleanUp,
    pub(crate) allow_empty_message: bool,
}

pub(crate) fn no_checkpoint() -> Result<(), Error> {
    Ok(())
}

pub(crate) fn no_stop(_oid: Oid) -> Result<(), Error> {
    Ok(())
}

pub(crate) fn step_worktree_ref(action: &StepAction) -> WorktreeRef {
    match action {
        StepAction::Pick { .. } => WorktreeRef::CherryPickHead,
        StepAction::Revert { .. } => WorktreeRef::RevertHead,
    }
}

pub(crate) fn begin_sequence(repo: &Repository, start: Oid, todo: Vec<u8>) -> Result<(), Error> {
    SequencerFiles { head: start, abort_safety: Some(start), todo, options: Vec::new() }.write(repo)
}

pub(crate) fn advance_sequence(
    repo: &Repository,
    new_head: Oid,
    remaining: Vec<u8>,
) -> Result<(), Error> {
    let Some(mut files) = SequencerFiles::read(repo)? else { return Ok(()) };
    files.abort_safety = Some(new_head);
    files.todo = remaining;
    files.write(repo)
}

pub(crate) fn sequence_start(repo: &Repository) -> Result<Option<Oid>, Error> {
    Ok(SequencerFiles::read(repo)?.map(|files| files.head))
}

pub(crate) fn revert_todo_line(commit: &Commit<'_>) -> Result<String, Error> {
    let subject =
        String::from_utf8_lossy(&crate::commit_message::reflog_subject(commit.message_bytes()))
            .into_owned();
    Ok(format!("revert {} {}\n", commit.id(), subject))
}

fn build_todo(
    repo: &Repository,
    commits: &[Oid],
    todo_line: fn(&Commit<'_>) -> Result<String, Error>,
) -> Result<Vec<u8>, Error> {
    let mut todo = Vec::new();
    for oid in commits {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(DRIVE_OPERATION, error))?;
        todo.extend(todo_line(&commit)?.into_bytes());
    }
    Ok(todo)
}

fn current_head_oid(repo: &Repository) -> Result<Oid, Error> {
    repo.head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err(DRIVE_OPERATION, error))
}

pub(crate) struct SequenceKind {
    pub(crate) action: StepAction,
    pub(crate) reflog: &'static str,
    pub(crate) todo_line: fn(&Commit<'_>) -> Result<String, Error>,
}

// NGG-4248 review D2 High: one shared continuation loop.
pub(crate) fn drive_sequence(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    mut pending: Vec<Oid>,
    multi: bool,
    kind: SequenceKind,
    sequencer_options: &SequencerOptions,
) -> Result<SequenceProgress, Error> {
    while let Some(oid) = pending.first().copied() {
        let remaining = pending[1..].to_vec();
        if multi {
            let head = current_head_oid(repo)?;
            let todo = build_todo(repo, &pending, kind.todo_line)?;
            match sequence_start(repo)? {
                Some(_) => advance_sequence(repo, head, todo)?,
                None => begin_sequence(repo, head, todo)?,
            }
        }
        let options = StepOptions {
            action: kind.action,
            commit: !sequencer_options.no_commit,
            drop_empty: sequencer_options.drop_redundant_commits,
            allow_empty: sequencer_options.allow_empty,
            allow_fast_forward: sequencer_options.allow_ff,
            record_origin: sequencer_options.record_origin,
            signoff: sequencer_options.signoff,
            reflog: kind.reflog,
            merge_options: sequencer_options.merge_options.clone(),
            gpg_sign: sequencer_options.gpg_sign.clone(),
            allow_rerere_auto: sequencer_options.allow_rerere_auto,
            message_cleanup: sequencer_options.default_msg_cleanup,
            allow_empty_message: sequencer_options.allow_empty_message,
        };
        match run_step(repo, policy, oid, options, &no_checkpoint, &no_stop)? {
            StepResult::Committed(_) | StepResult::Skipped => pending = remaining,
            StepResult::Conflict { oid, paths } => {
                return Ok(SequenceProgress::Conflict { oid, paths });
            }
            StepResult::Empty { oid } => return Ok(SequenceProgress::Empty { oid }),
        }
    }
    SequencerFiles::remove(repo)?;
    Ok(SequenceProgress::Done)
}
