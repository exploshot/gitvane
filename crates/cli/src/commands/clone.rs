use crate::commands::remote_host::{self, ConnectionArgs};
use crate::data_dir;
use crate::reply::{Failure, Output};
use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneJobUpdate,
    CloneProgressFrame, CloneStartOutcome, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use workspace_runtime::clone_operation::CloneProgressPublisher;
use workspace_runtime::local_clone::{LocalCloneConsent, LocalCloneRegistry};
use workspace_runtime::repository_scope::RepositoryScope;

const LOCAL_COMMAND: &str = "clone.local";
const REMOTE_COMMAND: &str = "clone.remote";
const CANCEL_COMMAND: &str = "clone.cancel";
const CONSENT_REQUIRED: &str = "local clone requires --yes to approve the destination";
const PROGRESS_CLOSED: &str = "local clone progress ended without a completion";
const CLONE_TASK_FAILED: &str = "local clone task failed";
const REMOTE_CLONE_CODE: &str = "remote_clone";
const REMOTE_CLONE_TIMEOUT: &str = "remote clone progress timed out";
const CLONE_CANCELLED_CODE: &str = "clone_cancelled";
const CLONE_CANCELLED_MESSAGE: &str = "clone was cancelled";
const CLONE_FAILED_CODE: &str = "clone_failed";
const REMOTE_CANCEL_ARTIFACT_REQUIRED: &str = "remote clone cancellation requires --artifact-dir";
const REMOTE_CLONE_STREAM_LIMIT: std::time::Duration = std::time::Duration::from_secs(1800);

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CloneCommand {
    #[command(about = "Clone into a local directory")]
    Local {
        #[arg(value_parser = crate::parse_text)]
        url: String,
        #[arg(value_parser = crate::parse_text)]
        destination: String,
        #[arg(long, help = "Approve the destination before cloning")]
        yes: bool,
    },
    #[command(about = "Clone into a directory on an SSH daemon host")]
    Remote {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(value_parser = crate::parse_text)]
        url: String,
        #[arg(value_parser = crate::parse_text)]
        destination: String,
    },
    #[command(about = "Cancel a local or remote clone job")]
    Cancel {
        #[arg(value_parser = crate::parse_text)]
        job_id: String,
        #[arg(long, requires = "artifact_dir", value_parser = crate::parse_text)]
        intent: Option<String>,
        #[arg(long, requires = "intent", value_parser = crate::parse_path)]
        artifact_dir: Option<PathBuf>,
        #[arg(long, requires = "intent", value_parser = crate::parse_path)]
        resource_dir: Option<PathBuf>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalCloneRun {
    start: CloneStartOutcome,
    updates: Vec<CloneJobUpdate>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteCloneRun {
    start: CloneStartOutcome,
    frames: Vec<CloneProgressFrame>,
}

struct ChannelPublisher(mpsc::Sender<CloneJobUpdate>);

impl CloneProgressPublisher for ChannelPublisher {
    fn publish(
        &self,
        _job_id: RemoteCloneJobId,
        update: CloneJobUpdate,
    ) -> shared_errors::Result<()> {
        self.0.send(update).map_err(|_| Error::RemoteTransport { reason: PROGRESS_CLOSED })
    }
}

pub async fn run(command: CloneCommand) -> Result<Output, Failure> {
    match command {
        CloneCommand::Local { url, destination, yes } => {
            if !yes {
                return Err(Error::Validation { reason: CONSENT_REQUIRED.to_owned() }.into());
            }
            let request = RemoteCloneRequest::new(
                CloneUrl::try_from(url)?,
                CloneDestination::try_from(destination)?,
                CloneCredentialMode::HostCredentials,
                CloneDepthMode::Full,
            )?;
            let data_dir = data_dir::app_data_dir()?;
            let run = tokio::task::spawn_blocking(move || run_local(request, data_dir))
                .await
                .map_err(|_| Error::Ipc { detail: CLONE_TASK_FAILED.to_owned() })??;
            let mut text = format!("Clone {}\n", run.start.destination.as_str());
            for update in &run.updates {
                match update {
                    CloneJobUpdate::Progress(progress) => {
                        text.push_str(&format!("{:?}\n", progress.stage));
                    }
                    CloneJobUpdate::Finished(completion) => {
                        text.push_str(&format!("{:?}\n", completion));
                    }
                }
            }
            let mut output = Output::new(LOCAL_COMMAND, &run, text)?;
            if let Some(CloneJobUpdate::Finished(completion)) = run.updates.last()
                && let Some(failure) = completion_failure(completion)
            {
                output = output.with_partial_failure(failure);
            }
            Ok(output)
        }
        CloneCommand::Remote { connection, url, destination } => {
            let request = RemoteCloneRequest::new(
                CloneUrl::try_from(url)?,
                CloneDestination::try_from(destination)?,
                CloneCredentialMode::HostCredentials,
                CloneDepthMode::Full,
            )?;
            request.ensure_network_transport()?;
            let mut connected = remote_host::connect(connection).await?;
            let mut progress = connected.take_clone_progress().map_err(remote_connect_failure)?;
            let result =
                gitvane_core::remote_connections::start_remote_clone_impl(request, |operation| {
                    connected.request_host(operation)
                })
                .await
                .map_err(remote_clone_failure);
            let progress_result = match result {
                Ok(start) => collect_remote_progress(&mut progress, start).await,
                Err(error) => Err(error),
            };
            let closed = connected.shutdown().await.map_err(remote_connect_failure);
            let (start, frames) = remote_host::settle_remote(progress_result, closed)?;
            let run = RemoteCloneRun { start, frames };
            let mut text = format!("Clone {}\n", run.start.destination.as_str());
            for frame in &run.frames {
                text.push_str(&format!("{:?}\n", frame.update));
            }
            let mut output = Output::new(REMOTE_COMMAND, &run, text)?;
            if let Some(frame) = run.frames.last()
                && let CloneJobUpdate::Finished(completion) = &frame.update
                && let Some(failure) = completion_failure(completion)
            {
                output = output.with_partial_failure(failure);
            }
            Ok(output)
        }
        CloneCommand::Cancel { job_id, intent: Some(intent), artifact_dir, resource_dir } => {
            let artifact_dir = artifact_dir.ok_or_else(|| Error::Validation {
                reason: REMOTE_CANCEL_ARTIFACT_REQUIRED.to_owned(),
            })?;
            let connected =
                remote_host::connect(ConnectionArgs { intent, artifact_dir, resource_dir }).await?;
            let result =
                gitvane_core::remote_connections::cancel_remote_clone_impl(job_id, |operation| {
                    connected.request_host(operation)
                })
                .await
                .map_err(remote_clone_failure);
            let closed = connected.shutdown().await.map_err(remote_connect_failure);
            let outcome = remote_host::settle_remote(result, closed)?;
            Output::new(CANCEL_COMMAND, &outcome, format!("{}\n", outcome.accepted))
        }
        CloneCommand::Cancel { job_id, intent: None, .. } => {
            let scope = Arc::new(RepositoryScope::default());
            let registry = LocalCloneRegistry::new(scope);
            let outcome = registry.cancel(&RemoteCloneJobId::try_from(job_id)?)?;
            Output::new(CANCEL_COMMAND, &outcome, format!("{}\n", outcome.accepted))
        }
    }
}

async fn collect_remote_progress(
    progress: &mut providers_remote::ClientCloneProgress,
    start: CloneStartOutcome,
) -> Result<(CloneStartOutcome, Vec<CloneProgressFrame>), Failure> {
    let mut frames = Vec::new();
    loop {
        let frame = tokio::time::timeout(REMOTE_CLONE_STREAM_LIMIT, progress.next())
            .await
            .map_err(|_| Error::RemoteTransport { reason: REMOTE_CLONE_TIMEOUT })??;
        if frame.job_id != start.job_id {
            continue;
        }
        let finished = frame.update.is_terminal();
        frames.push(frame);
        if finished {
            return Ok((start, frames));
        }
    }
}

fn completion_failure(completion: &CloneCompletion) -> Option<Failure> {
    match completion {
        CloneCompletion::Succeeded { .. } => None,
        CloneCompletion::Cancelled => Some(Failure::Remote {
            code: CLONE_CANCELLED_CODE,
            class: shared_errors::ErrorClass::Refused,
            message: CLONE_CANCELLED_MESSAGE.to_owned(),
        }),
        CloneCompletion::Failed { failure, detail } => Some(Failure::Remote {
            code: CLONE_FAILED_CODE,
            class: shared_errors::ErrorClass::Transport,
            message: match detail {
                Some(detail) => format!("{failure:?}: {}", detail.as_str()),
                None => format!("{failure:?}"),
            },
        }),
    }
}

fn remote_clone_failure(error: gitvane_core::remote_connections::RemoteCloneFailure) -> Failure {
    match error {
        gitvane_core::remote_connections::RemoteCloneFailure::Operation(error) => {
            Failure::from(error)
        }
        gitvane_core::remote_connections::RemoteCloneFailure::Rpc(error) => {
            Failure::from_rpc(*error)
        }
    }
}

fn remote_connect_failure(error: shared_errors::RemoteConnectError) -> Failure {
    Failure::Remote {
        code: REMOTE_CLONE_CODE,
        class: shared_errors::ErrorClass::Transport,
        message: error.to_string(),
    }
}

fn run_local(
    request: RemoteCloneRequest,
    data_dir: std::path::PathBuf,
) -> shared_errors::Result<LocalCloneRun> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir)?);
    let scope = Arc::new(RepositoryScope::default());
    let registry = LocalCloneRegistry::new(scope);
    let (sender, receiver) = mpsc::channel();
    let publisher = Arc::new(ChannelPublisher(sender));
    let start = registry.start_with_store(
        request,
        publisher,
        LocalCloneConsent::Granted,
        store,
        store::DurableGrantee::Cli,
    )?;
    let mut updates = Vec::new();
    loop {
        let update =
            receiver.recv().map_err(|_| Error::RemoteTransport { reason: PROGRESS_CLOSED })?;
        let finished = update.is_terminal();
        updates.push(update);
        if finished {
            break;
        }
    }
    Ok(LocalCloneRun { start, updates })
}
