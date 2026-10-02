use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::{Error, ErrorClass};
use shared_types::MergeStatus;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const START_COMMAND: &str = "merge.start";
const CONTINUE_COMMAND: &str = "merge.continue";
const ABORT_COMMAND: &str = "merge.abort";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MergeCommand {
    #[command(about = "Merge a revision into the current branch")]
    Start {
        #[arg(help = "Revision to merge", value_parser = crate::parse_text)]
        revision: String,
        #[arg(long, help = "Create a merge commit even when fast-forward is possible")]
        no_ff: bool,
        #[arg(short = 'm', help = "Use this merge commit message", value_parser = crate::parse_text)]
        message: Option<String>,
        #[arg(long, help = "Remove the merged local branch and its clean worktree")]
        cleanup: bool,
    },
    #[command(about = "Complete a merge after resolving conflicts")]
    Continue {
        #[arg(long, help = "Remove the merged local branch and its clean worktree")]
        cleanup: bool,
    },
    #[command(about = "Abort the merge and restore the previous state")]
    Abort,
}

pub async fn run(target: &Target, command: MergeCommand) -> Result<Output, Failure> {
    let (operation, command_name) = match command {
        MergeCommand::Start { revision, no_ff, message, cleanup } => {
            (MutationOperation::StartMerge { revision, no_ff, message, cleanup }, START_COMMAND)
        }
        MergeCommand::Continue { cleanup } => {
            (MutationOperation::ContinueMerge { cleanup }, CONTINUE_COMMAND)
        }
        MergeCommand::Abort => (MutationOperation::AbortMerge {}, ABORT_COMMAND),
    };
    let result = target.mutate(operation.clone()).await?;
    let outcome = validate_merge_result(&result, &operation, command_name)?;
    if matches!(outcome.status, MergeStatus::Conflicted) {
        if outcome.structurally_resolved_paths.is_empty() {
            return Err(Error::MergeConflict { head_oid: outcome.head_oid.clone() }.into());
        }
        return Ok(Output::new(command_name, &result, views::merge(outcome))?
            .with_exit_class(ErrorClass::Conflict));
    }
    Output::new(command_name, &result, views::merge(outcome))
}

pub fn validate_merge_result<'a>(
    result: &'a MutationResult,
    operation: &MutationOperation,
    command_name: &'static str,
) -> Result<&'a shared_types::MergeOutcome, Failure> {
    match (operation, result) {
        (MutationOperation::StartMerge { .. }, MutationResult::StartMerge(outcome))
        | (MutationOperation::ContinueMerge { .. }, MutationResult::ContinueMerge(outcome))
        | (MutationOperation::AbortMerge {}, MutationResult::AbortMerge(outcome)) => Ok(outcome),
        _ => Err(result_mismatch(command_name)),
    }
}
