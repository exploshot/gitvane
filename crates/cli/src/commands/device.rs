use clap::Subcommand;

use crate::data_dir;
use crate::reply::{Failure, Output};

const IDENTITY_COMMAND: &str = "device.identity";
const TRUST_COMMAND: &str = "device.trust";
const UNTRUST_COMMAND: &str = "device.untrust";
const LIST_COMMAND: &str = "device.list";
const IDENTITY_ABOUT: &str = "Show this device's team-document identity";
const TRUST_ABOUT: &str = "Trust a device so its signed team changes are accepted";
const UNTRUST_ABOUT: &str = "Stop accepting signed team changes from a device";
const LIST_ABOUT: &str = "List trusted devices";
const DEVICE_HELP: &str = "Device identity as 64 hex characters";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DeviceCommand {
    #[command(about = IDENTITY_ABOUT)]
    Identity,
    #[command(about = LIST_ABOUT)]
    List,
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

pub fn run(command: DeviceCommand) -> Result<Output, Failure> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    match command {
        DeviceCommand::Identity => {
            let identity = workspace_runtime::team_identity::device_identity(&store)?;
            Output::new(IDENTITY_COMMAND, &identity, format!("{}\n", identity.device_id))
        }
        DeviceCommand::List => {
            let devices = workspace_runtime::team_identity::trusted_devices(&store)?;
            let text =
                devices.trusted.iter().map(|device| format!("{device}\n")).collect::<String>();
            Output::new(LIST_COMMAND, &devices, text)
        }
        DeviceCommand::Trust { device } => {
            workspace_runtime::team_identity::trust(&store, &device)?;
            Output::new(TRUST_COMMAND, &device, format!("{device}\n"))
        }
        DeviceCommand::Untrust { device } => {
            let removed = workspace_runtime::team_identity::untrust(&store, &device)?;
            Output::new(UNTRUST_COMMAND, &removed, format!("{removed}\n"))
        }
    }
}
