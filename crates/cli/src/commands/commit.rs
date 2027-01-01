use super::git::warn_rewrite;
use crate::commands::insights;
use crate::copy;
use crate::parse_text;
use crate::reply::{Failure, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::{Args, ValueEnum};
use engine_git::{InProgressOperations, current_author_signature};
use shared_errors::Error;
use shared_types::commit_suggestion::CommitSuggestionHintKind;
use shared_types::{
    AmendedAuthor, CommitIdentity, CommitRequest, DestructiveOperation, MessageAvailability,
    MessageWarning,
};
use texts::Text;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;

pub(super) const COMMAND: &str = "commit";
const HEAD: &str = "HEAD";
const WORKING_COPY: &str = "@";
const MESSAGE_HELP: &str =
    "Commit message; required unless --amend, which keeps the old one, or --suggest";
const AMEND_HELP: &str = "Amend HEAD instead of creating a new commit; in a Jujutsu repository, describe the current commit (@)";
const AUTHOR_HELP: &str = "Write the commit with this author, as Name <mail>";
const RESET_AUTHOR_HELP: &str = "Take over the author: your own identity and the time of now";
const AUTHOR_FORM: &str = "write the author as Name <mail>";
const NO_VERIFY_HELP: &str = "Skip pre-commit and commit-msg hooks";
const LINT_HELP: &str = "Show advisory commit-message warnings";
const UNFINISHED_LEAD: &str = "an operation is in progress; finish it with ";
const CONTINUE_REBASE: &str = "gv rebase continue";
const CONTINUE_CHERRY_PICK: &str = "gv cherry-pick --continue";
const CONTINUE_REVERT: &str = "gv revert --continue";
const CONTINUE_MERGE: &str = "gv merge continue";
const AUTHOR_DATE_HELP: &str = "Override the author date";
const COMMITTER_DATE_HELP: &str = "Override the committer date";
pub(super) const NO_IDENTITY: &str = "no commit identity is configured for this repository; set it with \
    `gv config set user.name \"Your Name\"` and `gv config set user.email you@example.com`";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const INVALID_DATE_ENV: &str = "commit date environment value is not UTF-8";
const INVALID_IDENTITY_ENV: &str = "commit identity environment value is not UTF-8";
pub(super) const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
pub(super) const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";
pub(super) const MESSAGE_REQUIRED: &str =
    "--message is required unless --amend or --suggest is given";
const SUGGEST_HELP: &str = "Suggest a commit message from the staged change; a person must confirm it in a terminal before it is committed, --yes never does. Never offered to agents";
const SUGGEST_HINT_HELP: &str = "Typed text to guide the suggestion; requires --suggest";
const SUGGEST_AGAIN_HELP: &str = "Ask again, shorter or with more detail; requires --suggest";
const SUGGEST_PREVIOUS_HELP: &str = "The last printed suggestion (title, a blank line, then an optional body); required with --suggest-again";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SuggestAgainArg {
    Again,
    Shorter,
    MoreDetail,
}

impl From<SuggestAgainArg> for CommitSuggestionHintKind {
    fn from(value: SuggestAgainArg) -> Self {
        match value {
            SuggestAgainArg::Again => Self::Again,
            SuggestAgainArg::Shorter => Self::Shorter,
            SuggestAgainArg::MoreDetail => Self::MoreDetail,
        }
    }
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CommitArgs {
    #[arg(short = 'm', long, value_name = "MESSAGE", help = MESSAGE_HELP, value_parser = parse_text, required_unless_present_any = ["suggest", "amend"], conflicts_with = "suggest")]
    pub message: Option<String>,
    #[arg(long, help = LINT_HELP, requires = "message", conflicts_with = "suggest")]
    pub lint: bool,
    #[arg(long, help = AMEND_HELP)]
    pub amend: bool,
    #[arg(long, value_name = "AUTHOR", help = AUTHOR_HELP, value_parser = parse_author)]
    pub author: Option<CommitIdentity>,
    #[arg(long, help = RESET_AUTHOR_HELP, requires = "amend", conflicts_with = "author")]
    pub reset_author: bool,
    #[arg(long, help = views::REWRITE_CONFIRM_HELP)]
    pub yes: bool,
    #[arg(long, help = NO_VERIFY_HELP)]
    pub no_verify: bool,
    #[arg(long = "date", alias = "author-date", value_name = "DATE", help = AUTHOR_DATE_HELP, value_parser = parse_text)]
    pub author_date: Option<String>,
    #[arg(long, value_name = "DATE", help = COMMITTER_DATE_HELP, value_parser = parse_text)]
    pub committer_date: Option<String>,
    #[arg(long, help = SUGGEST_HELP)]
    pub suggest: bool,
    #[arg(long, value_name = "TEXT", help = SUGGEST_HINT_HELP, requires = "suggest", value_parser = parse_text)]
    pub suggest_hint: Option<String>,
    #[arg(long, value_enum, help = SUGGEST_AGAIN_HELP, requires = "suggest")]
    pub suggest_again: Option<SuggestAgainArg>,
    #[arg(
        long,
        value_name = "TEXT",
        help = SUGGEST_PREVIOUS_HELP,
        requires = "suggest",
        required_if_eq_any = [
            ("suggest_again", "again"),
            ("suggest_again", "shorter"),
            ("suggest_again", "more-detail"),
        ],
        value_parser = parse_text,
    )]
    pub suggest_previous: Option<String>,
}

