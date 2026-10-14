use crate::GlobalArgs;
use crate::live_client;
use crate::reply::{Failure, Output, result_mismatch};
use clap::Subcommand;
use shared_errors::Error;
use workspace_runtime::guest_layers;
use workspace_runtime::live_control::{LiveOperation, LiveResult};

const STATUS_COMMAND: &str = "layer.status";
const FETCH_COMMAND: &str = "layer.fetch";
const PRUNE_COMMAND: &str = "layer.prune";
const REMOVE_COMMAND: &str = "layer.remove";
const STATUS_ABOUT: &str = "Show installed guest layers";
const FETCH_ABOUT: &str = "Fetch a guest layer from its pinned OCI artifact";
const PRUNE_ABOUT: &str = "Remove unreferenced cached guest layers";
const REMOVE_ABOUT: &str = "Remove installed guest layers";
const NAME_HELP: &str = "Guest layer name";
const ALL_HELP: &str = "Fetch the base and every optional guest layer";
const REMOVE_ALL_HELP: &str = "Remove the base and every optional guest layer";
const MISSING_NAME: &str = "layer name is required";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LayerCommand {
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = FETCH_ABOUT)]
    Fetch {
        #[arg(value_parser = crate::parse_text, required_unless_present = "all", help = NAME_HELP)]
        name: Option<String>,
        #[arg(long, conflicts_with = "name", help = ALL_HELP)]
        all: bool,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(value_parser = crate::parse_text, required_unless_present = "all", help = NAME_HELP)]
        name: Option<String>,
        #[arg(long, conflicts_with = "name", help = REMOVE_ALL_HELP)]
        all: bool,
    },
    #[command(about = PRUNE_ABOUT)]
    Prune,
}

pub async fn run(command: LayerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() || global.daemon.is_some() {
        return run_daemon(command, global).await;
    }
    let root = crate::data_dir::app_data_dir()?;
    match command {
        LayerCommand::Status => {
            let statuses = guest_layers::status(&root).await?;
            let text = status_text(&statuses);
            Output::new(STATUS_COMMAND, &statuses, text)
        }
        LayerCommand::Fetch { name, all } => {
            let fetcher = providers::guest_layers::GuestLayerFetcher::new()?;
            let statuses = if all {
                guest_layers::fetch_all(&root, &fetcher).await?
            } else {
                let name =
                    name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?;
                vec![guest_layers::fetch(&root, &name, &fetcher).await?]
            };
            let text = statuses
                .iter()
                .map(|status| format!("{}\tinstalled\n", status.name))
                .collect::<String>();
            Output::new(FETCH_COMMAND, &statuses, text)
        }
        LayerCommand::Prune => {
            let removed = guest_layers::prune(&root, None).await?;
            Output::new(PRUNE_COMMAND, &removed, format!("{removed}\n"))
        }
        LayerCommand::Remove { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            let removed = guest_layers::remove(&root, name, None).await?;
            Output::new(REMOVE_COMMAND, &removed, format!("{removed}\n"))
        }
    }
}

async fn run_daemon(command: LayerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        LayerCommand::Status => {
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerStatus).await?;
            let LiveResult::LayerStatus(statuses) = result else {
                return Err(result_mismatch(STATUS_COMMAND));
            };
            let text = status_text(&statuses);
            Ok(Output::new(STATUS_COMMAND, &statuses, text)?.with_warning(warning))
        }
        LayerCommand::Fetch { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerFetch { name })
                    .await?;
            let LiveResult::LayerFetched(statuses) = result else {
                return Err(result_mismatch(FETCH_COMMAND));
            };
            let text = statuses
                .iter()
                .map(|status| format!("{}\tinstalled\n", status.name))
                .collect::<String>();
            Ok(Output::new(FETCH_COMMAND, &statuses, text)?.with_warning(warning))
        }
        LayerCommand::Prune => {
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerPrune).await?;
            let LiveResult::LayerPruned(removed) = result else {
                return Err(result_mismatch(PRUNE_COMMAND));
            };
            Ok(Output::new(PRUNE_COMMAND, &removed, format!("{removed}\n"))?.with_warning(warning))
        }
        LayerCommand::Remove { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerRemove { name })
                    .await?;
            let LiveResult::LayerRemoved(removed) = result else {
                return Err(result_mismatch(REMOVE_COMMAND));
            };
            Ok(Output::new(REMOVE_COMMAND, &removed, format!("{removed}\n"))?.with_warning(warning))
        }
    }
}

fn status_text(statuses: &[guest_layers::GuestLayerStatus]) -> String {
    statuses
        .iter()
        .map(|status| {
            let state = if status.fetching {
                "fetching"
            } else if status.installed {
                "installed"
            } else if status.corrupt {
                "digest mismatch"
            } else {
                "absent"
            };
            format!(
                "{}\t{}\t{}\t{}\t{}\tsha256:{}\n",
                status.name,
                state,
                status.version.as_deref().into_iter().collect::<String>(),
                status.shipped_bytes.map(|bytes| bytes.to_string()).into_iter().collect::<String>(),
                status
                    .installed_bytes
                    .map(|bytes| bytes.to_string())
                    .into_iter()
                    .collect::<String>(),
                status.pinned_digest
            )
        })
        .collect()
}
