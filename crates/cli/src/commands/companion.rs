use std::io;
use std::sync::Arc;

use clap::{Subcommand, ValueEnum};
use gitvane_core::companion::{
    CompanionHost, DeviceRoutesSource, PairingStage, PhoneRegistration, allow_companion,
    pairing_code, revoke_companion,
};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::team_document_endpoint::{bind_team_endpoint, local_key_vault};
use providers::companion_iroh::CompanionService;
use providers::team_document_iroh::{EndpointStatus, RelayMissing};
use providers::transport::SpendCaller;
use serde::Serialize;
use shared_errors::{CompanionRejection, Error};
use shared_types::companion::{
    CompanionActionRecord, CompanionCapability, CompanionDevice, CompanionOutcome, PairingLink,
};
use tokio::sync::{broadcast, oneshot};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::interrupt::Signals;
use workspace_runtime::team_identity::local_device;

use crate::GlobalArgs;
use crate::commands::{history, review_local};
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};

const LIST_COMMAND: &str = "companion.list";
const ALLOW_COMMAND: &str = "companion.allow";
const DENY_COMMAND: &str = "companion.deny";
const REVOKE_COMMAND: &str = "companion.revoke";
const SERVE_COMMAND: &str = "companion.serve";
const LIST_ABOUT: &str = "List paired companions, what each may do and what they did";
const ALLOW_ABOUT: &str = "Allow a paired companion one kind of action";
const DENY_ABOUT: &str = "Stop allowing a paired companion one kind of action";
const REVOKE_ABOUT: &str = "Revoke a paired companion and disconnect it";
const SERVE_ABOUT: &str = "Serve this repository to paired companions until interrupted";
const DEVICE_HELP: &str = "Phone identity as 64 hex characters";
const PAIR_HELP: &str = "Print a pairing code for one new companion and ask before it is paired";
const RELAY_NOT_OFFERED: &str = "relay: the account server offers none";
const RELAY_UNREACHABLE: &str = "relay: the account server cannot be reached";
const SERVING: &str = "serving paired companions as ";
const PAIR_NEEDS_TERMINAL: &str = "pairing asks for a confirmation and needs a terminal";
const PAIR_PROMPT: &str =
    "Pair this companion? Confirm only if it shows the same fingerprint [y/N] ";
const GIVEN_NAME: &str = "name given by the companion: ";
pub(crate) const PAIR_CONFIRM: &str = "y";
const PAIR_CONFIRMED: &str = "companion paired";
const PAIR_DECLINED: &str = "companion rejected";
const PAIR_ENDED: &str = "the pairing code expired or the companion left";
const RELAY_KEEPS_PHONE: &str = "the relay may still let the companion connect; a running GitVane removes it, otherwise run this command again or sign out and in again: ";
const PHONE_NOT_PAIRED: &str =
    "the companion is not paired with this computer; only its removal at the relay is tried again";
const ACTIONS_NOT_SHOWN: &str = "companion actions were not shown here";
const QUIET_MODULES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Capability {
    Approvals,
    CancelRuns,
    SteerRuns,
    Reviews,
    ToolOutput,
    ToolCalls,
    ReviewComments,
    PullRequests,
    Merge,
    Issues,
    LocalChanges,
    RemoteSync,
    DeleteRewrite,
    Overwrite,
    StartAgents,
}

