use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args};
use shared_errors::Error;
use shared_types::CheckoutRequest;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const COMMAND: &str = "checkout";
const REVISION_HELP: &str = "Branch or revision to check out";
const COMMIT_HELP: &str = "Exact commit OID to check out with detached HEAD";
const EDIT_HELP: &str =
    "Work on this commit itself instead of a new one on top; Jujutsu repositories only";
const TARGET_REQUIRED: &str = "checkout requires a revision, --commit or --edit";

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(ArgGroup::new("checkout_target").required(true).multiple(false).args(["revision", "commit", "edit"])))]
pub struct CheckoutArgs {
    #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: Option<String>,
    #[arg(long, value_name = "OID", help = COMMIT_HELP, value_parser = crate::parse_text)]
    pub commit: Option<String>,
    #[arg(long, value_name = "REVISION", help = EDIT_HELP, value_parser = crate::parse_text)]
    pub edit: Option<String>,
}

pub async fn run(target: &Target, args: CheckoutArgs) -> Result<Output, Failure> {
    let operation = match (args.revision, args.commit, args.edit) {
        (None, None, Some(revision)) => MutationOperation::EditCommit { revision },
        (Some(revision), None, None) => {
            MutationOperation::Checkout { request: CheckoutRequest { target: revision } }
        }
        (None, Some(commit_oid), None) => MutationOperation::CheckoutCommit { commit_oid },
        _ => return Err(Error::Validation { reason: TARGET_REQUIRED.to_owned() }.into()),
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::Checkout(outcome)
        | MutationResult::CheckoutCommit(outcome)
        | MutationResult::EditCommit(outcome) => outcome,
        _ => return Err(result_mismatch(COMMAND)),
    };
    Output::new(COMMAND, &result, views::checkout(outcome))
}
