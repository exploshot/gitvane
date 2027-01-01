use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobProgress};

const ISSUE_COMMAND: &str = "job.issue";
const PROGRESS_COMMAND: &str = "job.progress";
const CANCEL_COMMAND: &str = "job.cancel";
const ISSUE_ABOUT: &str = "Issue a job sequence number";
const PROGRESS_ABOUT: &str = "Read a job's progress from its owning process";
const CANCEL_ABOUT: &str = "Request cancellation from a job's owning process";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum JobCommand {
    #[command(about = ISSUE_ABOUT)]
    Issue,
    #[command(about = PROGRESS_ABOUT)]
    Progress {
        #[arg(value_parser = crate::parse_text, help = "Job query key from an earlier response")]
        query_key: String,
        #[arg(help = "Progress sequence to read")]
        sequence: u32,
    },
    #[command(about = CANCEL_ABOUT)]
    Cancel {
        #[arg(value_parser = crate::parse_text, help = "Job query key from an earlier response")]
        query_key: String,
        #[arg(help = "Progress sequence to cancel")]
        sequence: u32,
    },
}

fn text(progress: &JobProgress) -> String {
    match progress.total_units {
        Some(total) => {
            format!("{} {}/{}\n", texts::words(&progress.phase), progress.completed_units, total)
        }
        None => format!("{} {}\n", texts::words(&progress.phase), progress.completed_units),
    }
}

pub async fn run(command: JobCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        JobCommand::Issue => {
            let sequence = workspace_runtime::jobs::issue_job_sequence()?;
            Output::new(ISSUE_COMMAND, &sequence, format!("{sequence}\n"))
        }
        JobCommand::Progress { query_key, sequence } => {
            let progress = target.job_progress(&JobId { query_key, sequence }).await?;
            Output::new(PROGRESS_COMMAND, &progress, text(&progress))
        }
        JobCommand::Cancel { query_key, sequence } => {
            let progress = target
                .cancel_job(&JobCancelRequest {
                    job: JobId { query_key, sequence },
                    reason: JobCancellationReason::RequestedByUser,
                })
                .await?;
            Output::new(CANCEL_COMMAND, &progress, text(&progress))
        }
    }
}
