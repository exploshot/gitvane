use std::sync::Arc;

use clap::{Subcommand, ValueEnum};
use gitvane_core::companion::{CompanionHost, allow_companion, pairing_code, revoke_companion};
use gitvane_core::team_document_endpoint::{bind_team_endpoint, local_key_vault};
use providers::companion_iroh::CompanionService;
use shared_errors::Error;
use shared_types::companion::{CompanionCapability, CompanionDevice, PairingLink};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::team_identity::local_device;

use crate::GlobalArgs;
use crate::commands::review_local;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};

const LIST_COMMAND: &str = "companion.list";
const ALLOW_COMMAND: &str = "companion.allow";
const DENY_COMMAND: &str = "companion.deny";
const REVOKE_COMMAND: &str = "companion.revoke";
const SERVE_COMMAND: &str = "companion.serve";
const LIST_ABOUT: &str = "List paired phones and what each may do";
const ALLOW_ABOUT: &str = "Allow a paired phone one kind of action";
const DENY_ABOUT: &str = "Stop allowing a paired phone one kind of action";
const REVOKE_ABOUT: &str = "Revoke a paired phone and disconnect it";
const SERVE_ABOUT: &str = "Serve this repository to paired phones until interrupted";
const DEVICE_HELP: &str = "Phone identity as 64 hex characters";
const PAIR_HELP: &str = "Print a pairing code that one new phone may use";
const SERVING: &str = "serving paired phones as ";
const QUIET_MODULES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Capability {
    Approvals,
    CancelRuns,
}

impl From<Capability> for CompanionCapability {
    fn from(value: Capability) -> Self {
        match value {
            Capability::Approvals => Self::DecideApprovals,
            Capability::CancelRuns => Self::CancelRuns,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum CompanionCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = ALLOW_ABOUT)]
    Allow {
        #[arg(value_parser = crate::parse_text, help = DEVICE_HELP)]
        device: String,
        capability: Capability,
    },
    #[command(about = DENY_ABOUT)]
    Deny {
        #[arg(value_parser = crate::parse_text, help = DEVICE_HELP)]
        device: String,
        capability: Capability,
    },
    #[command(about = REVOKE_ABOUT)]
    Revoke {
        #[arg(value_parser = crate::parse_text, help = DEVICE_HELP)]
        device: String,
    },
    #[command(about = SERVE_ABOUT)]
    Serve {
        #[arg(long, help = PAIR_HELP)]
        pair: bool,
    },
}

pub async fn run(command: CompanionCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        CompanionCommand::List => {
            let devices = store::list_companion_devices(&local_store()?)?;
            let text = devices.iter().map(device_line).collect::<String>();
            Output::new(LIST_COMMAND, &devices, text)
        }
        CompanionCommand::Allow { device, capability } => {
            let device = allow_companion(&local_store()?, &device, capability.into(), true)?;
            Output::new(ALLOW_COMMAND, &device, device_line(&device))
        }
        CompanionCommand::Deny { device, capability } => {
            let device = allow_companion(&local_store()?, &device, capability.into(), false)?;
            Output::new(DENY_COMMAND, &device, device_line(&device))
        }
        CompanionCommand::Revoke { device } => {
            revoke_companion(&local_store()?, &device)?;
            Output::new(REVOKE_COMMAND, &device, format!("{device}\n"))
        }
        CompanionCommand::Serve { pair } => {
            let target = Target::open(global).await?;
            let served = match target.local() {
                Ok(local) => serve(local, pair).await,
                Err(failure) => Err(failure),
            };
            Failure::settle(served, target.close().await)
        }
    }
}

fn local_store() -> Result<store::SqlStore, Failure> {
    Ok(store::open_peer_sql_store(&data_dir::app_data_dir()?)?)
}

fn device_line(device: &CompanionDevice) -> String {
    let allowed = device
        .capabilities
        .iter()
        .map(|capability| match capability {
            CompanionCapability::DecideApprovals => " approvals",
            CompanionCapability::CancelRuns => " cancel-runs",
        })
        .collect::<String>();
    format!("{} {} read{allowed}\n", device.id, device.name)
}

async fn serve(local: &Local, pair: bool) -> Result<Output, Failure> {
    let store = Arc::new(local_store()?);
    let services = review_local::services(local, Arc::clone(&store), None);
    let session = DashboardSession::open_admitted(store, local.scope(), local.mutation_gate())?;
    let host = Arc::new(CompanionHost::new(Arc::new(session), Arc::new(move || services.clone())));
    let key = local_device(&local_key_vault())?;
    let (endpoint, _) = bind_team_endpoint(&key, || Ok(Vec::new())).await?;
    let served = async {
        if pair {
            let (relay, addresses) = endpoint.companion_routes().await;
            let link = host.open_pairing(&key.device_id(), relay, addresses)?;
            eprintln!("{}", pairing_text(&link)?);
        }
        eprintln!("{SERVING}{}", endpoint.id());
        let service: Arc<dyn CompanionService> = Arc::<CompanionHost>::clone(&host);
        tokio::select! {
            served = endpoint.serve_companions(service) => served,
            interrupt = tokio::signal::ctrl_c() => {
                interrupt.map_err(|error| Error::Ipc { detail: error.to_string() })
            }
        }
    }
    .await;
    let node = endpoint.id();
    endpoint.close().await;
    served?;
    Output::new(SERVE_COMMAND, &node, format!("{node}\n"))
}

fn pairing_text(link: &PairingLink) -> Result<String, Error> {
    let code = pairing_code(link)?;
    let side = code.len() + 2 * QUIET_MODULES;
    let dark = |line: usize, column: usize| {
        let module = |index: usize| index.checked_sub(QUIET_MODULES);
        module(line)
            .zip(module(column))
            .and_then(|(line, column)| code.get(line)?.get(column).copied())
            == Some(true)
    };
    let mut text = String::new();
    for line in (0..side).step_by(2) {
        text.extend((0..side).map(|column| match (dark(line, column), dark(line + 1, column)) {
            (false, false) => '\u{2588}',
            (false, true) => '\u{2580}',
            (true, false) => '\u{2584}',
            (true, true) => ' ',
        }));
        text.push('\n');
    }
    text.push_str(&link.url()?);
    Ok(text)
}
