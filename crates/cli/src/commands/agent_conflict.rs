use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Remote, Target};
use crate::views;
use clap::Subcommand;
use gitvane_core::agent_tooling::{SharedMcpHost, tooling_service};
use gitvane_core::conflict_agent::{self, PausedNodeTarget};
use gitvane_core::conflict_host::{HostClient, HostDispatchError};
use gitvane_core::model_providers;
use serde::Serialize;
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error, ErrorClass};
use shared_types::ConflictAgentLane;
use shared_types::agent_runtime::{AgentRun, AgentRunId, RunState};
use std::sync::Arc;
use std::time::Duration;
use store::SqlStore;
use workspace_runtime::agent_bus::{BusReconcileReport, BusReconciler, BusService};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};

const BUS_RECONCILE_RETRYING: &str = "agent bus cross-process reconcile failed, retrying";
const AVAILABLE_ABOUT: &str = "Show whether a conflict agent lane is available";
const BUNDLE_ABOUT: &str = "Show the sealed conflicts for a paused stack node";
const DISPATCH_ABOUT: &str = "Dispatch an agent for a paused stack node";
const PROPOSAL_ABOUT: &str = "Read an agent proposal for a paused stack node";
const DRAFT_ABOUT: &str = "Show the latest conflict agent draft";
const DISCARD_ABOUT: &str = "Discard a conflict agent proposal";
const ACCEPT_ABOUT: &str = "Accept a conflict agent proposal";
const OPERATION_ID_HELP: &str = "Paused stack operation identifier";
const BRANCH_NAME_HELP: &str = "Paused stack branch name";
const ACCOUNT_ID_HELP: &str = "Model account identifier";
const MODEL_ID_HELP: &str = "Model identifier";
const RUN_ID_HELP: &str = "Conflict agent run identifier";
const ACCEPTED_HELP: &str = "Confirm acceptance of the validated proposal";
const AVAILABLE_COMMAND: &str = "agent.conflict.available";
const DISPATCH_COMMAND: &str = "agent.conflict.dispatch";
const BUNDLE_COMMAND: &str = "agent.conflict.bundle";
const PROPOSAL_COMMAND: &str = "agent.conflict.proposal";
const DRAFT_COMMAND: &str = "agent.conflict.draft";
const DISCARD_COMMAND: &str = "agent.conflict.discard";
const ACCEPT_COMMAND: &str = "agent.conflict.accept";
const HEADLESS_HOST: &str = "persistent conflict agent run host";
const DAEMON_HOST_MISSING: &str = "no running daemon grants this repository";
const UNAVAILABLE_TEXT: &str = "unavailable";
const DISCARDED_TEXT: &str = "discarded";
const ACCEPTED_TEXT: &str = "accepted";
const PENDING_TEXT: &str = "pending";
const READY_TEXT: &str = "ready";
const MAX_HUMAN_FIELD_CHARS: usize = 160;
pub(crate) const RUN_SETTLEMENT_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Serialize)]
#[serde(tag = "status", content = "lane", rename_all = "camelCase")]
enum ConflictAvailability {
    Available(ConflictAgentLane),
    Unavailable,
}

