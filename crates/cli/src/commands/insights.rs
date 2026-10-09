use crate::GlobalArgs;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use clap::Subcommand;
use shared_errors::ErrorClass;
use shared_types::{MessageAvailability, MessageInsights, MessageUnavailableReason};
use std::time::{Duration, Instant};
use workspace_runtime::message_insights::SAMPLE_LIMIT;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "insights.messages";
const INDEX_WAIT: Duration = Duration::from_secs(3);
const INDEX_POLL: Duration = Duration::from_millis(50);
const UNAVAILABLE_TEXT: &str = "Commit-message guidance unavailable.\n";
const INDEXING_TEXT: &str = "Indexing: commit-message guidance unavailable.\n";
const NO_HISTORY_TEXT: &str = "No history: commit-message guidance unavailable.\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Show repository commit-message conventions and staged-path suggestions")]
    Messages,
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Messages => render(read(target, None).await?),
    }
}

pub fn unavailable_open(error: &Failure, global: &GlobalArgs) -> Result<Output, Failure> {
    let report = if error.class() == ErrorClass::InvalidInput && global.repo.is_some() {
        MessageInsights::unavailable(MessageUnavailableReason::Repository)
    } else if error.class() == ErrorClass::InvalidInput && global.remote.is_some() {
        MessageInsights::unavailable(MessageUnavailableReason::RemoteSession)
    } else {
        unavailable_message_insights(error)
    };
    render(report)
}

pub fn unavailable_close(error: shared_errors::Error) -> Result<Output, Failure> {
    render(unavailable_message_insights(&Failure::Local(error)))
}

fn render(report: MessageInsights) -> Result<Output, Failure> {
    let text = match report.availability {
        MessageAvailability::Unavailable => UNAVAILABLE_TEXT.to_owned(),
        MessageAvailability::Indexing => INDEXING_TEXT.to_owned(),
        MessageAvailability::NoHistory => NO_HISTORY_TEXT.to_owned(),
        MessageAvailability::Available => format!(
            "Sampled {} commits; {}% conventional; subject limit {:?}; type {:?}; scope {:?}\n",
            report.sampled_commits,
            report.conventional_percent,
            report.subject_limit,
            report.suggested_type,
            report.suggested_scope,
        ),
    };
    Output::new(COMMAND, &report, text)
}

pub async fn read(target: &Target, message: Option<String>) -> Result<MessageInsights, Failure> {
    let deadline = Instant::now() + INDEX_WAIT;
    loop {
        let result =
            match target.read(ReadOperation::MessageInsights { message: message.clone() }).await {
                Ok(result) => result,
                Err(error) => return Ok(unavailable_message_insights(&error)),
            };
        let ReadResult::MessageInsights(report) = result else {
            return Err(result_mismatch(COMMAND));
        };
        if report.history_complete
            || report.sampled_commits >= SAMPLE_LIMIT as usize
            || Instant::now() >= deadline
        {
            return Ok(report);
        }
        tokio::time::sleep(INDEX_POLL).await;
    }
}

pub fn unavailable_message_insights(error: &Failure) -> MessageInsights {
    let reason = match error.code() {
        "repository_not_found"
        | "repository_path_unavailable"
        | "repository_not_in_session"
        | "repo" => MessageUnavailableReason::Repository,
        "worktree" | "worktree_not_a_working_tree" => MessageUnavailableReason::Worktree,
        _ if matches!(error.class(), ErrorClass::Transport | ErrorClass::Busy) => {
            MessageUnavailableReason::RemoteSession
        }
        _ => MessageUnavailableReason::ReadFailure,
    };
    MessageInsights::unavailable(reason)
}
