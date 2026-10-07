use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;
use clap::Subcommand;
use gitvane_core::conflict_agent::{self, PausedNodeTarget};
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error};
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};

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
const BUNDLE_COMMAND: &str = "agent.conflict.bundle";
const PROPOSAL_COMMAND: &str = "agent.conflict.proposal";
const DRAFT_COMMAND: &str = "agent.conflict.draft";
const DISCARD_COMMAND: &str = "agent.conflict.discard";
const ACCEPT_COMMAND: &str = "agent.conflict.accept";
const HEADLESS_HOST: &str = "persistent conflict agent run host";
const UNAVAILABLE_TEXT: &str = "unavailable";
const DISCARDED_TEXT: &str = "discarded";
const ACCEPTED_TEXT: &str = "accepted";
const PENDING_TEXT: &str = "pending";
const READY_TEXT: &str = "ready";
const MAX_HUMAN_FIELD_CHARS: usize = 160;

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
    let local = target.local().map_err(|_| unavailable())?;
    let repository = admit(local)?;
    if matches!(&command, ConflictCommand::Available) {
        return Output::new(
            AVAILABLE_COMMAND,
            &Option::<shared_types::ConflictAgentLane>::None,
            UNAVAILABLE_TEXT.to_owned(),
        );
    }
    if matches!(&command, ConflictCommand::Dispatch { .. }) {
        return Err(Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable { required: HEADLESS_HOST.to_owned() },
        }
        .into());
    }
    let root = data_dir::app_data_dir()?;
    let store = Arc::new(store::open_peer_sql_store(&root)?);
    match command {
        ConflictCommand::Available | ConflictCommand::Dispatch { .. } => Err(unavailable()),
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

fn admit(local: &Local) -> Result<ConflictAgentAdmission, Failure> {
    let scope = local.scope();
    let admission = scope.admit(local.path()).map_err(|_| unavailable())?;
    ConflictAgentAdmission::new(scope, admission).map_err(Failure::from)
}

fn isolated_services(local: &Local, store: Arc<SqlStore>) -> Result<RunServices, Failure> {
    let leases = agents::LeaseService::new(
        DEFAULT_RUN_CAPACITY,
        Arc::new(agents::SystemLeaseClock::default()),
    )
    .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    Ok(RunServices::new_isolated_no_accounts(
        local.scope(),
        store,
        GitScheduler::default(),
        Arc::new(leases),
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::from_host_environment(),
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
