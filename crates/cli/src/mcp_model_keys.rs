use shared_errors::{Error, ModelKeyRefusal};
use shared_types::account_registry::AccountId;
use shared_types::flow::FlowDefinition;
use workspace_runtime::flow_library;
use workspace_runtime::flows::{self, FlowAgent};

use crate::Command;
use crate::commands::agent::{AgentCommand, RunCommand, parse_run_request};
use crate::commands::flow::{FlowCommand, FlowEditCommand, FlowRunCommand, saved_definition};
use crate::reply::Failure;

fn admit_account(account: &AccountId) -> Result<(), Error> {
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let registry = store.load_configured_account_registry()?;
    let subscription =
        registry.accounts().iter().any(|profile| &profile.id == account && !profile.paid_by_key());
    if subscription {
        Ok(())
    } else {
        Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::PersonMustChoose })
    }
}

fn admit_provider(provider: &str) -> Result<(), Error> {
    match FlowAgent::parse(provider)? {
        FlowAgent::Account(account) => admit_account(&account),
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

pub(crate) async fn admit_model_accounts(command: &Command) -> Result<(), Failure> {
    match command {
        Command::Agent {
            command: AgentCommand::Run { command: RunCommand::Start { request, .. } },
        } => {
            if let Some(account) = parse_run_request(request, None)?.input.account_pin() {
                admit_account(account)?;
            }
        }
        Command::Flow {
            command:
                FlowCommand::Create { path }
                | FlowCommand::SaveDraft { path }
                | FlowCommand::Import { path },
        } => admit_definition(&flows::parse_draft_yaml(&flow_library::read_flow_file(path)?)?)?,
        Command::Flow {
            command:
                FlowCommand::Edit {
                    command: FlowEditCommand::Settings { provider: Some(provider), .. },
                    ..
                },
        } => admit_provider(provider)?,
        Command::Flow {
            command:
                FlowCommand::Start { id, version, .. }
                | FlowCommand::Run { command: FlowRunCommand::Start { id, version, .. } },
        } => admit_definition(saved_definition(id, *version).await?.as_ref())?,
        _ => {}
    }
    Ok(())
}
