use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::MergeStatus;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const START_COMMAND: &str = "merge.start";
const CONTINUE_COMMAND: &str = "merge.continue";
const ABORT_COMMAND: &str = "merge.abort";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum MergeCommand {
    Start {
        #[arg(value_parser = crate::parse_text)]
        revision: String,
        #[arg(long)]
        no_ff: bool,
        #[arg(short = 'm', value_parser = crate::parse_text)]
        message: Option<String>,
    },
    Continue,
    Abort,
}

pub async fn run(target: &Target, command: MergeCommand) -> Result<Output, Failure> {
    let (operation, command_name) = match command {
        MergeCommand::Start { revision, no_ff, message } => {
            (MutationOperation::StartMerge { revision, no_ff, message }, START_COMMAND)
        }
        MergeCommand::Continue => (MutationOperation::ContinueMerge {}, CONTINUE_COMMAND),
        MergeCommand::Abort => (MutationOperation::AbortMerge {}, ABORT_COMMAND),
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::StartMerge(outcome)
        | MutationResult::ContinueMerge(outcome)
        | MutationResult::AbortMerge(outcome) => outcome,
        _ => return Err(result_mismatch(command_name)),
    };
    if matches!(outcome.status, MergeStatus::Conflicted) {
        return Err(Error::MergeConflict { head_oid: outcome.head_oid.clone() }.into());
    }
    Output::new(command_name, &result, views::merge(outcome))
}
