use crate::GlobalArgs;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views::sanitize;
use clap::Subcommand;
use shared_errors::{Error, ErrorClass};
use shared_types::repository_insights::{HistorySizeOutcome, HistorySizeUnavailable};
use shared_types::{MessageAvailability, MessageInsights, MessageUnavailableReason};
use std::time::{Duration, Instant};
use workspace_runtime::message_insights::SAMPLE_LIMIT;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::history::RefSelection;

const COMMAND: &str = "insights.messages";
const INDEX_WAIT: Duration = Duration::from_secs(3);
const INDEX_POLL: Duration = Duration::from_millis(50);
const UNAVAILABLE_TEXT: &str = "Commit-message guidance unavailable.\n";
const INDEXING_TEXT: &str = "Indexing: commit-message guidance unavailable.\n";
const NO_HISTORY_TEXT: &str = "No history: commit-message guidance unavailable.\n";
const SIZE_COMMAND: &str = "insights.size";
const SIZE_TITLE: &str = "Largest history blobs";
const SIZE_UNAVAILABLE: &str = "History size audit is unavailable.\n";
const SIZE_ESTIMATE: &str = "Estimated recoverable bytes for listed unique blobs: ";
const HEAD_STATE: &str = "HEAD";
const RETAINED_STATE: &str = "retained at HEAD under another path";
const HISTORICAL_STATE: &str = "history";

#[derive(Clone, Copy)]
pub enum InsightsKind {
    Messages,
    Size,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Show repository commit-message conventions and staged-path suggestions")]
    Messages,
    #[command(about = "List the largest blobs reachable in repository history")]
    Size {
        #[command(flatten)]
        refs: RefSelection,
    },
}

impl InsightsCommand {
    pub fn kind(&self) -> InsightsKind {
        match self {
            Self::Messages => InsightsKind::Messages,
            Self::Size { .. } => InsightsKind::Size,
        }
    }
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Messages => render(read(target, None).await?),
        InsightsCommand::Size { refs } => {
            let result =
                match target.read(ReadOperation::HistorySize { scope: refs.into_scope() }).await {
                    Ok(result) => result,
                    Err(error) if unavailable_read(&error) => {
                        return unavailable(if matches!(target, Target::Remote(_)) {
                            HistorySizeUnavailable::RemoteSession
                        } else {
                            HistorySizeUnavailable::Repository
                        });
                    }
                    Err(error) => return Err(error),
                };
            let ReadResult::HistorySize(outcome) = result else {
                return Err(result_mismatch(SIZE_COMMAND));
            };
            output(&outcome)
        }
    }
}

pub fn unavailable_open(
    error: &Failure,
    global: &GlobalArgs,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    if matches!(kind, InsightsKind::Size) {
        return unavailable(size_unavailable_reason(error, global));
    }
    let report = if error.class() == ErrorClass::InvalidInput && global.repo.is_some() {
        MessageInsights::unavailable(MessageUnavailableReason::Repository)
    } else if error.class() == ErrorClass::InvalidInput && global.remote.is_some() {
        MessageInsights::unavailable(MessageUnavailableReason::RemoteSession)
    } else {
        unavailable_message_insights(error)
    };
    render(report)
}

pub fn unavailable_close(
    error: shared_errors::Error,
    global: &GlobalArgs,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    let failure = Failure::Local(error);
    match kind {
        InsightsKind::Messages => render(unavailable_message_insights(&failure)),
        InsightsKind::Size => unavailable(size_unavailable_reason(&failure, global)),
    }
}

fn size_unavailable_reason(error: &Failure, global: &GlobalArgs) -> HistorySizeUnavailable {
    if global.remote.is_some() || error.class() == ErrorClass::Transport {
        HistorySizeUnavailable::RemoteSession
    } else {
        HistorySizeUnavailable::Repository
    }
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

fn unavailable_read(error: &Failure) -> bool {
    matches!(error.class(), ErrorClass::NotFound | ErrorClass::Unavailable | ErrorClass::Transport)
        || matches!(
            error,
            Failure::Local(
                Error::Repo { .. } | Error::Git { .. } | Error::RepositoryNotInSession { .. }
            )
        )
}

pub fn unavailable(reason: HistorySizeUnavailable) -> Result<Output, Failure> {
    output(&HistorySizeOutcome::Unavailable { reason })
}

fn output(outcome: &HistorySizeOutcome) -> Result<Output, Failure> {
    let text = match outcome {
        HistorySizeOutcome::Unavailable { .. } => SIZE_UNAVAILABLE.to_owned(),
        HistorySizeOutcome::Ready(report) => {
            let mut text = format!("{SIZE_TITLE}\n");
            for blob in &report.blobs {
                text.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\n",
                    blob.size_bytes,
                    sanitize(&blob.path),
                    blob.first_commit,
                    blob.last_commit,
                    if blob.at_head {
                        HEAD_STATE
                    } else if blob.retained_at_head {
                        RETAINED_STATE
                    } else {
                        HISTORICAL_STATE
                    },
                ));
            }
            text.push_str(&format!("{SIZE_ESTIMATE}{}\n", report.estimated_reclaimable_bytes));
            text
        }
    };
    Output::new(SIZE_COMMAND, outcome, text)
}