#[derive(Clone, Copy)]
pub enum DispatchResponse {
    Submitted,
    Settled,
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum ConflictCommand {
    #[command(about = AVAILABLE_ABOUT)]
    Available,
    #[command(about = BUNDLE_ABOUT)]
    Bundle {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
    },
    #[command(about = DISPATCH_ABOUT)]
    Dispatch {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
        #[arg(help = ACCOUNT_ID_HELP)]
        account_id: String,
        #[arg(help = MODEL_ID_HELP)]
        model_id: String,
    },
    #[command(about = PROPOSAL_ABOUT)]
    Proposal {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
        #[arg(help = RUN_ID_HELP)]
        run_id: String,
    },
    #[command(about = DRAFT_ABOUT)]
    Draft {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
    },
    #[command(about = DISCARD_ABOUT)]
    Discard {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
        #[arg(help = RUN_ID_HELP)]
        run_id: String,
    },
    #[command(about = ACCEPT_ABOUT)]
    Accept {
        #[arg(help = OPERATION_ID_HELP)]
        operation_id: String,
        #[arg(help = BRANCH_NAME_HELP)]
        branch_name: String,
        #[arg(help = RUN_ID_HELP)]
        run_id: String,
        #[arg(long, help = ACCEPTED_HELP)]
        accepted: bool,
    },
}

pub async fn run(command: ConflictCommand, target: &Target) -> Result<Output, Failure> {
    let command = match command {
        ConflictCommand::Dispatch { operation_id, branch_name, account_id, model_id } => {
            match target {
                Target::Remote(_) => {
                    let run = target
                        .conflict_dispatch(operation_id, branch_name, account_id, model_id)
                        .await?;
                    return dispatch_output(&run);
                }
                Target::Local(local) => {
                    let root = data_dir::app_data_dir()?;
                    if let Some(host) = HostClient::discover(root.clone()).await? {
                        let dispatched = host
                            .dispatch(
                                local.path().to_path_buf(),
                                operation_id.clone(),
                                branch_name.clone(),
                                account_id.clone(),
                                model_id.clone(),
                            )
                            .await;
                        if !dispatched.as_ref().is_err_and(HostDispatchError::repository_not_open) {
                            let run = dispatched.map_err(host_dispatch_error)?;
                            let store =
                                store::open_peer_sql_store(&root).map_err(|_| unavailable())?;
                            return wait_for_persisted_run_settlement(
                                &store,
                                local,
                                run.run_id,
                                async {
                                    loop {
                                        tokio::time::sleep(RUN_SETTLEMENT_POLL_INTERVAL).await;
                                        if host.ping().await.is_err() {
                                            return;
                                        }
                                    }
                                },
                            )
                            .await;
                        }
                    }
                    let remote = Remote::discover_for_repository(local.path())
                        .await?
                        .ok_or(Error::RemoteTransport { reason: DAEMON_HOST_MISSING })?;
                    let run = remote
                        .conflict_dispatch(operation_id, branch_name, account_id, model_id)
                        .await?;
                    let store = store::open_peer_sql_store(&root).map_err(|_| unavailable())?;
                    return wait_for_persisted_run_settlement(
                        &store,
                        local,
                        run.run_id,
                        remote.disconnected(),
                    )
                    .await;
                }
            }
        }
        command => command,
    };
    let local = target.local().map_err(|_| unavailable())?;
    if matches!(&command, ConflictCommand::Available) {
        let services = initialize_host_for_local(local).await?;
        return run_with_services(
            command,
            local,
            Some(services.as_ref()),
            DispatchResponse::Settled,
        )
        .await;
    }
    run_with_services(command, local, None, DispatchResponse::Settled).await
}

pub async fn run_with_services(
    command: ConflictCommand,
    local: &Local,
    services: Option<&RunServices>,
    response: DispatchResponse,
) -> Result<Output, Failure> {
    let repository = admit(local)?;
    if matches!(&command, ConflictCommand::Available) {
        let services = services.ok_or_else(host_unavailable)?;
        let availability = match available_lane(services).await? {
            Some(lane) => ConflictAvailability::Available(lane),
            None => ConflictAvailability::Unavailable,
        };
        let text = match &availability {
            ConflictAvailability::Available(lane) => {
                format!("{}\t{}", field(&lane.account_id), field(&lane.model_id))
            }
            ConflictAvailability::Unavailable => UNAVAILABLE_TEXT.to_owned(),
        };
        return Output::new(AVAILABLE_COMMAND, &availability, text);
    }
    if matches!(&command, ConflictCommand::Dispatch { .. }) && services.is_none() {
        return Err(host_unavailable());
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    match command {
        ConflictCommand::Available => Err(unavailable()),
        ConflictCommand::Dispatch { operation_id, branch_name, account_id, model_id } => {
            let services = services.ok_or_else(host_unavailable)?;
            let run = conflict_agent::dispatch(
                store.as_ref(),
                services,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
                account_id,
                model_id,
                || repository.validate(),
            )
            .await?;
            respond_to_dispatch(services, run, response).await
        }
        ConflictCommand::Bundle { operation_id, branch_name } => {
            let bundle =
                conflict_agent::bundle(store.as_ref(), &repository, operation_id, &branch_name)
                    .await?;
            let text = format!(
                "{}\t{}\t{} paths",
                field(bundle.node().operation_id.as_str()),
                field(&bundle.node().branch_name),
                bundle.paths().len()
            );
            Output::new(BUNDLE_COMMAND, &bundle, text)
        }
        ConflictCommand::Proposal { operation_id, branch_name, run_id } => {
            let services = isolated_services(local, Arc::clone(&store))?;
            let proposal = conflict_agent::proposal(
                Arc::clone(&store),
                &services,
                &root,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
                parse_run_id(run_id)?,
            )
            .await?;
            let text = format!(
                "{}\t{}\t{} resolutions",
                field(proposal.node.operation_id.as_str()),
                field(&proposal.node.branch_name),
                proposal.resolutions.len()
            );
            Output::new(PROPOSAL_COMMAND, &proposal, text)
        }
        ConflictCommand::Draft { operation_id, branch_name } => {
            let draft = conflict_agent::latest_draft(
                store.as_ref(),
                &repository,
                operation_id,
                &branch_name,
            )
            .await?;
            let text = match &draft {
                Some(draft) => format!(
                    "{}\t{}",
                    draft.run_id,
                    if draft.proposal.is_some() { READY_TEXT } else { PENDING_TEXT }
                ),
                None => UNAVAILABLE_TEXT.to_owned(),
            };
            Output::new(DRAFT_COMMAND, &draft, text)
        }
        ConflictCommand::Discard { operation_id, branch_name, run_id } => {
            let run_id = parse_run_id(run_id)?;
            conflict_agent::discard_draft(
                store.as_ref(),
                &repository,
                &operation_id,
                &branch_name,
                run_id,
            )
            .await?;
            Output::new(DISCARD_COMMAND, &(), format!("{}\t{DISCARDED_TEXT}", run_id))
        }
        ConflictCommand::Accept { operation_id, branch_name, run_id, accepted } => {
            if !accepted {
                return Err(Error::ConflictAgentRefused {
                    reason: ConflictAgentRefusal::AcceptanceRequired,
                }
                .into());
            }
            let run_id = parse_run_id(run_id)?;
            local
                .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
                    context.checkpoint()?;
                    if canonical.to_str().ok_or_else(unavailable_error)?
                        != repository.canonical()?
                    {
                        return Err(unavailable_error());
                    }
                    gitvane_core::stack_journal::block_on(conflict_agent::accept_stored(
                        store.as_ref(),
                        &repository,
                        operation_id,
                        branch_name,
                        run_id,
                        accepted,
                    ))
                })
                .await?;
            Output::new(ACCEPT_COMMAND, &(), format!("{}\t{ACCEPTED_TEXT}", run_id))
        }
    }
}