impl From<Capability> for CompanionCapability {
    fn from(value: Capability) -> Self {
        match value {
            Capability::Approvals => Self::DecideApprovals,
            Capability::CancelRuns => Self::CancelRuns,
            Capability::SteerRuns => Self::SteerRuns,
            Capability::Reviews => Self::SubmitReviews,
            Capability::ToolOutput => Self::ReadToolOutput,
            Capability::ToolCalls => Self::DecideToolCalls,
            Capability::ReviewComments => Self::WriteReviews,
            Capability::PullRequests => Self::ManagePullRequests,
            Capability::Merge => Self::MergePullRequests,
            Capability::Issues => Self::WriteIssues,
            Capability::LocalChanges => Self::ChangeRepository,
            Capability::RemoteSync => Self::SyncRepository,
            Capability::DeleteRewrite => Self::RewriteRepository,
            Capability::Overwrite => Self::OverwriteRemote,
            Capability::StartAgents => Self::StartAgents,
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

#[derive(Serialize)]
struct Phones {
    devices: Vec<CompanionDevice>,
    actions: Vec<CompanionActionRecord>,
}

pub async fn run(command: CompanionCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        CompanionCommand::List => {
            let store = local_store()?;
            let phones = Phones {
                devices: store::list_companion_devices(&store)?,
                actions: store::list_companion_actions(&store, None)?,
            };
            let devices = phones.devices.iter().map(device_line);
            let text = devices.chain(phones.actions.iter().map(action_line)).collect::<String>();
            Output::new(LIST_COMMAND, &phones, text)
        }
        CompanionCommand::Allow { device, capability } => {
            let device = allow_companion(&local_store()?, &device, &[capability.into()], true)?;
            Output::new(ALLOW_COMMAND, &device, device_line(&device))
        }
        CompanionCommand::Deny { device, capability } => {
            let device = allow_companion(&local_store()?, &device, &[capability.into()], false)?;
            Output::new(DENY_COMMAND, &device, device_line(&device))
        }
        CompanionCommand::Revoke { device } => {
            let store = Arc::new(local_store()?);
            match revoke_companion(&store, &device) {
                Err(Error::Companion { reason: CompanionRejection::NotPaired }) => {
                    eprintln!("{PHONE_NOT_PAIRED}");
                }
                revoked => revoked?,
            }
            if let Err(error) = unregister_phone(store).await {
                eprintln!("{RELAY_KEEPS_PHONE}{error}");
            }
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

async fn unregister_phone(store: Arc<store::SqlStore>) -> Result<(), Error> {
    let account = GitVaneAccountRelay::from_environment(crate::BUILD_ACCOUNT_RELAY_URL)?;
    let mut registration = PhoneRegistration::new(store, Arc::new(account));
    registration.phone_revoked();
    registration.refresh().await
}

fn local_store() -> Result<store::SqlStore, Failure> {
    Ok(store::open_peer_sql_store(&data_dir::app_data_dir()?)?)
}

fn capability_name(capability: CompanionCapability) -> &'static str {
    match capability {
        CompanionCapability::DecideApprovals => "approvals",
        CompanionCapability::CancelRuns => "cancel-runs",
        CompanionCapability::SteerRuns => "steer-runs",
        CompanionCapability::SubmitReviews => "reviews",
        CompanionCapability::ReadToolOutput => "tool-output",
        CompanionCapability::DecideToolCalls => "tool-calls",
        CompanionCapability::WriteReviews => "review-comments",
        CompanionCapability::ManagePullRequests => "pull-requests",
        CompanionCapability::MergePullRequests => "merge",
        CompanionCapability::WriteIssues => "issues",
        CompanionCapability::ChangeRepository => "local-changes",
        CompanionCapability::SyncRepository => "remote-sync",
        CompanionCapability::RewriteRepository => "delete-rewrite",
        CompanionCapability::OverwriteRemote => "overwrite",
        CompanionCapability::StartAgents => "start-agents",
    }
}

fn action_line(action: &CompanionActionRecord) -> String {
    let decision = match action.approve {
        Some(true) => " approve",
        Some(false) => " reject",
        None => "",
    };
    let outcome = match &action.outcome {
        CompanionOutcome::Started => "started",
        CompanionOutcome::Done => "done",
        CompanionOutcome::Failed { code } => code.as_str(),
        CompanionOutcome::Noted { .. } => "done with a note",
        CompanionOutcome::RunStarted { .. } | CompanionOutcome::FlowStarted { .. } => {
            "started agent"
        }
    };
    format!(
        "action {} {} {:?} {}{decision} {} {outcome}\n",
        action.at_ms,
        action.fingerprint,
        action.name,
        capability_name(action.capability),
        action.target
    )
}

fn device_line(device: &CompanionDevice) -> String {
    let allowed = device
        .capabilities
        .iter()
        .map(|capability| format!(" {}", capability_name(*capability)))
        .collect::<String>();
    let active = device.last_active_ms.map_or_else(String::new, |at| format!(" active={at}"));
    format!("{} {} {} read{allowed}{active}\n", device.id, device.fingerprint, device.name)
}

fn endpoint_lines(endpoint: &EndpointStatus) -> String {
    let addresses = endpoint.addresses.iter().map(|address| format!("address {address}\n"));
    let relays = endpoint.relays.iter().map(|(url, connected)| {
        format!("relay {url} {}\n", if *connected { "connected" } else { "disconnected" })
    });
    std::iter::once(format!("{SERVING}{}\n", endpoint.fingerprint))
        .chain(addresses)
        .chain(relays)
        .chain(endpoint.relay_missing.map(|missing| {
            let reason = match missing {
                RelayMissing::NotOffered => RELAY_NOT_OFFERED,
                RelayMissing::Unreachable => RELAY_UNREACHABLE,
            };
            format!("{reason}\n")
        }))
        .collect()
}

pub(crate) async fn read_answer() -> Result<String, Error> {
    let (answered, answer) = oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = io::stdin().read_line(&mut line).map(|_| line);
        if answered.send(read).is_err() {
            eprintln!("{PAIR_ENDED}");
        }
    });
    let failed = |detail: String| Error::Ipc { detail };
    answer
        .await
        .map_err(|error| failed(error.to_string()))?
        .map_err(|error| failed(error.to_string()))
}

async fn confirm_phone(host: &CompanionHost) -> Result<&'static str, Error> {
    let mut stage = host.pairing();
    while let Some(PairingStage::Scan(_)) = &stage {
        stage = host.next_pairing(stage.as_ref()).await;
    }
    let Some(PairingStage::Confirm(phone)) = stage else {
        return Ok(PAIR_ENDED);
    };
    eprint!("fingerprint {}\n{GIVEN_NAME}{:?}\n{PAIR_PROMPT}", phone.fingerprint, phone.name);
    let asked = PairingStage::Confirm(phone.clone());
    let answer = tokio::select! {
        answer = read_answer() => answer?,
        _ = host.next_pairing(Some(&asked)) => return Ok(PAIR_ENDED),
    };
    if answer.trim().eq_ignore_ascii_case(PAIR_CONFIRM) {
        host.confirm_pairing(&phone.id).await?;
        return Ok(PAIR_CONFIRMED);
    }
    host.decline_pairing(&phone.id)?;
    Ok(PAIR_DECLINED)
}

async fn print_actions(mut actions: broadcast::Receiver<CompanionActionRecord>) {
    loop {
        match actions.recv().await {
            Ok(action) => eprint!("{}", action_line(&action)),
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                eprintln!("{missed} {ACTIONS_NOT_SHOWN}");
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

async fn serve(local: &Local, pair: bool) -> Result<Output, Failure> {
    if pair {
        history::require_terminal(PAIR_NEEDS_TERMINAL)?;
    }
    let store = Arc::new(local_store()?);
    let instance = store::CacheInstance::cli()?;
    let (cache, _) = store::open_cache_store(&data_dir::app_data_dir()?, &instance)?;
    store.attach_issue_cache(Arc::new(cache))?;
    let services = review_local::services(local, Arc::clone(&store), None);
    let providers =
        Arc::new(ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::Cli)?);
    let session =
        DashboardSession::open_admitted(Arc::clone(&store), local.scope(), local.mutation_gate())?;
    let runs = Arc::new(move || services.clone());
    let key = local_device(&local_key_vault())?;
    let (endpoint, _) =
        bind_team_endpoint(&key, || Ok(Vec::new()), None, store, crate::BUILD_ACCOUNT_RELAY_URL)
            .await?;
    let endpoint = Arc::new(endpoint);
    let own = key.device_id();
    let routes_endpoint = Arc::clone(&endpoint);
    let routes: DeviceRoutesSource = Arc::new(move || {
        let endpoint = Arc::clone(&routes_endpoint);
        Box::pin(async move {
            let (relay, addresses) = endpoint.companion_routes().await;
            Ok((own, relay, addresses))
        })
    });
    let host = Arc::new(CompanionHost::new(Arc::new(session), runs, providers, routes));
    let account = Arc::new(GitVaneAccountRelay::from_environment(crate::BUILD_ACCOUNT_RELAY_URL)?);
    let served = async {
        if pair {
            let (relay, addresses) = endpoint.companion_routes().await;
            let link = host.open_pairing(&key.device_id(), relay, addresses)?;
            eprintln!("{}", pairing_text(&link)?);
        }
        eprint!("{}", endpoint_lines(&endpoint.status()));
        host.watch_repositories().await;
        let service: Arc<dyn CompanionService> = Arc::<CompanionHost>::clone(&host);
        let asked = async {
            if pair {
                match confirm_phone(&host).await {
                    Ok(outcome) => eprintln!("{outcome}"),
                    Err(error) => eprintln!("{error}"),
                }
            }
            std::future::pending::<Result<(), Error>>().await
        };
        let mut signals = Signals::listen()?;
        tokio::select! {
            () = print_actions(host.acted()) => Ok(()),
            () = host.keep_phones_registered(account) => Ok(()),
            served = endpoint.serve_companions(service) => served,
            asked = asked => asked,
            _ = signals.received() => Ok(()),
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
