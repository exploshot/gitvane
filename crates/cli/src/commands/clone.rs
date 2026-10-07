use crate::GlobalArgs;
use crate::commands::remote_host::{self, ConnectionArgs};
use crate::data_dir;
use crate::live_client;
use crate::reply::{Failure, Output, result_mismatch};
use clap::Subcommand;
use shared_errors::Error;
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use workspace_runtime::live_control::{LiveOperation, LiveResult};

const LOCAL_COMMAND: &str = "clone.local";
const REMOTE_COMMAND: &str = "clone.remote";
const PROGRESS_COMMAND: &str = "clone.progress";
const CANCEL_COMMAND: &str = "clone.cancel";
const CONSENT_REQUIRED: &str = "local clone requires --yes to approve the destination";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CloneCommand {
    #[command(about = "Start a clone into a local directory")]
    Local {
        #[arg(value_parser = crate::parse_text, help = "Source URL for the clone")]
        url: String,
        #[arg(value_parser = crate::parse_text, help = "Directory for the cloned repository")]
        destination: String,
        #[arg(long, help = "Approve the destination before cloning")]
        yes: bool,
    },
    #[command(about = "Start a clone on an SSH daemon host")]
    Remote {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(value_parser = crate::parse_text, help = "Source URL for the clone")]
        url: String,
        #[arg(value_parser = crate::parse_text, help = "Directory for the cloned repository")]
        destination: String,
    },
    #[command(about = "Read progress from a live clone job")]
    Progress {
        #[arg(value_parser = crate::parse_text, help = "Job to inspect or cancel")]
        job_id: String,
        #[arg(long, default_value_t = 0, help = "Continuation cursor from the previous page")]
        cursor: u64,
    },
    #[command(about = "Cancel a live local or remote clone job")]
    Cancel {
        #[arg(value_parser = crate::parse_text, help = "Job to inspect or cancel")]
        job_id: String,
    },
}

pub async fn run(command: CloneCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        CloneCommand::Local { url, destination, yes } => {
            if !yes {
                return Err(Error::Validation { reason: CONSENT_REQUIRED.to_owned() }.into());
            }
            let request = clone_request(url, destination)?;
            let (result, warning) = live_client::request(
                global,
                LiveOperation::StartLocal { request, data_dir: data_dir::app_data_dir()? },
            )
            .await?;
            let LiveResult::CloneStarted(start) = result else {
                return Err(result_mismatch(LOCAL_COMMAND));
            };
            Ok(Output::new(
                LOCAL_COMMAND,
                &start,
                format!("Job {}\nClone {}\n", start.job_id.as_str(), start.destination.as_str()),
            )?
            .with_warning(warning))
        }
        CloneCommand::Remote { connection, url, destination } => {
            let request = clone_request(url, destination)?;
            request.ensure_network_transport()?;
            let (result, warning) = live_client::request(
                global,
                LiveOperation::StartRemote {
                    request,
                    connection: remote_host::live_connection(connection)?,
                },
            )
            .await?;
            let LiveResult::CloneStarted(start) = result else {
                return Err(result_mismatch(REMOTE_COMMAND));
            };
            Ok(Output::new(
                REMOTE_COMMAND,
                &start,
                format!("Job {}\nClone {}\n", start.job_id.as_str(), start.destination.as_str()),
            )?
            .with_warning(warning))
        }
        CloneCommand::Progress { job_id, cursor } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::CloneProgress {
                    job_id: RemoteCloneJobId::try_from(job_id)?,
                    cursor,
                },
            )
            .await?;
            let LiveResult::CloneProgress(page) = result else {
                return Err(result_mismatch(PROGRESS_COMMAND));
            };
            let mut text = format!("Job {}\n", page.start.job_id.as_str());
            for update in &page.updates {
                text.push_str(&format!("{update:?}\n"));
            }
            Ok(Output::new(PROGRESS_COMMAND, &page, text)?.with_warning(warning))
        }
        CloneCommand::Cancel { job_id } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::CancelClone { job_id: RemoteCloneJobId::try_from(job_id)? },
            )
            .await?;
            let LiveResult::CloneCancelled(outcome) = result else {
                return Err(result_mismatch(CANCEL_COMMAND));
            };
            Ok(Output::new(CANCEL_COMMAND, &outcome, format!("{}\n", outcome.accepted))?
                .with_warning(warning))
        }
    }
}

fn clone_request(url: String, destination: String) -> Result<RemoteCloneRequest, Failure> {
    Ok(RemoteCloneRequest::new(
        CloneUrl::try_from(url)?,
        CloneDestination::try_from(destination)?,
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )?)
}