pub async fn respond_to_dispatch(
    services: &RunServices,
    run: AgentRun,
    response: DispatchResponse,
) -> Result<Output, Failure> {
    match response {
        DispatchResponse::Submitted => dispatch_output(&run),
        DispatchResponse::Settled => wait_for_run_settlement(services, run.run_id).await,
    }
}

fn dispatch_output(run: &AgentRun) -> Result<Output, Failure> {
    Output::new(DISPATCH_COMMAND, run, format!("{}\t{:?}", run.run_id, run.state))
}

fn settled_dispatch_output(run: &AgentRun) -> Result<Output, Failure> {
    let output = dispatch_output(run)?;
    Ok(if run.state == RunState::Completed {
        output
    } else {
        output.with_exit_class(ErrorClass::Refused)
    })
}

pub async fn wait_for_persisted_run_settlement(
    store: &SqlStore,
    local: &Local,
    run_id: AgentRunId,
    host_lost: impl std::future::Future<Output = ()>,
) -> Result<Output, Failure> {
    let repository_id = local.common_directory().to_str().ok_or_else(unavailable)?;
    tokio::pin!(host_lost);
    loop {
        local.scope().admit(local.path()).map_err(|_| unavailable())?;
        let run = store.get_agent_run(run_id).await.map_err(|_| unavailable())?.run;
        if run.repository_id != repository_id {
            return Err(unavailable());
        }
        if settled(&run) {
            return settled_dispatch_output(&run);
        }
        tokio::select! {
            () = &mut host_lost => return Err(host_unavailable()),
            () = tokio::time::sleep(RUN_SETTLEMENT_POLL_INTERVAL) => {}
        }
    }
}

pub(crate) fn settled(run: &AgentRun) -> bool {
    matches!(
        run.state,
        RunState::Completed
            | RunState::Failed
            | RunState::Cancelled
            | RunState::Paused
            | RunState::RecoveryBlocked
    )
}

pub async fn wait_for_run_settlement(
    services: &RunServices,
    run_id: AgentRunId,
) -> Result<Output, Failure> {
    loop {
        let run = services.get(run_id).await?;
        if settled(&run) {
            return settled_dispatch_output(&run);
        }
        tokio::time::sleep(RUN_SETTLEMENT_POLL_INTERVAL).await;
    }
}

