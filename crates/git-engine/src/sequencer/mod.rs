mod messages;
mod pick;
pub(crate) mod rebase;
pub(crate) mod todo;

pub(crate) use messages::{pick_todo_line, revert_message, short_oid};
pub(crate) use pick::{SequencerOptions, read_sequencer_options, run_step};

use git2::{Oid, Repository};
use shared_errors::Error;

use crate::merge_options::MergeOptions;
use crate::operation_state::{SequencerFiles, WorktreeRef};

pub(crate) enum StepResult {
    Committed(Oid),
    Skipped,
    Conflict { oid: Oid, paths: Vec<Vec<u8>> },
    Empty { oid: Oid },
}

pub(crate) enum StepAction {
    Pick,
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
}

pub(crate) fn step_worktree_ref(action: &StepAction) -> WorktreeRef {
    match action {
        StepAction::Pick => WorktreeRef::CherryPickHead,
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
