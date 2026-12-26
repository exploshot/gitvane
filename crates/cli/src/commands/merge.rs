use super::revision::resolve_revision;
use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::{Error, ErrorClass, MergeRecoveryRejection};
use shared_types::{
    MergeRecoveryState, MergeRecoveryToken, MergeStatus, SwitchChangesChoice,
    SwitchWithChangesRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const KEEP_CHANGES_HELP: &str =
    "Abort although changes made by hand are lost, and keep them with the discarded changes";
const START_COMMAND: &str = "merge.start";
const CONTINUE_COMMAND: &str = "merge.continue";
const ABORT_COMMAND: &str = "merge.abort";
const STATUS_COMMAND: &str = "merge.status";
const STASH_HELP: &str = "Stash local changes, merge, then leave them stashed";
const CARRY_HELP: &str = "Carry local changes across the merge";
const INCLUDE_UNTRACKED_HELP: &str =
    "Agree to stash all untracked files if any would be overwritten";
const INVALID_SESSION: &str = "invalid merge recovery session JSON";
const SESSION_HELP: &str =
    "Expected session JSON from merge status; defaults to the current session";
const RESOLUTION_HELP: &str = "Include a staged resolution edit outside the merge; repeat for each exact repository-relative path (no pathspecs)";
const DISCARD_HELP: &str = "Save the merge's files and staged changes as a discard entry, then reset the worktree to HEAD even with unrelated staged or modified files; restoring that entry does not resume the merge";
const CONFIRM_WITHOUT_BACKUP_HELP: &str = "Proceed even if a backup cannot be saved first";
const IDLE_TEXT: &str = "No interrupted merge\n";
const READY_TEXT: &str = "ready to resume";
const CONFLICTED_TEXT: &str = "conflicts pending";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MergeCommand {
    #[command(about = "Inspect an interrupted merge and its recovery session")]
    Status,
    #[command(about = "Merge a revision into the current branch")]
    Start {
        #[arg(help = "Revision to merge", value_parser = crate::parse_text)]
        revision: String,
        #[arg(long, help = "Create a merge commit even when fast-forward is possible")]
        no_ff: bool,
        #[arg(long, conflicts_with = "no_ff", help = "Refuse unless the merge fast-forwards")]
        ff_only: bool,
        #[arg(short = 'm', help = "Use this merge commit message", value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(long, help = "Remove the merged local branch and its clean worktree")]
        cleanup: bool,
        #[arg(long, group = "local_changes", conflicts_with = "carry", help = STASH_HELP)]
        stash: bool,
        #[arg(long, group = "local_changes", help = CARRY_HELP)]
        carry: bool,
        #[arg(long, requires = "local_changes", help = INCLUDE_UNTRACKED_HELP)]
        include_untracked: bool,
    },
    #[command(visible_alias = "resume", about = "Complete a merge after resolving conflicts")]
    Continue {
        #[arg(long, help = SESSION_HELP, value_parser = crate::parse_text)]
        session_json: Option<String>,
        #[arg(long = "include-resolution", value_name = "PATH", help = RESOLUTION_HELP, value_parser = crate::parse_text)]
        resolution_paths: Vec<String>,
        #[arg(short = 'm', help = "Use this merge commit message", value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(long, help = "Remove the merged local branch and its clean worktree")]
        cleanup: bool,
    },
    #[command(about = "Abort the merge and restore the previous state")]
    Abort {
        #[arg(long, help = SESSION_HELP, value_parser = crate::parse_text)]
        session_json: Option<String>,
        #[arg(long, help = DISCARD_HELP)]
        discard: bool,
        #[arg(long, requires = "discard", help = CONFIRM_WITHOUT_BACKUP_HELP)]
        confirm_without_backup: bool,
        #[arg(long, conflicts_with = "discard", help = KEEP_CHANGES_HELP)]
        keep_changes: bool,
    },
}

pub async fn run(target: &Target, command: MergeCommand) -> Result<Output, Failure> {
    let mut local_changes = None;
    let (operation, command_name) = match command {
        MergeCommand::Status => {
            let state = recovery_state(target).await?;
            let text = recovery_text(&state);
            return Output::new(STATUS_COMMAND, &ReadResult::MergeRecovery(state), text);
        }
        MergeCommand::Start {
            revision,
            no_ff,
            ff_only,
            message,
            cleanup,
            stash,
            carry,
            include_untracked,
        } => {
            let choice = if carry {
                Some(SwitchChangesChoice::Carry)
            } else {
                stash.then_some(SwitchChangesChoice::StashAndSwitch)
            };
            if let Some(choice) = choice {
                local_changes =
                    Some(changes_request(target, &revision, choice, include_untracked).await?);
            }
            (
                MutationOperation::StartMerge { revision, no_ff, ff_only, message, cleanup },
                START_COMMAND,
            )
        }
        MergeCommand::Continue { cleanup, session_json, resolution_paths, message } => {
            let expected = expected_session(target, session_json).await?;
            (
                MutationOperation::ContinueMerge { expected, resolution_paths, message, cleanup },
                CONTINUE_COMMAND,
            )
        }
        MergeCommand::Abort { session_json, discard, confirm_without_backup, keep_changes } => {
            let expected = expected_session(target, session_json).await?;
            (
                MutationOperation::AbortMerge {
                    expected,
                    discard,
                    confirm_without_backup,
                    confirmed_unsaved_paths: Vec::new(),
                    keep_changes,
                },
                ABORT_COMMAND,
            )
        }
    };
    let requested = match local_changes {
        Some(request) => {
            MutationOperation::MergeWithChanges { request, operation: Box::new(operation.clone()) }
        }
        None => operation.clone(),
    };
    let result = target.mutate(requested).await?;
    let outcome = validate_merge_result(&result, &operation, command_name)?;
    if matches!(outcome.status, MergeStatus::Conflicted) {
        let paths = target.conflicted_paths().await;
        if outcome.structurally_resolved_paths.is_empty() {
            let conflict =
                |paths| Error::MergeConflict { head_oid: outcome.head_oid.clone(), paths };
            let stashed = outcome.local_changes.as_ref().map(views::switch_local_changes);
            let (paths, warning) = match paths {
                Ok(paths) => (paths, stashed),
                Err(failure) => {
                    let mut warning = views::conflicts_unread(&failure);
                    warning.extend(stashed);
                    (Vec::new(), Some(warning))
                }
            };
            let error = conflict(paths);
            return Err(match warning {
                Some(warning) => Failure::LocalWithWarning { error: Box::new(error), warning },
                None => error.into(),
            });
        }
        let mut text = views::merge(outcome);
        text.push_str(&views::conflict_location(&paths));
        return Ok(Output::new(command_name, &result, text)?.with_exit_class(ErrorClass::Conflict));
    }
    Output::new(command_name, &result, views::merge(outcome))
}

async fn changes_request(
    target: &Target,
    revision: &str,
    choice: SwitchChangesChoice,
    include_untracked: bool,
) -> Result<SwitchWithChangesRequest, Failure> {
    let head = target.read(ReadOperation::ResolveHeadState {}).await?;
    expect_read!(head, ResolveHeadState(head), START_COMMAND);
    let (expected_head_oid, expected_branch) = head;
    Ok(SwitchWithChangesRequest {
        target: resolve_revision(target, START_COMMAND, revision).await?,
        choice,
        include_untracked,
        expected_head_oid,
        expected_branch,
    })
}

pub fn validate_merge_result<'a>(
    result: &'a MutationResult,
    operation: &MutationOperation,
    command_name: &'static str,
) -> Result<&'a shared_types::MergeOutcome, Failure> {
    match (operation, result) {
        (MutationOperation::StartMerge { .. }, MutationResult::StartMerge(outcome))
        | (MutationOperation::ContinueMerge { .. }, MutationResult::ContinueMerge(outcome))
        | (MutationOperation::AbortMerge { .. }, MutationResult::AbortMerge(outcome)) => {
            Ok(outcome)
        }
        _ => Err(result_mismatch(command_name)),
    }
}