async fn available_lane(
    services: &RunServices,
) -> Result<Option<shared_types::ConflictAgentLane>, Failure> {
    let Some(family) = services.conflict_model_family()? else {
        return Ok(None);
    };
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    let profile_root = model_providers::model_provider_profile_root(&root);
    let snapshot = model_providers::snapshot_with_probe(store, &profile_root).await?;
    Ok(conflict_agent::eligible_conflict_lane(&snapshot, &family))
}

pub struct ConflictHost {
    services: Arc<RunServices>,
    reconciler: BusReconciler,
}

impl ConflictHost {
    pub fn services(&self) -> &RunServices {
        self.services.as_ref()
    }

    pub async fn shutdown(mut self) -> Result<(), Error> {
        self.reconciler.stop().await
    }
}

pub async fn initialize_host(global: &GlobalArgs) -> Result<ConflictHost, Failure> {
    let target = Target::open(global).await.map_err(|_| unavailable())?;
    let local = target.local().map_err(|_| unavailable())?;
    let services = initialize_host_for_local(local).await?;
    let report: BusReconcileReport = Arc::new(|error: &Error| {
        eprintln!("{BUS_RECONCILE_RETRYING}: {}", Failure::from(error).message());
    });
    let reconciler =
        services.bus().ok_or_else(host_unavailable)?.spawn_cross_process_reconciler(report)?;
    Ok(ConflictHost { services, reconciler })
}

async fn initialize_host_for_local(local: &Local) -> Result<Arc<RunServices>, Failure> {
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_cli_bus_sql_store(&root)?);
    let repository_id = local.common_directory().to_str().ok_or_else(host_unavailable)?;
    let scope = local.scope();
    let scheduler = GitScheduler::new(Default::default())?;
    let leases = Arc::new(
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .map_err(|_| host_unavailable())?,
    );
    let bus = BusService::new(store.bus()?);
    let tooling = tooling_service(Arc::clone(&scope), Arc::clone(&store));
    let host = Arc::new(SharedMcpHost::new(
        tooling.tooling(),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&store),
        Some(bus.clone()),
        Arc::new(CodeIndexService::new(root.clone())),
    ));
    let resource_dir = gitvane_core::agent_run_setup::discover_packaged_resource_directory();
    let (services, _) = gitvane_core::agent_run_setup::initialize_run_services(
        store,
        &root,
        resource_dir,
        scope,
        scheduler,
        leases,
        gitvane_core::agent_run_setup::RunServiceIntegrations {
            mcp_host: host,
            bus: Some(bus),
            isolation_probe: None,
        },
    )
    .map_err(|_| host_unavailable())?;
    let services = Arc::new(
        services.as_ref().clone().with_reconciliation_repository(repository_id.to_owned()),
    );
    services.reconcile().await.map_err(|_| host_unavailable())?;
    Ok(services)
}

fn host_unavailable() -> Failure {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: HEADLESS_HOST.to_owned(),
            micro_vm_refusal: None,
        },
    }
    .into()
}

fn host_dispatch_error(error: HostDispatchError) -> Failure {
    match error {
        HostDispatchError::Unavailable(error) => error.into(),
        HostDispatchError::Failure(failure) => Failure::Host {
            code: failure.code,
            class: failure.class.into(),
            message: failure.message,
        },
    }
}

fn admit(local: &Local) -> Result<ConflictAgentAdmission, Failure> {
    let scope = local.scope();
    let admission = scope.admit(local.path()).map_err(|_| unavailable())?;
    ConflictAgentAdmission::new(scope, admission).map_err(Failure::from)
}

fn isolated_services(local: &Local, store: Arc<SqlStore>) -> Result<RunServices, Failure> {
    let leases =
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let launch = RunLaunchConfig::from_store_and_host_environment(store.as_ref())?;
    Ok(RunServices::new_isolated_no_accounts(
        local.scope(),
        store,
        GitScheduler::new(Default::default())?,
        Arc::new(leases),
        DEFAULT_RUN_CAPACITY,
        launch,
    )?)
}

fn parse_run_id(value: String) -> Result<AgentRunId, Failure> {
    AgentRunId::try_from(value).map_err(Failure::from)
}

fn field(value: &str) -> String {
    views::sanitize(&value.chars().take(MAX_HUMAN_FIELD_CHARS).collect::<String>())
}

fn unavailable_error() -> Error {
    Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
}

fn unavailable() -> Failure {
    unavailable_error().into()
}
