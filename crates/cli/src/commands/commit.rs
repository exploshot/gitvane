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
const NO_VERIFY_HELP: &str = "Skip pre-commit and commit-msg hooks";
const AUTHOR_DATE_HELP: &str = "Override the author date";
const COMMITTER_DATE_HELP: &str = "Override the committer date";
const NO_IDENTITY: &str = "no commit identity is configured for this repository";
const OFFSET_MINUTES: i32 = 0;
const TIMESTAMP_OPERATION: &str = "cli_commit_timestamp";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const INVALID_DATE_ENV: &str = "commit date environment value is not UTF-8";
const INVALID_IDENTITY_ENV: &str = "commit identity environment value is not UTF-8";
const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommitArgs {
    #[arg(short = 'm', long, value_name = "MESSAGE", help = MESSAGE_HELP, value_parser = parse_text)]
    pub message: String,
    #[arg(long, help = AMEND_HELP)]
    pub amend: bool,
    #[arg(long, help = NO_VERIFY_HELP)]
    pub no_verify: bool,
    #[arg(long = "date", alias = "author-date", value_name = "DATE", help = AUTHOR_DATE_HELP, value_parser = parse_text)]
    pub author_date: Option<String>,
    #[arg(long, value_name = "DATE", help = COMMITTER_DATE_HELP, value_parser = parse_text)]
    pub committer_date: Option<String>,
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
        name: identity_override(AUTHOR_NAME_ENV, identity.name)?,
        email: identity_override(AUTHOR_EMAIL_ENV, identity.email)?,
        timestamp,
        offset_minutes: OFFSET_MINUTES,
    };
    let request = CommitRequest {
        message: args.message,
        author,
        author_date: match args.author_date {
            Some(value) => Some(value),
            None => date_override(AUTHOR_DATE_ENV)?,
        },
        committer_date: match args.committer_date {
            Some(value) => Some(value),
            None => date_override(COMMITTER_DATE_ENV)?,
        },
        no_verify: args.no_verify,
    };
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
    let text = format!("{}{}", outcome.stdout, views::commit(amend, outcome));
    Ok(Output::new(COMMAND, &result, text)?.with_stderr(outcome.stderr.clone()))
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

fn date_override(name: &str) -> Result<Option<String>, Failure> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: format!("{name}: {INVALID_DATE_ENV}") }.into())
        }
    }
}

fn identity_override(name: &str, configured: String) -> Result<String, Failure> {
    match std::env::var(name) {
        Ok(value) => Ok(value),
        Err(std::env::VarError::NotPresent) => Ok(configured),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: format!("{name}: {INVALID_IDENTITY_ENV}") }.into())
        }
    }
}
