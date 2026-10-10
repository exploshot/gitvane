use crate::GlobalArgs;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views::sanitize;
use clap::Subcommand;
use shared_errors::{Error, ErrorClass};
use shared_types::repository_insights::{
    CouplingReport, CouplingUnavailableReason, HistorySizeOutcome, HistorySizeUnavailable,
};
use shared_types::{MessageAvailability, MessageInsights, MessageUnavailableReason};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::message_insights::SAMPLE_LIMIT;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::history::RefSelection;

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
    Hotspots,
    Coupling,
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

impl InsightsCommand {
    pub fn kind(&self) -> InsightsKind {
        match self {
            Self::Messages => InsightsKind::Messages,
            Self::Size { .. } => InsightsKind::Size,
            Self::Hotspots { .. } => InsightsKind::Hotspots,
            Self::Coupling { .. } => InsightsKind::Coupling,
        }
    }
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Messages => render(read(target, None).await?),
        InsightsCommand::Hotspots { since } => hotspots(since, target).await,
        InsightsCommand::Coupling { path } => coupling(path, target).await,
        InsightsCommand::Size { refs } => {
            let result =
                match target.read(ReadOperation::HistorySize { scope: refs.into_scope() }).await {
                    Ok(result) => result,
                    Err(error)
                        if unavailable_size_read(&error, matches!(target, Target::Remote(_))) =>
                    {
                        return unavailable(
                            if matches!(
                                error.code(),
                                "repository_path_unavailable" | "repository_not_found"
                            ) {
                                HistorySizeUnavailable::Repository
                            } else if matches!(target, Target::Remote(_)) {
                                HistorySizeUnavailable::RemoteSession
                            } else {
                                HistorySizeUnavailable::Repository
                            },
                        );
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
    error: Failure,
    global: &GlobalArgs,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    if !(if matches!(kind, InsightsKind::Size) {
        unavailable_size_read(&error, global.remote.is_some())
    } else {
        unavailable_read(&error)
    }) {
        return Err(error);
    }
    if matches!(kind, InsightsKind::Size) {
        return unavailable(size_unavailable_reason(&error, global));
    }
    render(unavailable_message_insights(&error))
}

pub fn unavailable_close(
    error: shared_errors::Error,
    global: &GlobalArgs,
    kind: InsightsKind,
) -> Result<Output, Failure> {
    let failure = Failure::Local(error);
    if !(if matches!(kind, InsightsKind::Size | InsightsKind::Coupling) {
        unavailable_size_read(&failure, global.remote.is_some())
    } else {
        unavailable_read(&failure)
    }) {
        return Err(failure);
    }
    match kind {
        InsightsKind::Messages => render(unavailable_message_insights(&failure)),
        InsightsKind::Size => unavailable(size_unavailable_reason(&failure, global)),
        InsightsKind::Hotspots => hotspots_unavailable(failure.message()),
        InsightsKind::Coupling => unavailable_for_coupling(failure),
    }
}

fn size_unavailable_reason(error: &Failure, global: &GlobalArgs) -> HistorySizeUnavailable {
    if matches!(error.code(), "repository_path_unavailable" | "repository_not_found") {
        HistorySizeUnavailable::Repository
    } else if global.remote.is_some() || error.class() == ErrorClass::Transport {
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
                Err(error) if unavailable_read(&error) => {
                    return Ok(unavailable_message_insights(&error));
                }
                Err(error) => return Err(error),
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
        "repository_not_found" | "repository_path_unavailable" => {
            MessageUnavailableReason::Repository
        }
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
        || matches!(error, Failure::Local(Error::Repo { .. } | Error::Git { .. }))
}

fn repository_gone(error: &Failure) -> bool {
    matches!(
        error.code(),
        "repository_path_unavailable" | "repository_not_found" | "worktree_not_a_working_tree"
    )
}

fn coupling_loss(error: &Failure) -> Option<CouplingUnavailableReason> {
    if repository_gone(error) {
        Some(CouplingUnavailableReason::Repository)
    } else if error.class() == ErrorClass::Transport {
        Some(CouplingUnavailableReason::RemoteSession)
    } else {
        None
    }
}

fn unavailable_size_read(error: &Failure, remote: bool) -> bool {
    repository_gone(error)
        || remote && matches!(error.class(), ErrorClass::Transport | ErrorClass::Unavailable)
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

pub fn hotspots_unavailable(reason: String) -> Result<Output, Failure> {
    present(FileHotspots::Unavailable { reason })
}

pub fn unavailable_for(command: &InsightsCommand, error: Failure) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Hotspots { .. } if unavailable_read(&error) => {
            hotspots_unavailable(error.message())
        }
        InsightsCommand::Coupling { .. } => unavailable_for_coupling(error),
        InsightsCommand::Messages
        | InsightsCommand::Size { .. }
        | InsightsCommand::Hotspots { .. } => Err(error),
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
        (Ok(_), Err(error)) if !unavailable_read(&Failure::Local(error.clone())) => {
            Err(Failure::Local(error))
        }
        (Ok(output), Err(error)) if output.command == COUPLING_COMMAND => {
            unavailable_for_coupling(Failure::Local(error))
        }
        (Ok(_), Err(error)) => hotspots_unavailable(error.to_string()),
        (Err(error), released) => Failure::settle(Err(error), released),
    }
}

async fn hotspots(since: Option<i64>, target: &Target) -> Result<Output, Failure> {
    let since = match since {
        Some(since) => since,
        None => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            let seconds = i64::try_from(now.as_secs())
                .map_err(|_| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?;
            seconds
                .checked_sub(DEFAULT_WINDOW_SECONDS)
                .ok_or_else(|| Error::Validation { reason: SECONDS_OUT_OF_RANGE.to_owned() })?
        }
    };
    let result = match target.indexed_read(ReadOperation::CurrentFileHotspots { since }, None).await
    {
        Ok(result) => result,
        Err(error) => {
            return unavailable_for(&InsightsCommand::Hotspots { since: Some(since) }, error);
        }
    };
    let ReadResult::FileHotspots(hotspots) = result else {
        return Err(result_mismatch(HOTSPOTS_COMMAND));
    };
    present(hotspots)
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
    match coupling_loss(&error) {
        Some(reason) => coupling_unavailable(reason),
        None => Err(error),
    }
}

fn coupling_unavailable(reason: CouplingUnavailableReason) -> Result<Output, Failure> {
    let report = CouplingReport::Unavailable { reason };
    Output::new(COUPLING_COMMAND, &report, format!("{COUPLING_UNAVAILABLE}\n"))
}
