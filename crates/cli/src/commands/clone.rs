use crate::GlobalArgs;
use crate::commands::remote_host::{self, ConnectionArgs};
use crate::copy;
use crate::data_dir;
use crate::live_client;
use crate::reply::{Failure, Output, expect_variant};
use clap::Subcommand;
use gitvane_core::lore_server::server_at;
use gitvane_core::stack_submission_session::clone_credentials;
use shared_errors::Error;
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneProgressUpdate, CloneTransport, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use std::sync::Arc;
use tokio::sync::mpsc;
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::interrupt::Signals;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::repository_scope::RepositoryScope;

const LOCAL_COMMAND: &str = "clone.local";
const REMOTE_COMMAND: &str = "clone.remote";
pub const PROGRESS_COMMAND: &str = "clone.progress";
const CANCEL_COMMAND: &str = "clone.cancel";
const CONSENT_REQUIRED: &str = "local clone requires --yes to approve the destination";
const PROGRESS_CHANNEL_CLOSED: &str = "local clone progress ended before completion";
const PROGRESS_DELIVERY_FAILED: &str = "local clone progress receiver closed";

struct LocalProgressPublisher(mpsc::UnboundedSender<CloneJobUpdate>);

pub fn controller_configured(global: &GlobalArgs) -> bool {
    live_client::controller_configured(global)
}

impl CloneProgressPublisher for LocalProgressPublisher {
    fn publish(&self, _: RemoteCloneJobId, update: CloneJobUpdate) -> shared_errors::Result<()> {
        self.0.send(update).map_err(|_| Error::Ipc { detail: PROGRESS_DELIVERY_FAILED.to_owned() })
    }
}

crate::value_enum! { pub enum CloneDepthArg => CloneDepthMode { Full, Shallow, } }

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
        #[arg(long, value_enum, default_value_t = CloneDepthArg::Full, help = "History depth to fetch")]
        depth: CloneDepthArg,
    },
    #[command(about = "Start a clone on an SSH daemon host")]
    Remote {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(value_parser = crate::parse_text, help = "Source URL for the clone")]
        url: String,
        #[arg(value_parser = crate::parse_text, help = "Directory for the cloned repository")]
        destination: String,
        #[arg(long, value_enum, default_value_t = CloneDepthArg::Full, help = "History depth to fetch")]
        depth: CloneDepthArg,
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
        CloneCommand::Local { url, destination, yes, depth } => {
            if !live_client::controller_configured(global) {
                return run_foreground_local(url, destination, yes, depth, |_| Ok(())).await;
            }
            if !yes {
                return Err(Error::Validation { reason: CONSENT_REQUIRED.to_owned() }.into());
            }
            let request = clone_request(url, destination, depth)?;
            let (result, warning) = live_client::request(
                global,
                LiveOperation::StartLocal { request, data_dir: data_dir::app_data_dir()? },
            )
            .await?;
            expect_variant!(result, LiveResult::CloneStarted(start), LOCAL_COMMAND);
            Ok(Output::new(
                LOCAL_COMMAND,
                &start,
                started_text(start.job_id.as_str(), start.destination.as_str()),
            )?
            .with_warning(warning))
        }
        CloneCommand::Remote { connection, url, destination, depth } => {
            let request = clone_request(url, destination, depth)?;
            request.ensure_network_transport()?;
            let (result, warning) = live_client::request(
                global,
                LiveOperation::StartRemote {
                    request,
                    connection: remote_host::live_connection(connection)?,
                },
            )
            .await?;
            expect_variant!(result, LiveResult::CloneStarted(start), REMOTE_COMMAND);
            Ok(Output::new(
                REMOTE_COMMAND,
                &start,
                started_text(start.job_id.as_str(), start.destination.as_str()),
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
            expect_variant!(result, LiveResult::CloneProgress(page), PROGRESS_COMMAND);
            let mut text = format!("{}\n", copy::clone_job(page.start.job_id.as_str()));
            for update in &page.updates {
                text.push_str(&format!("{}\n", texts::words(&update)));
            }
            Ok(Output::new(PROGRESS_COMMAND, &page, text)?.with_warning(warning))
        }
        CloneCommand::Cancel { job_id } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::CancelClone { job_id: RemoteCloneJobId::try_from(job_id)? },
            )
            .await?;
            expect_variant!(result, LiveResult::CloneCancelled(outcome), CANCEL_COMMAND);
            Ok(Output::line(CANCEL_COMMAND, &outcome, &outcome.accepted)?.with_warning(warning))
        }
    }
}

