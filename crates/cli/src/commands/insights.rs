use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use shared_errors::Error;
use shared_types::repository_insights::{CouplingReport, CouplingUnavailableReason};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;

const HOTSPOTS_COMMAND: &str = "insights.hotspots";
const COUPLING_COMMAND: &str = "insights.coupling";
const COUPLING_ABOUT: &str = "Show files that usually change with a repository path";
const COUPLING_READY: &str = "Coupling based on recent commits";
const COUPLING_UNAVAILABLE: &str = "Coupling unavailable";
const PERCENT_SCALE: f64 = 100.0;
const DEFAULT_WINDOW_SECONDS: i64 = 90 * 24 * 60 * 60;
const SECONDS_OUT_OF_RANGE: &str = "current time is outside the hotspot window range";
const UNAVAILABLE_PREFIX: &str = "Unavailable: ";
const INDEX_BUILDING_TEXT: &str = "Repository history is indexing. Retry shortly.\n";
const SNAPSHOT_REPLACED_TEXT: &str = "Repository history changed. Retry shortly.\n";
const INVALID_COUPLING_COUNTS: &str = "coupling relation has invalid counts";
const REMOTE_CONNECTION_CLOSED: &str = "remote connection closed";

pub fn unavailable(reason: String) -> Result<Output, Failure> {
    present(FileHotspots::Unavailable { reason })
}

pub fn unavailable_for(command: &InsightsCommand, error: Failure) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { .. } => unavailable(error.message()),
        InsightsCommand::Coupling { .. } => match error {
            Failure::Local(Error::RepositoryPathUnavailable { .. }) => coupling_unavailable(),
            error => Err(error),
        },
    }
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
        (Ok(output), Err(error)) if output.command == COUPLING_COMMAND => Err(error.into()),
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
    #[command(about = COUPLING_ABOUT)]
    Coupling {
        #[arg(value_name = "PATH", value_parser = crate::parse_text, help = "Repository path to inspect for coupled changes")]
        path: String,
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
            let result =
                match target.indexed_read(ReadOperation::CurrentFileHotspots { since }, None).await
                {
                    Ok(result) => result,
                    Err(error) => return unavailable(error.message()),
                };
            let ReadResult::FileHotspots(hotspots) = result else {
                return Err(result_mismatch(HOTSPOTS_COMMAND));
            };
            present(hotspots)
        }
        InsightsCommand::Coupling { path } => coupling(path, target).await,
    }
}

async fn coupling(path: String, target: &Target) -> Result<Output, Failure> {
    let path = target.path_argument(&path)?;
    let result = target.read(ReadOperation::Coupling { paths: vec![path.clone()] }).await;
    present_coupling(result, &path)
}

pub fn present_coupling(
    result: Result<ReadResult, Failure>,
    path: &str,
) -> Result<Output, Failure> {
    let result = match result {
        Ok(result) => result,
        Err(error) => return unavailable_for_coupling(error),
    };
    let report = result.coupling_report(&[path.to_owned()])?;
    let text = match &report {
        CouplingReport::Unavailable { .. } => COUPLING_UNAVAILABLE.to_owned(),
        CouplingReport::Ready { unobserved_paths, .. }
            if unobserved_paths.iter().any(|unobserved| unobserved == path) =>
        {
            COUPLING_UNAVAILABLE.to_owned()
        }
        CouplingReport::Ready { relations, .. } => {
            let mut lines = vec![COUPLING_READY.to_owned()];
            for relation in relations {
                let score = workspace_runtime::repository_insights::relation_score(
                    relation.support,
                    relation.path_commits,
                )
                .ok_or_else(|| Error::Validation { reason: INVALID_COUPLING_COUNTS.to_owned() })?;
                lines.push(format!(
                    "{}: {:.0}% ({} shared / {} path commits)",
                    relation.companion,
                    score * PERCENT_SCALE,
                    relation.support,
                    relation.path_commits,
                ));
            }
            lines.join("\n")
        }
    };
    Output::new(COUPLING_COMMAND, &report, format!("{text}\n"))
}

fn unavailable_for_coupling(error: Failure) -> Result<Output, Failure> {
    match error {
        Failure::Local(Error::RepositoryPathUnavailable { .. })
        | Failure::Remote { code: "repository_path_unavailable", .. } => coupling_unavailable(),
        Failure::Local(Error::RemoteTransport { reason: REMOTE_CONNECTION_CLOSED }) => {
            coupling_unavailable()
        }
        error => Err(error),
    }
}

fn coupling_unavailable() -> Result<Output, Failure> {
    let report = CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository };
    Output::new(COUPLING_COMMAND, &report, format!("{COUPLING_UNAVAILABLE}\n"))
}
