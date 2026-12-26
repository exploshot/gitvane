use shared_errors::{AccountRegistryRejection, Error, ModelKeyRefusal};
use shared_types::AgentCli;
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::agent_runtime::AgentRunId;
use shared_types::flow::FlowDefinition;
use workspace_runtime::agent_run_accounts::run_paid_by_key;
use workspace_runtime::flow_library;
use workspace_runtime::flows::{self, FlowAgent};

use crate::commands::agent::{AgentCommand, RunCommand, parse_run_request};
use crate::commands::flow::{FlowCommand, FlowEditCommand, FlowRunCommand, saved_definition};
use crate::reply::Failure;
use crate::{Command, GlobalArgs};

const PERSON_MUST_RELEASE: &str = "a person has to approve a release";
const ANTIGRAVITY_REFUSED: &str = "MCP tools cannot choose Antigravity for a run";

fn antigravity_refused() -> Error {
    Error::Validation { reason: ANTIGRAVITY_REFUSED.to_owned() }
}

fn invalid_account(reason: AccountRegistryRejection) -> Error {
    Error::AccountRegistry { reason }
}

fn admit_account(account: &AccountId) -> Result<(), Error> {
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let registry = store.load_configured_account_registry()?;
    match registry.accounts().iter().find(|profile| &profile.id == account) {
        Some(profile) if profile.tool == AccountToolKind::Antigravity => Err(antigravity_refused()),
        Some(profile) if !profile.paid_by_key() => Ok(()),
        Some(_) | None => Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::PersonMustChoose }),
    }
}

fn admit_provider(provider: &str) -> Result<(), Error> {
    match FlowAgent::parse(provider)? {
        FlowAgent::Account(account) => admit_account(&account),
        FlowAgent::Chosen { cli: AgentCli::Antigravity, .. } => Err(antigravity_refused()),
        FlowAgent::Automatic | FlowAgent::Chosen { .. } => Ok(()),
    }
}

fn admit_definition(definition: &FlowDefinition) -> Result<(), Error> {
    definition
        .nodes
        .iter()
        .filter_map(|node| node.settings.provider.as_deref())
        .try_for_each(admit_provider)
}

fn admit_resume(paid_by_key: bool) -> Result<(), Error> {
    if paid_by_key {
        Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::PersonMustResume })
    } else {
        Ok(())
    }
}

async fn admit_run_resume(run_id: &str) -> Result<(), Error> {
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let record = store.get_agent_run(AgentRunId::try_from(run_id.to_owned())?).await?;
    admit_resume(run_paid_by_key(&store, &record).await?)
}

async fn admit_flow_drive(id: &str) -> Result<(), Error> {
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let execution = store.get_flow_execution(id.to_owned()).await?;
    if execution.release.is_some() {
        return Err(Error::Validation { reason: PERSON_MUST_RELEASE.to_owned() });
    }
    Ok(())
}

async fn admit_flow_resume(id: &str) -> Result<(), Error> {
    admit_flow_drive(id).await?;
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let execution = store.get_flow_execution(id.to_owned()).await?;
    let run_ids = execution.nodes.iter().flat_map(|node| node.run_ids()).cloned().collect();
    admit_resume(store.any_run_spending(run_ids).await?)?;
    admit_definition(&execution.definition)
}

pub(crate) async fn admit_model_accounts(
    command: &Command,
    global: &GlobalArgs,
) -> Result<(), Failure> {
    match command {
        Command::Flow { command: FlowCommand::Run { command: FlowRunCommand::Release(_) } } => {
            return Err(Error::Validation { reason: PERSON_MUST_RELEASE.to_owned() }.into());
        }
        Command::Agent { command: AgentCommand::Run { command: RunCommand::Resume { .. } } }
        | Command::Flow { command: FlowCommand::Run { command: FlowRunCommand::Resume { .. } } }
            if global.remote.is_some() =>
        {
            let reason = ModelKeyRefusal::PersonMustResumeRemote;
            return Err(Error::ModelKeyRefused { reason }.into());
        }
        Command::Flow {
            command:
                FlowCommand::Approve(driven)
                | FlowCommand::Reject(driven)
                | FlowCommand::Stop(driven)
                | FlowCommand::Run {
                    command:
                        FlowRunCommand::Approve(driven)
                        | FlowRunCommand::Reject(driven)
                        | FlowRunCommand::Stop(driven),
                },
        } if global.remote.is_none() => admit_flow_drive(&driven.id).await?,
        Command::Agent {
            command: AgentCommand::Run { command: RunCommand::Resume { run_id, .. } },
        } => admit_run_resume(run_id).await?,
        Command::Flow {
            command: FlowCommand::Run { command: FlowRunCommand::Resume(resumed) },
        } => admit_flow_resume(&resumed.id).await?,
        Command::Agent {
            command: AgentCommand::Run { command: RunCommand::Start { request, .. } },
        } => {
            let input = parse_run_request(request, None)?.input;
            if input.selected_cli() == Some(AgentCli::Antigravity) {
                return Err(antigravity_refused().into());
            }
            if let Some(account) = input.account_pin() {
                admit_account(account)?;
            }
        }
        Command::Agent {
            command:
                AgentCommand::Run { command: RunCommand::Author { account: Some(account), .. } },
        } => admit_account(&AccountId::try_from(account.clone()).map_err(invalid_account)?)?,
        Command::Flow {
            command:
                FlowCommand::Create(file) | FlowCommand::SaveDraft(file) | FlowCommand::Import(file),
        } => {
            admit_definition(&flows::parse_draft_yaml(&flow_library::read_flow_file(&file.path)?)?)?
        }
        Command::Flow {
            command:
                FlowCommand::Edit {
                    command: FlowEditCommand::Settings { provider: Some(provider), .. },
                    ..
                },
        } => admit_provider(provider)?,
        Command::Flow {
            command:
                FlowCommand::Start(start) | FlowCommand::Run { command: FlowRunCommand::Start(start) },
        } => admit_definition(saved_definition(&start.id, start.version).await?.as_ref())?,
        _ => {}
    }
    Ok(())
}
