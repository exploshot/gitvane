use clap::Subcommand;
use shared_errors::Error;
use shared_types::{
    ListLocalCheckDefinitionsRequest, LocalCheckDefinition, PutLocalCheckDefinitionRequest,
    RemoveLocalCheckDefinitionRequest,
};
use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};
use workspace_runtime::local_checks;

use crate::GlobalArgs;
use crate::reply::{Failure, Output};
use crate::target::Target;

const DEFAULT_TIMEOUT_SECS: u64 = 300;
const SET_ABOUT: &str = "Create or replace a named local check";
const LIST_ABOUT: &str = "List this repository's local checks";
const REMOVE_ABOUT: &str = "Remove a named local check";
const NAME_HELP: &str = "Name of the repository-local check";
const PROGRAM_HELP: &str = "Program name available in the check guest";
const NAME_HELP: &str = "Name of the local check";
const TIMEOUT_HELP: &str = "Maximum check duration in seconds";
const ARGUMENTS_HELP: &str = "Program arguments after --";
const INVALID_TARGET: &str =
    "checks require either --repo or --remote with --grant; --daemon is unsupported";
const SET_COMMAND: &str = "checks.set";
const LIST_COMMAND: &str = "checks.list";
const REMOVE_COMMAND: &str = "checks.remove";
const SET_TEXT: &str = "Local check saved.\n";
const REMOVED_TEXT: &str = "Local check removed.\n";
const MISSING_TEXT: &str = "Local check not found.\n";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum ChecksCommand {
    #[command(about = SET_ABOUT)]
    Set {
        #[arg(value_parser = crate::parse_text, help = NAME_HELP)]
        name: String,
        #[arg(long, value_parser = crate::parse_text, help = PROGRAM_HELP)]
        program: String,
        #[arg(long, default_value_t = DEFAULT_TIMEOUT_SECS, help = TIMEOUT_HELP)]
        timeout_secs: u64,
        #[arg(last = true, help = ARGUMENTS_HELP)]
        args: Vec<String>,
    },
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(value_parser = crate::parse_text, help = NAME_HELP)]
        name: String,
    },
}

pub async fn run(command: ChecksCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.daemon.is_some()
        || global.remote.is_some() != global.grant.is_some()
        || global.remote.is_some() && global.repo.is_some()
    {
        return Err(Error::Validation { reason: INVALID_TARGET.to_owned() }.into());
    }
    let operation = match command {
        ChecksCommand::Set { name, program, timeout_secs, args } => {
            let definition = LocalCheckDefinition { name, program, args, timeout_secs };
            store::validate_local_check_definition(&definition)?;
            LocalCheckOperation::Set { definition }
        }
        ChecksCommand::List => LocalCheckOperation::List,
        ChecksCommand::Remove { name } => LocalCheckOperation::Remove { name },
    };
    let target = Target::open(global).await?;
    let result = async {
        let result = if global.remote.is_some() {
            target.local_check(operation).await?
        } else {
            let repository_path = target.repository_path()?.to_owned();
            let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
            match operation {
                LocalCheckOperation::Set { definition } => {
                    local_checks::put_local_check_definition(
                        &store,
                        PutLocalCheckDefinitionRequest { repository_path, definition },
                    )
                    .await?;
                    LocalCheckResult::Set
                }
                LocalCheckOperation::List => LocalCheckResult::List(
                    local_checks::list_local_check_definitions(
                        &store,
                        ListLocalCheckDefinitionsRequest { repository_path },
                    )
                    .await?,
                ),
                LocalCheckOperation::Remove { name } => LocalCheckResult::Remove(
                    local_checks::remove_local_check_definition(
                        &store,
                        RemoveLocalCheckDefinitionRequest { repository_path, name },
                    )
                    .await?,
                ),
            }
        };
        match result {
            LocalCheckResult::Set => Output::new(SET_COMMAND, &(), SET_TEXT.to_owned()),
            LocalCheckResult::List(definitions) => {
                let mut text = String::new();
                for definition in &definitions {
                    let value = crate::reply::to_value(definition)?;
                    text.push_str(&value.to_string());
                    text.push('\n');
                }
                Output::new(LIST_COMMAND, &definitions, text)
            }
            LocalCheckResult::Remove(removed) => Output::new(
                REMOVE_COMMAND,
                &removed,
                if removed { REMOVED_TEXT } else { MISSING_TEXT }.to_owned(),
            ),
        }
    }
    .await;
    Failure::settle(result, target.close().await)
}
