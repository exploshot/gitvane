use super::git::warn_rewrite;
use crate::commands::insights;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Args;
use git_engine::current_author_signature;
use shared_errors::Error;
use shared_types::{CommitRequest, DestructiveOperation, MessageAvailability, MessageWarning};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "commit";
const MESSAGE_HELP: &str = "Commit message";
const AMEND_HELP: &str = "Amend HEAD instead of creating a new commit";
const NO_VERIFY_HELP: &str = "Skip pre-commit and commit-msg hooks";
const LINT_HELP: &str = "Show advisory commit-message warnings";
const AUTHOR_DATE_HELP: &str = "Override the author date";
const COMMITTER_DATE_HELP: &str = "Override the committer date";
const NO_IDENTITY: &str = "no commit identity is configured for this repository";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const INVALID_DATE_ENV: &str = "commit date environment value is not UTF-8";
const INVALID_IDENTITY_ENV: &str = "commit identity environment value is not UTF-8";
pub(super) const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
pub(super) const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";
const LINT_UNAVAILABLE: &str = "Commit-message guidance unavailable";
const SUBJECT_TOO_LONG: &str = "subject exceeds the repository length guideline";
const EXPECTED_CONVENTIONAL: &str = "repository usually uses conventional subjects";
const EXPECTED_TICKET_PREFIX: &str = "repository usually starts subjects with a ticket key";
const EXPECTED_TICKET_SUFFIX: &str = "repository usually ends subjects with a ticket key";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommitArgs {
    #[arg(short = 'm', long, value_name = "MESSAGE", help = MESSAGE_HELP, value_parser = parse_text)]
    pub message: String,
    #[arg(long, help = LINT_HELP)]
    pub lint: bool,
    #[arg(long, help = AMEND_HELP)]
    pub amend: bool,
    #[arg(long, help = views::REWRITE_CONFIRM_HELP)]
    pub yes: bool,
    #[arg(long, help = NO_VERIFY_HELP)]
    pub no_verify: bool,
    #[arg(long = "date", alias = "author-date", value_name = "DATE", help = AUTHOR_DATE_HELP, value_parser = parse_text)]
    pub author_date: Option<String>,
    #[arg(long, value_name = "DATE", help = COMMITTER_DATE_HELP, value_parser = parse_text)]
    pub committer_date: Option<String>,
}

pub async fn run(args: CommitArgs, target: &Target) -> Result<Output, Failure> {
    let (lint, lint_failure) = if args.lint {
        match insights::read(target, Some(args.message.clone())).await {
            Ok(report) if report.availability == MessageAvailability::Available => {
                (Some(report), None)
            }
            Ok(_) => (None, Some(LINT_UNAVAILABLE.to_owned())),
            Err(error) => (None, Some(format!("{LINT_UNAVAILABLE}: {}", error.message()))),
        }
    } else {
        (None, None)
    };
    let identity_result = target.read(ReadOperation::CommitIdentity {}).await?;
    expect_read!(&identity_result, CommitIdentity(identity), COMMAND);
    let identity = match identity {
        Some(identity) => identity.clone(),
        None => return Err(Error::Validation { reason: NO_IDENTITY.to_owned() }.into()),
    };
    let author = current_author_signature(
        identity_override(AUTHOR_NAME_ENV, identity.name)?,
        identity_override(AUTHOR_EMAIL_ENV, identity.email)?,
    )?;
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
    if amend {
        let head_oid = crate::commands::revision::resolve_revision(target, COMMAND, "HEAD").await?;
        warn_rewrite(
            target,
            DestructiveOperation::RewriteRange { upstream_oid: None, head_oid },
            args.yes,
        )
        .await?;
    }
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
    let mut text = String::new();
    if let Some(stdout) = &outcome.stdout {
        text.push_str(stdout);
    }
    text.push_str(&views::commit(amend, outcome));
    let mut output = Output::new(COMMAND, &result, text)?;
    if let Some(report) = lint
        && !report.warnings.is_empty()
    {
        let warning = format!(
            "Commit message: {}",
            report.warnings.iter().map(warning_text).collect::<Vec<_>>().join("; ")
        );
        output = output.with_warning(Some(warning.clone()));
        output.text.push_str(&format!("{warning}\n"));
    }
    if let Some(warning) = lint_failure {
        output = output.with_warning(Some(warning.clone()));
        output.text.push_str(&format!("{warning}\n"));
    }
    if let Some(stderr) = &outcome.stderr {
        output = output.with_stderr(stderr.clone());
    }
    Ok(output)
}

fn warning_text(warning: &MessageWarning) -> &'static str {
    match warning {
        MessageWarning::SubjectTooLong => SUBJECT_TOO_LONG,
        MessageWarning::ExpectedConventional => EXPECTED_CONVENTIONAL,
        MessageWarning::ExpectedTicketPrefix => EXPECTED_TICKET_PREFIX,
        MessageWarning::ExpectedTicketSuffix => EXPECTED_TICKET_SUFFIX,
    }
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

pub(super) fn identity_override(name: &str, configured: String) -> Result<String, Failure> {
    match std::env::var(name) {
        Ok(value) => Ok(value),
        Err(std::env::VarError::NotPresent) => Ok(configured),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::Validation { reason: format!("{name}: {INVALID_IDENTITY_ENV}") }.into())
        }
    }
}
