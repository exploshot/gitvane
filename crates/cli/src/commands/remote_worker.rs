use crate::commands::remote_host::{ConnectionArgs, live_connection};
use crate::reply::{Failure, Output, result_mismatch};
use crate::{GlobalArgs, live_client};
use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use shared_types::remote_workers::WorkerOutputFrame;
use std::time::{Duration, Instant};
use workspace_runtime::live_control::{LiveOperation, LiveResult};

const LIST_PROFILES_COMMAND: &str = "remote.worker.list-profiles";
const LAUNCH_COMMAND: &str = "remote.worker.launch";
const BLOCKED_COMMAND: &str = "remote.worker.blocked";
const LOGS_COMMAND: &str = "remote.worker.logs";
const WARNING_SEPARATOR: &str = "; ";
const DEFAULT_LOGS_TIMEOUT_SECONDS: u64 = 300;
const LOGS_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum WorkerCommand {
    #[command(about = "List worker profiles on a connected host")]
    ListProfiles {
        #[command(flatten)]
        connection: ConnectionArgs,
    },
    #[command(about = "Report whether the host's worker worktree is blocked")]
    Blocked {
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
        #[arg(
            long,
            default_value_t = DEFAULT_LOGS_TIMEOUT_SECONDS,
            help = "Seconds to wait for the worker to finish"
        )]
        timeout_seconds: u64,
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
        WorkerCommand::Blocked { connection } => {
            let (result, warning) = live_client::request(
                global,
                LiveOperation::WorkerBlocked { connection: live_connection(connection)? },
            )
            .await?;
            let LiveResult::WorkerBlocked(blocked) = result else {
                return Err(result_mismatch(BLOCKED_COMMAND));
            };
            let text = format!("{blocked}\n");
            Ok(Output::new(BLOCKED_COMMAND, &blocked, text)?.with_warning(warning))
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
        WorkerCommand::Logs { subscription, timeout_seconds } => {
            logs(global, subscription, Duration::from_secs(timeout_seconds)).await
        }
    }
}

#[derive(Default)]
struct Collected {
    frames: Vec<WorkerOutputFrame>,
    text: String,
    warnings: Vec<String>,
}

impl Collected {
    fn note(&mut self, warning: Option<String>) {
        self.warnings.extend(warning);
    }

    fn into_output(self, subscription: u64) -> Result<Output, Failure> {
        let warning = (!self.warnings.is_empty()).then(|| self.warnings.join(WARNING_SEPARATOR));
        let logs = WorkerLogs { subscription, frames: self.frames };
        Ok(Output::new(LOGS_COMMAND, &logs, self.text)?.with_warning(warning))
    }
}

async fn logs(
    global: &GlobalArgs,
    subscription: u64,
    timeout: Duration,
) -> Result<Output, Failure> {
    let mut collected = Collected::default();
    match follow(global, subscription, timeout, &mut collected).await {
        Ok(()) => collected.into_output(subscription),
        Err(failure) if collected.frames.is_empty() => Err(failure),
        Err(failure) => Ok(collected.into_output(subscription)?.with_partial_failure(failure)),
    }
}

async fn follow(
    global: &GlobalArgs,
    subscription: u64,
    timeout: Duration,
    collected: &mut Collected,
) -> Result<(), Failure> {
    let started = Instant::now();
    loop {
        let (result, warning) =
            live_client::request(global, LiveOperation::WorkerOutput { subscription }).await?;
        collected.note(warning);
        let LiveResult::WorkerOutput(page) = result else {
            return Err(result_mismatch(LOGS_COMMAND));
        };
        if !page.frames.is_empty() {
            for frame in &page.frames {
                collected.text.push_str(&format!(
                    "{}\t{:?}\n",
                    frame.sequence().value(),
                    frame.update()
                ));
            }
            let delivered = page.delivered;
            collected.frames.extend(page.frames);
            let (result, warning) = live_client::request(
                global,
                LiveOperation::AcknowledgeWorkerOutput { subscription, delivered },
            )
            .await?;
            collected.note(warning);
            if !matches!(result, LiveResult::WorkerOutputAcknowledged { .. }) {
                return Err(result_mismatch(LOGS_COMMAND));
            }
        }
        if page.complete {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(
                Error::OperationTimedOut { operation: LOGS_COMMAND, budget: timeout }.into()
            );
        }
        tokio::time::sleep(LOGS_POLL_INTERVAL).await;
    }
}