async fn recovery_state(target: &Target) -> Result<MergeRecoveryState, Failure> {
    match target.read(ReadOperation::MergeRecovery {}).await? {
        ReadResult::MergeRecovery(state) => Ok(state),
        _ => Err(result_mismatch(STATUS_COMMAND)),
    }
}

async fn expected_session(
    target: &Target,
    json: Option<String>,
) -> Result<MergeRecoveryToken, Failure> {
    match json {
        Some(json) => serde_json::from_str(&json)
            .map_err(|_| Error::Validation { reason: INVALID_SESSION.to_owned() }.into()),
        None => recovery_state(target).await?.session().cloned().ok_or_else(|| {
            Error::MergeRecovery { reason: MergeRecoveryRejection::NotActive }.into()
        }),
    }
}

fn recovery_text(state: &MergeRecoveryState) -> String {
    match state {
        MergeRecoveryState::Idle => IDLE_TEXT.to_owned(),
        MergeRecoveryState::Ready { session } => {
            format!("{}: {READY_TEXT}\n", views::sanitize(&session.worktree_path))
        }
        MergeRecoveryState::Conflicted { session, pending_conflicts } => {
            let mut text =
                format!("{}: {CONFLICTED_TEXT}\n", views::sanitize(&session.worktree_path));
            for path in pending_conflicts {
                text.push_str(&format!("{}\n", views::sanitize(path)));
            }
            text
        }
    }
}
