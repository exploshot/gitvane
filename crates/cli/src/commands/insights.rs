use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use shared_errors::Error;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;

const HOTSPOTS_COMMAND: &str = "insights.hotspots";
const DEFAULT_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
const SECONDS_OUT_OF_RANGE: &str = "current time is outside the hotspot window range";
const UNAVAILABLE_PREFIX: &str = "Unavailable: ";
const INDEX_BUILDING_TEXT: &str = "Repository history is indexing. Retry shortly.\n";
const SNAPSHOT_REPLACED_TEXT: &str = "Repository history changed. Retry shortly.\n";

pub fn unavailable(reason: String) -> Result<Output, Failure> {
    present(FileHotspots::Unavailable { reason })
}

pub fn present(hotspots: FileHotspots) -> Result<Output, Failure> {
    let text = match &hotspots {
        FileHotspots::Available { files, .. } => files
            .iter()
            .map(|file| {
                format!(
                    "{}\t+{}\t-{}\t{} commits\t{}\n",
                    file.path, file.insertions, file.deletions, file.commit_count, file.last_touch
                )
            })
            .collect(),
        FileHotspots::Unavailable { reason } => format!("{UNAVAILABLE_PREFIX}{reason}\n"),
        FileHotspots::IndexBuilding => INDEX_BUILDING_TEXT.to_owned(),
        FileHotspots::SnapshotReplaced => SNAPSHOT_REPLACED_TEXT.to_owned(),
    };
    Output::new(HOTSPOTS_COMMAND, &hotspots, text)
}

pub fn settle(
    outcome: Result<Output, Failure>,
    released: Result<(), Error>,
) -> Result<Output, Failure> {
    match (outcome, released) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => unavailable(error.to_string()),
        (Err(error), released) => Failure::settle(Err(error), released),
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Rank file churn in indexed repository history")]
    Hotspots {
        #[arg(long, help = "Include commits since this Unix timestamp in seconds")]
        since: Option<i64>,
    },
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { since } => {
            let since = match since {
                Some(since) => since,
                None => {
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
                        Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() }
                    })?;
                    let seconds = i64::try_from(now.as_secs()).map_err(|_| Error::Validation {
                        reason: SECONDS_OUT_OF_RANGE.to_owned(),
                    })?;
                    seconds.checked_sub(DEFAULT_WINDOW_SECONDS).ok_or_else(|| {
                        Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() }
                    })?
                }
            };
            let result = match target
                .indexed_read(
                    ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
                    None,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable(error.message()),
            };
            let ReadResult::CommitIndexStatus(status) = result else {
                return Err(result_mismatch(HOTSPOTS_COMMAND));
            };
            let result = match target
                .indexed_read(
                    ReadOperation::FileHotspots { snapshot: status.snapshot, since },
                    None,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable(error.message()),
            };
            let ReadResult::FileHotspots(hotspots) = result else {
                return Err(result_mismatch(HOTSPOTS_COMMAND));
            };
            present(hotspots)
        }
    }
}