fn started_text(job: &str, destination: &str) -> String {
    format!("{}\n{}\n", copy::clone_job(job), copy::clone_destination_line(destination))
}

pub async fn run_foreground_local(
    url: String,
    destination: String,
    yes: bool,
    depth: CloneDepthArg,
    mut emit: impl FnMut(&Output) -> Result<(), Failure>,
) -> Result<Output, Failure> {
    if !yes {
        return Err(Error::Validation { reason: CONSENT_REQUIRED.to_owned() }.into());
    }
    let mut signals = Signals::listen()?;
    let request = clone_request(url, destination, depth)?;
    let sql_store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let accounts = Arc::clone(&sql_store);
    let registry = LocalCloneRegistry::new(
        Arc::new(RepositoryScope::default()),
        clone_credentials(Box::new(move || Ok(Arc::clone(&accounts)))),
    );
    let registry = match request.url().transport() {
        CloneTransport::Lore => {
            registry.with_lore_server(server_at(&sql_store, request.url().as_str())?)
        }
        _ => registry,
    };
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let start = registry.start_with_store(
        request,
        Arc::new(LocalProgressPublisher(sender)),
        LocalCloneConsent::Granted,
        sql_store,
        store::DurableGrantee::Cli,
    )?;
    let started = Output::new(
        LOCAL_COMMAND,
        &start,
        started_text(start.job_id.as_str(), start.destination.as_str()),
    )?;
    if let Err(failure) = emit(&started) {
        cancel_and_await(&registry, &mut receiver).await?;
        return Err(failure);
    }
    loop {
        tokio::select! {
            biased;
            _ = signals.received() => {
                return completion_output(cancel_and_await(&registry, &mut receiver).await?);
            }
            update = receiver.recv() => {
                match update.ok_or_else(progress_channel_closed)? {
                    CloneJobUpdate::Progress(progress) => {
                        let output = progress_output(&progress)?;
                        if let Err(failure) = emit(&output) {
                            cancel_and_await(&registry, &mut receiver).await?;
                            return Err(failure);
                        }
                    }
                    CloneJobUpdate::Finished(completion) => return completion_output(completion),
                }
            }
        }
    }
}

async fn cancel_and_await(
    registry: &LocalCloneRegistry,
    receiver: &mut mpsc::UnboundedReceiver<CloneJobUpdate>,
) -> Result<CloneCompletion, Failure> {
    registry.cancel_all_and_join()?;
    await_completion(receiver).await
}

async fn await_completion(
    receiver: &mut mpsc::UnboundedReceiver<CloneJobUpdate>,
) -> Result<CloneCompletion, Failure> {
    loop {
        match receiver.recv().await.ok_or_else(progress_channel_closed)? {
            CloneJobUpdate::Progress(_) => {}
            CloneJobUpdate::Finished(completion) => return Ok(completion),
        }
    }
}

fn progress_channel_closed() -> Failure {
    Error::Ipc { detail: PROGRESS_CHANNEL_CLOSED.to_owned() }.into()
}

fn progress_output(progress: &CloneProgressUpdate) -> Result<Output, Failure> {
    let text = match progress.total_units {
        Some(total) => {
            format!("{}: {}/{}\n", texts::words(&progress.stage), progress.completed_units, total)
        }
        None => format!("{}: {}\n", texts::words(&progress.stage), progress.completed_units),
    };
    Output::new(PROGRESS_COMMAND, progress, text)
}

fn completion_output(completion: CloneCompletion) -> Result<Output, Failure> {
    match &completion {
        CloneCompletion::Succeeded { destination, checkout_failure: Some(failure), .. } => {
            Err(Failure::CloneCheckout {
                destination: destination.as_str().to_owned(),
                detail: failure.detail.as_ref().map(|value| value.as_str().to_owned()),
            })
        }
        CloneCompletion::Succeeded { destination, .. } => {
            Output::line(LOCAL_COMMAND, &completion, &copy::clone_done(destination.as_str()))
        }
        CloneCompletion::Cancelled => Err(Failure::CloneCancelled),
        CloneCompletion::Failed { failure, detail } => Err(Failure::Clone {
            failure: *failure,
            detail: detail.as_ref().map(|value| value.as_str().to_owned()),
        }),
    }
}

fn clone_request(
    url: String,
    destination: String,
    depth: CloneDepthArg,
) -> Result<RemoteCloneRequest, Failure> {
    Ok(RemoteCloneRequest::new(
        CloneUrl::try_from(url)?,
        CloneDestination::try_from(destination)?,
        CloneCredentialMode::HostCredentials,
        depth.into(),
    )?)
}
