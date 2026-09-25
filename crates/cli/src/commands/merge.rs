use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const COMMAND: &str = "merge";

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
    let operation = match command {
        MergeCommand::Start { revision, no_ff, message } => {
            MutationOperation::StartMerge { revision, no_ff, message }
        }
        MergeCommand::Continue => MutationOperation::ContinueMerge {},
        MergeCommand::Abort => MutationOperation::AbortMerge {},
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::StartMerge(outcome)
        | MutationResult::ContinueMerge(outcome)
        | MutationResult::AbortMerge(outcome) => outcome,
        _ => return Err(result_mismatch(COMMAND)),
    };
    Output::new(COMMAND, &result, views::merge(outcome))
}
