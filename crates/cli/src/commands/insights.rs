use clap::Subcommand;
use shared_errors::{Error, ErrorClass};
use shared_types::repository_insights::{HistorySizeOutcome, HistorySizeUnavailable};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::history::RefSelection;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views::sanitize;

const SIZE_COMMAND: &str = "insights.size";
const SIZE_TITLE: &str = "Largest history blobs";
const SIZE_UNAVAILABLE: &str = "History size audit is unavailable.\n";
const SIZE_ESTIMATE: &str = "Estimated recoverable bytes for listed unique blobs: ";
const HEAD_STATE: &str = "HEAD";
const HISTORICAL_STATE: &str = "history";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "List the largest blobs reachable in repository history")]
    Size {
        #[command(flatten)]
        refs: RefSelection,
    },
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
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
                    if blob.at_head { HEAD_STATE } else { HISTORICAL_STATE },
                ));
            }
            text.push_str(&format!("{SIZE_ESTIMATE}{}\n", report.estimated_reclaimable_bytes));
            text
        }
    };
    Output::new(SIZE_COMMAND, outcome, text)
}
