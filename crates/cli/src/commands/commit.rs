use crate::parse_text;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use shared_errors::Error;
use shared_types::{CommitRequest, Signature};
use std::time::{SystemTime, UNIX_EPOCH};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "commit";
const MESSAGE_HELP: &str = "Commit message";
const AMEND_HELP: &str = "Amend HEAD instead of creating a new commit";
const NO_IDENTITY: &str = "no commit identity is configured for this repository";
const OFFSET_MINUTES: i32 = 0;
const TIMESTAMP_OPERATION: &str = "cli_commit_timestamp";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommitArgs {
    #[arg(short = 'm', long, value_name = "MESSAGE", help = MESSAGE_HELP, value_parser = parse_text)]
    pub message: String,
    #[arg(long, help = AMEND_HELP)]
    pub amend: bool,
}

pub async fn run(args: CommitArgs, target: &Target) -> Result<Output, Failure> {
    let identity_result = target.read(ReadOperation::CommitIdentity {}).await?;
    let ReadResult::CommitIdentity(identity) = &identity_result else {
        return Err(result_mismatch(COMMAND));
    };
    let identity = match identity {
        Some(identity) => identity.clone(),
        None => return Err(Error::Validation { reason: NO_IDENTITY.to_owned() }.into()),
    };
    let timestamp = current_timestamp()?;
    let author = Signature {
        name: identity.name,
        email: identity.email,
        timestamp,
        offset_minutes: OFFSET_MINUTES,
    };
    let request = CommitRequest { message: args.message, author };
    let amend = args.amend;
    let operation = if amend {
        MutationOperation::AmendCommit { request }
    } else {
        MutationOperation::CreateCommit { request }
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::CreateCommit(outcome) | MutationResult::AmendCommit(outcome) => outcome,
        _ => return Err(result_mismatch(COMMAND)),
    };
    let text = views::commit(amend, outcome);
    Output::new(COMMAND, &result, text)
}

fn current_timestamp() -> Result<i64, Failure> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error| Error::Repo {
        operation: TIMESTAMP_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    let seconds = i64::try_from(elapsed.as_secs()).map_err(|error| Error::Repo {
        operation: TIMESTAMP_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    Ok(seconds)
}
