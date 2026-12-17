use clap::Subcommand;

use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const IDENTITY_COMMAND: &str = "device.identity";
const TRUST_COMMAND: &str = "device.trust";
const UNTRUST_COMMAND: &str = "device.untrust";
const CHANGES_COMMAND: &str = "device.changes";
const REVERT_COMMAND: &str = "device.revert";
const CHANGES_ABOUT: &str = "List signed, attributed changes of a team document";
const REVERT_ABOUT: &str = "Revert one signed change of a team document";
const DOCUMENT_HELP: &str = "Team document name";
const CHANGE_HELP: &str = "Change identity as 64 hex characters";
const AGENT_HELP: &str = "Agent to attribute the change to";
const LIST_COMMAND: &str = "device.list";
const IDENTITY_ABOUT: &str = "Show this device's team-document identity";
const TRUST_ABOUT: &str = "Trust a device so its signed team changes are accepted";
const UNTRUST_ABOUT: &str = "Stop accepting signed team changes from a device";
const LIST_ABOUT: &str = "List trusted devices";
const SCOPED_ONLY: &str = "device command requires a repository";
const DEVICE_HELP: &str = "Device identity as 64 hex characters";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DeviceCommand {
    #[command(about = IDENTITY_ABOUT)]
    Identity,
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = CHANGES_ABOUT)]
    Changes {
        #[arg(value_parser = crate::parse_text, help = DOCUMENT_HELP)]
        document: String,
    },
    #[command(about = REVERT_ABOUT)]
    Revert {
        #[arg(value_parser = crate::parse_text, help = DOCUMENT_HELP)]
        document: String,
        #[arg(value_parser = crate::parse_text, help = CHANGE_HELP)]
        change: String,
        #[arg(long, value_parser = crate::parse_text, help = AGENT_HELP)]
        agent: Option<String>,
    },
    #[command(about = TRUST_ABOUT)]
    Trust {
        #[arg(value_parser = crate::parse_text, help = DEVICE_HELP)]
        device: String,
    },
    #[command(about = UNTRUST_ABOUT)]
    Untrust {
        #[arg(value_parser = crate::parse_text, help = DEVICE_HELP)]
        device: String,
    },
}

pub async fn run(command: DeviceCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        DeviceCommand::List | DeviceCommand::Trust { .. } | DeviceCommand::Untrust { .. } => {
            let target = Target::open(global).await?;
            let output = run_on_target(command, &target);
            let closed = target.close().await;
            Failure::settle(output, closed)
        }
        DeviceCommand::Identity | DeviceCommand::Changes { .. } | DeviceCommand::Revert { .. } => {
            run_unscoped(command)
        }
    }
}

pub fn run_on_target(command: DeviceCommand, target: &Target) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    let vault = gitvane_core::team_document_endpoint::local_key_vault();
    let admission = target.local()?.admission()?;
    match command {
        DeviceCommand::List => {
            let devices =
                workspace_runtime::team_identity::trusted_devices(&store, &vault, &admission)?;
            let text =
                devices.trusted.iter().map(|device| format!("{device}\n")).collect::<String>();
            Output::new(LIST_COMMAND, &devices, text)
        }
        DeviceCommand::Trust { device } => {
            workspace_runtime::team_identity::trust(&store, &admission, &device)?;
            Output::new(TRUST_COMMAND, &device, format!("{device}\n"))
        }
        DeviceCommand::Untrust { device } => {
            let removed =
                workspace_runtime::team_identity::untrust(&store, &vault, &admission, &device)?;
            Output::new(UNTRUST_COMMAND, &removed, format!("{removed}\n"))
        }
        DeviceCommand::Identity | DeviceCommand::Changes { .. } | DeviceCommand::Revert { .. } => {
            run_unscoped(command)
        }
    }
}

fn run_unscoped(command: DeviceCommand) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    let vault = gitvane_core::team_document_endpoint::local_key_vault();
    match command {
        DeviceCommand::Identity => {
            let identity = workspace_runtime::team_identity::device_identity(&vault)?;
            Output::new(IDENTITY_COMMAND, &identity, format!("{}\n", identity.device_id))
        }
        DeviceCommand::Changes { document } => {
            let changes = workspace_runtime::team_identity::list_changes(&store, &document)?;
            let text = changes
                .iter()
                .map(|change| {
                    let state = if change.reverted { "reverted" } else { "active" };
                    match &change.agent {
                        Some(agent) => {
                            format!("{} {} {} {}\n", change.id, change.device, agent, state)
                        }
                        None => format!("{} {} {}\n", change.id, change.device, state),
                    }
                })
                .collect::<String>();
            Output::new(CHANGES_COMMAND, &changes, text)
        }
        DeviceCommand::Revert { document, change, agent } => {
            let reverted = workspace_runtime::team_identity::revert_change(
                &store, &vault, &document, &change, agent,
            )?;
            Output::new(REVERT_COMMAND, &reverted, format!("{}\n", reverted.id))
        }
        DeviceCommand::List | DeviceCommand::Trust { .. } | DeviceCommand::Untrust { .. } => {
            Err(shared_errors::Error::Validation { reason: SCOPED_ONLY.to_owned() }.into())
        }
    }
}
