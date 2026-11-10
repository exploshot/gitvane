use crate::commands::remote_host::{ConnectionArgs, live_connection};
use crate::reply::{Failure, Output, result_mismatch};
use crate::{GlobalArgs, live_client};
use clap::Subcommand;
use serde::Serialize;
use shared_types::remote_workers::WorkerOutputFrame;
use std::time::Duration;
use workspace_runtime::live_control::{LiveOperation, LiveResult};

const LIST_PROFILES_COMMAND: &str = "remote.worker.list-profiles";
const LAUNCH_COMMAND: &str = "remote.worker.launch";
const LOGS_COMMAND: &str = "remote.worker.logs";
const LOGS_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorkerCommand {
    #[command(about = "List worker profiles on a connected host")]
    ListProfiles {
        #[command(flatten)]
        connection: ConnectionArgs,
    },
    #[command(about = "Launch a worker on a connected host")]
    Launch {
        #[command(flatten)]
        connection: ConnectionArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Remote worker profile to use")]
        profile_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Remote task to launch")]
        task_id: String,
        #[arg(long, value_parser = crate::parse_text, help = "Input text for the remote task")]
        input: String,
    },
    #[command(about = "Follow a launched worker's output until it completes")]
    Logs {
        #[arg(long, help = "Remote output subscription to follow")]
        subscription: u64,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkerLogs {
    subscription: u64,
    frames: Vec<WorkerOutputFrame>,
}

pub async fn run(command: WorkerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        WorkerCommand::ListProfiles { connection } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::WorkerProfiles { connection: live_connection(connection)? },
            )
            .await?;
            let LiveResult::WorkerProfiles(profiles) = result else {
                return Err(result_mismatch(LIST_PROFILES_COMMAND));
            };
            let text = profiles
                .iter()
                .map(|profile| format!("{}\t{}\n", profile.profile_id, profile.label))
                .collect();
            Ok(Output::new(LIST_PROFILES_COMMAND, &profiles, text)?.with_warning(warning))
        }
        WorkerCommand::Launch { connection, profile_id, task_id, input } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::LaunchWorker {
                    connection: live_connection(connection)?,
                    profile_id,
                    task_id,
                    input,
                },
            )
            .await?;
            let LiveResult::WorkerStarted(launch) = result else {
                return Err(result_mismatch(LAUNCH_COMMAND));
            };
            let text = format!(
                "Worker {}\nLease {}\nSubscription {}\n",
                launch.task_id, launch.lease_id, launch.subscription
            );
            Ok(Output::new(LAUNCH_COMMAND, &launch, text)?.with_warning(warning))
        }
        WorkerCommand::Logs { subscription } => logs(global, subscription).await,
    }
}

async fn logs(global: &GlobalArgs, subscription: u64) -> Result<Output, Failure> {
    let mut frames = Vec::new();
    let mut text = String::new();
    loop {
        let (result, warning) =
            live_client::request(global, LiveOperation::WorkerOutput { subscription }).await?;
        let LiveResult::WorkerOutput(page) = result else {
            return Err(result_mismatch(LOGS_COMMAND));
        };
        if !page.frames.is_empty() {
            for frame in &page.frames {
                text.push_str(&format!("{}\t{:?}\n", frame.sequence().value(), frame.update()));
            }
            let delivered = page.delivered;
            frames.extend(page.frames);
            let (result, _) = live_client::request(
                global,
                LiveOperation::AcknowledgeWorkerOutput { subscription, delivered },
            )
            .await?;
            if !matches!(result, LiveResult::WorkerOutputAcknowledged { .. }) {
                return Err(result_mismatch(LOGS_COMMAND));
            }
        }
        if page.complete {
            let logs = WorkerLogs { subscription, frames };
            return Ok(Output::new(LOGS_COMMAND, &logs, text)?.with_warning(warning));
        }
        tokio::time::sleep(LOGS_POLL_INTERVAL).await;
    }
}
