use std::io::{self, Write};

use crate::reply::{Failure, Output, expect_read};
use crate::target::Target;
use crate::views;
use shared_errors::{Error, UndoRejection};
use shared_types::UndoRequest;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

const LIST_COMMAND: &str = "undo.list";
const UNDO_COMMAND: &str = "undo";
const REDO_COMMAND: &str = "redo";
const CONFIRM_PROMPT: &str = "Commits are on remote-tracking refs from the last fetch. They stay there; the branch may be behind. This does not push. Type yes to continue: ";
const CONFIRM_REQUIRED: &str = "published commits require --yes in scripts";
const PROMPT_OPERATION: &str = "undo_confirmation";
const KEPT_STASH_NOTE: &str = "Switch stash kept";

pub async fn run(
    target: &Target,
    id: Option<String>,
    list: bool,
    yes: bool,
    redo: bool,
) -> Result<Output, Failure> {
    if list {
        let result = target.read(ReadOperation::ListUndoSteps {}).await?;
        expect_read!(&result, ListUndoSteps(listing), LIST_COMMAND);
        return Output::new(LIST_COMMAND, &result, views::undo_steps(listing));
    }
    let command = if redo { REDO_COMMAND } else { UNDO_COMMAND };
    let listing = target.read(ReadOperation::ListUndoSteps {}).await?;
    expect_read!(&listing, ListUndoSteps(steps), LIST_COMMAND);
    let chosen = match &id {
        Some(id) => steps.entries.iter().find(|step| &step.entry_id == id),
        None if redo => steps
            .entries
            .iter()
            .filter(|step| step.status == shared_types::UndoStepStatus::Undone)
            .max_by_key(|step| step.changed_at_ms),
        None => steps
            .entries
            .iter()
            .filter(|step| {
                matches!(
                    step.status,
                    shared_types::UndoStepStatus::Applied
                        | shared_types::UndoStepStatus::Pending
                        | shared_types::UndoStepStatus::Interrupted
                )
            })
            .max_by_key(|step| step.created_at_ms),
    };
    if chosen.is_none() && id.is_none() {
        return Err(Error::Undo {
            reason: if redo { UndoRejection::NothingToRedo } else { UndoRejection::NothingToUndo },
        }
        .into());
    }
    let mut request = UndoRequest {
        entry_id: match chosen {
            Some(step) => Some(step.entry_id.clone()),
            None => id,
        },
        expected_entry_oid: chosen.map(|step| step.expected_entry_oid.clone()),
        confirm_published: yes,
    };
    let result = match mutate(target, request.clone(), redo).await {
        Err(Failure::Local(Error::Undo {
            reason: UndoRejection::NeedsConfirmation { remotes },
        })) if !yes => {
            super::history::require_terminal(CONFIRM_REQUIRED)?;
            let mut stderr = io::stderr().lock();
            writeln!(stderr, "{remotes:?}").map_err(prompt_error)?;
            stderr.write_all(CONFIRM_PROMPT.as_bytes()).map_err(prompt_error)?;
            stderr.flush().map_err(prompt_error)?;
            drop(stderr);
            super::history::read_confirmation(io::stdin().lock())?;
            request.confirm_published = true;
            mutate(target, request, redo).await?
        }
        outcome => outcome?,
    };
    let outcome = match &result {
        MutationResult::Undo(outcome) | MutationResult::Redo(outcome) => outcome,
        _ => return Err(Error::Ipc { detail: command.to_owned() }.into()),
    };
    let mut text = format!(
        "{command}: {:?} ({}) {}",
        outcome.step.kind,
        outcome.step.entry_id,
        views::sanitize(&outcome.step.label)
    )
    .trim_end()
    .to_owned();
    text.push('\n');
    if let Some(stash) = &outcome.kept_stash {
        text.push_str(&format!("{KEPT_STASH_NOTE}: {}\n", views::sanitize(stash)));
    }
    for warning in &outcome.warnings {
        text.push_str(&views::sanitize(warning));
        text.push('\n');
    }
    Output::new(command, &result, text)
}

async fn mutate(
    target: &Target,
    request: UndoRequest,
    redo: bool,
) -> Result<MutationResult, Failure> {
    target
        .mutate(if redo {
            MutationOperation::Redo { request }
        } else {
            MutationOperation::Undo { request }
        })
        .await
}

fn prompt_error(error: io::Error) -> Failure {
    Error::Git { operation: PROMPT_OPERATION, detail: error.to_string() }.into()
}