fn parse_author(value: &str) -> Result<CommitIdentity, String> {
    let parts = value.trim().strip_suffix('>').and_then(|rest| rest.split_once('<'));
    match parts.map(|(name, email)| (name.trim(), email.trim())) {
        Some((name, email)) if !name.is_empty() && !email.is_empty() => {
            Ok(CommitIdentity { name: name.to_owned(), email: email.to_owned() })
        }
        _ => Err(AUTHOR_FORM.to_owned()),
    }
}

pub(crate) async fn configured_identity(
    target: &Target,
    command: &'static str,
) -> Result<CommitIdentity, Failure> {
    let result = target.read(ReadOperation::CommitIdentity {}).await?;
    expect_read!(result, CommitIdentity(identity), command);
    identity.ok_or_else(|| Error::Validation { reason: NO_IDENTITY.to_owned() }.into())
}

pub(crate) async fn confirm_rewrite(
    target: &Target,
    command: &'static str,
    args: &CommitArgs,
) -> Result<(), Failure> {
    if !args.amend {
        return Ok(());
    }
    let status = target.read(ReadOperation::Status {}).await?;
    expect_read!(status, Status(status), command);
    let rewritten = if status.jujutsu { WORKING_COPY } else { HEAD };
    let head_oid = crate::commands::revision::resolve_revision(target, command, rewritten).await?;
    let operation = DestructiveOperation::RewriteRange { upstream_oid: None, head_oid };
    warn_rewrite(target, operation, args.yes).await
}

