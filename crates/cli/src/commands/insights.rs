use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::{CouplingReport, CouplingUnavailableReason, OwnershipGaps};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::data_dir;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;

const HOTSPOTS_COMMAND: &str = "insights.hotspots";
const OWNERS_COMMAND: &str = "insights.owners";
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
const NO_OWNER_GAPS_TEXT: &str = "No uncovered hotspot files.\n";
const UNKNOWN_INSIGHTS_COMMAND: &str = "unknown repository insights command";
const REPOSITORY_NOT_FOUND_CODE: &str = "repository_not_found";
const REPOSITORY_PATH_UNAVAILABLE_CODE: &str = "repository_path_unavailable";
const REPOSITORY_NOT_IN_SESSION_CODE: &str = "repository_not_in_session";
const PROVIDER_REPOSITORY_NOT_ADMITTED_CODE: &str = "provider_repository_not_admitted";
const INVALID_COUPLING_COUNTS: &str = "coupling relation has invalid counts";

pub fn unavailable(reason: String) -> Result<Output, Failure> {
    present(FileHotspots::Unavailable { reason })
}

fn unavailable_for(command: &str, error: Failure) -> Result<Output, Failure> {
    let code = error.code();
    if code != REPOSITORY_NOT_FOUND_CODE
        && code != REPOSITORY_PATH_UNAVAILABLE_CODE
        && code != REPOSITORY_NOT_IN_SESSION_CODE
        && code != PROVIDER_REPOSITORY_NOT_ADMITTED_CODE
    {
        return Err(error);
    }
    let reason = error.message();
    match command {
        OWNERS_COMMAND => present_owners(OwnershipGaps::RepositoryUnavailable { reason }),
        HOTSPOTS_COMMAND => unavailable(reason),
        _ => Err(Error::Validation { reason: UNKNOWN_INSIGHTS_COMMAND.to_owned() }.into()),
    }
}

pub fn unavailable_command(command: &InsightsCommand, error: Failure) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Coupling { .. } => unavailable_for_coupling(error),
        _ => unavailable_for(command.name(), error),
    }
}

pub fn present_owners(gaps: OwnershipGaps) -> Result<Output, Failure> {
    let text = match &gaps {
        OwnershipGaps::Available { files, directories, .. } => {
            if files.is_empty() {
                NO_OWNER_GAPS_TEXT.to_owned()
            } else {
                let mut text = String::new();
                for directory in directories {
                    text.push_str(&format!(
                        "{}\t{} uncovered hotspot files\n",
                        directory.path, directory.uncovered_hotspot_files
                    ));
                }
                for file in files {
                    text.push_str(&format!(
                        "{}\t+{}\t-{}\t{} commits\n",
                        file.path, file.insertions, file.deletions, file.commit_count
                    ));
                }
                text
            }
        }
        OwnershipGaps::Unavailable { reason } | OwnershipGaps::RepositoryUnavailable { reason } => {
            format!("{UNAVAILABLE_PREFIX}{reason}\n")
        }
        OwnershipGaps::IndexBuilding => INDEX_BUILDING_TEXT.to_owned(),
        OwnershipGaps::SnapshotReplaced => SNAPSHOT_REPLACED_TEXT.to_owned(),
    };
    Output::new(OWNERS_COMMAND, &gaps, text)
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
        (Ok(output), Err(_)) if output.command == COUPLING_COMMAND => coupling_unavailable(),
        (Ok(output), Err(error)) => unavailable_for(output.command, error.into()),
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
    #[command(about = "Show hotspot files and directories without CODEOWNERS coverage")]
    Owners {
        #[arg(long, help = "Include commits since this Unix timestamp in seconds")]
        since: Option<i64>,
    },
    #[command(about = COUPLING_ABOUT)]
    Coupling {
        #[arg(value_name = "PATH", value_parser = crate::parse_text, help = "Repository path to inspect for coupled changes")]
        path: String,
    },
}

impl InsightsCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hotspots { .. } => HOTSPOTS_COMMAND,
            Self::Owners { .. } => OWNERS_COMMAND,
            Self::Coupling { .. } => COUPLING_COMMAND,
        }
    }
}

fn window_start(since: Option<i64>) -> Result<i64, Error> {
    match since {
        Some(since) => Ok(since),
        None => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            let seconds = i64::try_from(now.as_secs())
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            seconds
                .checked_sub(DEFAULT_WINDOW_SECONDS)
                .ok_or_else(|| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })
        }
    }
}

async fn ownership_provider_kind(target: &Target) -> Result<Option<ProviderKind>, Failure> {
    let result = target.read(ReadOperation::ResolveRepositoryProviderLink {}).await?;
    let ReadResult::ResolveRepositoryProviderLink(remotes) = result else {
        return Err(result_mismatch(OWNERS_COMMAND));
    };
    let sql = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    gitvane_core::repository_provider_links::resolve_ownership_provider_kind(&sql, &remotes)
        .await
        .map_err(Failure::from)
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { since } => {
            let since = window_start(since)?;
            let result =
                match target.indexed_read(ReadOperation::CurrentFileHotspots { since }, None).await
                {
                    Ok(result) => result,
                    Err(error) => return unavailable_for(HOTSPOTS_COMMAND, error),
                };
            let ReadResult::FileHotspots(hotspots) = result else {
                return Err(result_mismatch(HOTSPOTS_COMMAND));
            };
            present(hotspots)
        }
        InsightsCommand::Owners { since } => {
            let since = window_start(since)?;
            let provider_kind = match ownership_provider_kind(target).await {
                Ok(kind) => kind,
                Err(error) => return unavailable_for(OWNERS_COMMAND, error),
            };
            let result = match target
                .indexed_read(ReadOperation::CurrentOwnershipGaps { since, provider_kind }, None)
                .await
            {
                Ok(result) => result,
                Err(error) => return unavailable_for(OWNERS_COMMAND, error),
            };
            let ReadResult::OwnershipGaps(gaps) = result else {
                return Err(result_mismatch(OWNERS_COMMAND));
            };
            present_owners(gaps)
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
        Failure::Local(Error::RepositoryPathUnavailable { .. } | Error::RemoteTransport { .. })
        | Failure::Remote { code: "repository_path_unavailable" | "remote_transport", .. } => {
            coupling_unavailable()
        }
        error => Err(error),
    }
}

fn coupling_unavailable() -> Result<Output, Failure> {
    let report = CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository };
    Output::new(COUPLING_COMMAND, &report, format!("{COUPLING_UNAVAILABLE}\n"))
}
