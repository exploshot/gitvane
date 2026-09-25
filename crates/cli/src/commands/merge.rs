use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use shared_errors::Error;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const COMMAND: &str = "merge";
const INVALID_ARGUMENTS: &str = "merge continue and abort do not accept merge options";
const REVISION_REQUIRED: &str = "merge requires a revision, continue, or abort";

pub async fn run(
    target: &Target,
    revision: Option<String>,
    no_ff: bool,
    message: Option<String>,
) -> Result<Output, Failure> {
    let operation = match revision.as_deref() {
        Some("continue") if !no_ff && message.is_none() => MutationOperation::ContinueMerge {},
        Some("abort") if !no_ff && message.is_none() => MutationOperation::AbortMerge {},
        Some("continue" | "abort") => {
            return Err(Error::Validation { reason: INVALID_ARGUMENTS.to_owned() }.into());
        }
        Some(revision) => {
            MutationOperation::StartMerge { revision: revision.to_owned(), no_ff, message }
        }
        None => return Err(Error::Validation { reason: REVISION_REQUIRED.to_owned() }.into()),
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