pub(crate) async fn create(
    target: &Target,
    command: &'static str,
    args: CommitArgs,
    identity: CommitIdentity,
    message: String,
) -> Result<Output, Failure> {
    let amended_author = match (&args.author, args.reset_author) {
        (Some(_), _) => AmendedAuthor::Named,
        (None, true) => AmendedAuthor::Reset,
        (None, false) => AmendedAuthor::Kept,
    };
    let (name, email) = match args.author {
        Some(named) => (named.name, named.email),
        None => (
            identity_override(AUTHOR_NAME_ENV, identity.name)?,
            identity_override(AUTHOR_EMAIL_ENV, identity.email)?,
        ),
    };
    let author = current_author_signature(name, email)?;
    let request = CommitRequest {
        message,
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
    refuse_unfinished(target, command).await?;
    let amend = args.amend;
    let operation = if amend {
        MutationOperation::AmendCommit { request, author: amended_author }
    } else {
        MutationOperation::CreateCommit { request }
    };
    let result = target.mutate(operation).await?;
    let outcome = match &result {
        MutationResult::CreateCommit(outcome) | MutationResult::AmendCommit(outcome) => outcome,
        _ => return Err(result_mismatch(command)),
    };
    let mut text = String::new();
    if let Some(stdout) = &outcome.stdout {
        text.push_str(stdout);
    }
    text.push_str(&views::commit(amend, outcome));
    let mut output = Output::new(command, &result, text)?;
    if let Some(stderr) = &outcome.stderr {
        output = output.with_stderr(stderr.clone());
    }
    Ok(output)
}

async fn refuse_unfinished(target: &Target, command: &'static str) -> Result<(), Failure> {
    let progress = target.read(ReadOperation::InProgressOperations {}).await?;
    expect_read!(progress, InProgressOperations(progress), command);
    let InProgressOperations { merging, rebasing, cherry_picking, reverting, open_sequence } =
        progress;
    if open_sequence.is_some() {
        return Ok(());
    }
    let next = [
        (rebasing, CONTINUE_REBASE),
        (cherry_picking, CONTINUE_CHERRY_PICK),
        (reverting, CONTINUE_REVERT),
        (merging, CONTINUE_MERGE),
    ];
    match next.into_iter().find(|(unfinished, _)| *unfinished) {
        Some((_, next)) => {
            Err(Error::Validation { reason: format!("{UNFINISHED_LEAD}`{next}`") }.into())
        }
        None => Ok(()),
    }
}

pub async fn run(mut args: CommitArgs, target: &Target) -> Result<Output, Failure> {
    if args.suggest {
        return Box::pin(super::commit_suggest::run(target, args)).await;
    }
    let message = match args.message.take() {
        Some(message) => message,
        None if args.amend => String::new(),
        None => return Err(Error::Validation { reason: MESSAGE_REQUIRED.to_owned() }.into()),
    };
    let (lint, lint_failure) = if args.lint {
        match insights::read(target, Some(message.clone())).await {
            Ok(report) if report.availability == MessageAvailability::Available => {
                (Some(report), None)
            }
            Ok(_) => (None, Some(copy::COMMIT_LINT_UNAVAILABLE.to_owned())),
            Err(error) => {
                let failure = format!("{}: {}", copy::COMMIT_LINT_UNAVAILABLE, error.message());
                (None, Some(failure))
            }
        }
    } else {
        (None, None)
    };
    let identity = configured_identity(target, COMMAND).await?;
    confirm_rewrite(target, COMMAND, &args).await?;
    let mut output = create(target, COMMAND, args, identity, message).await?;
    if let Some(report) = lint
        && !report.warnings.is_empty()
    {
        let warning = copy::commit_message_warnings(
            report
                .warnings
                .iter()
                .map(|warning| warning_text(warning).as_str())
                .collect::<Vec<_>>()
                .join("; "),
        );
        output = output.with_warning(Some(warning.clone()));
        output.text.push_str(&format!("{warning}\n"));
    }
    if let Some(warning) = lint_failure {
        output = output.with_warning(Some(warning.clone()));
        output.text.push_str(&format!("{warning}\n"));
    }
    Ok(output)
}

fn warning_text(warning: &MessageWarning) -> Text {
    match warning {
        MessageWarning::SubjectTooLong => copy::COMMIT_SUBJECT_TOO_LONG,
        MessageWarning::ExpectedConventional => copy::COMMIT_EXPECTED_CONVENTIONAL,
        MessageWarning::ExpectedTicketPrefix => copy::COMMIT_EXPECTED_TICKET_PREFIX,
        MessageWarning::ExpectedTicketSuffix => copy::COMMIT_EXPECTED_TICKET_SUFFIX,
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
