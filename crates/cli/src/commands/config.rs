use clap::Subcommand;
use serde::Serialize;

use crate::reply::{EXIT_GIT_CONFIG_UNSET, Failure, OperationResult, Output};
use crate::target::{Local, Target};

const GET_COMMAND: &str = "config.get";
const SET_COMMAND: &str = "config.set";
const UNSET_COMMAND: &str = "config.unset";
const GET_ABOUT: &str = "Print a value from the repository's config file";
const SET_ABOUT: &str = "Write a value to the repository's config file";
const UNSET_ABOUT: &str = "Remove a value from the repository's config file";
const KEY_HELP: &str = "Key such as user.name or branch.main.remote";
const VALUE_HELP: &str = "New value";
const PROGRAM_CONFIRM_HELP: &str = "Confirm setting a key that makes Git run a program";

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum ConfigCommand {
    #[command(about = GET_ABOUT)]
    Get {
        #[arg(help = KEY_HELP, value_parser = crate::parse_text)]
        key: String,
    },
    #[command(about = SET_ABOUT)]
    Set {
        #[arg(help = KEY_HELP, value_parser = crate::parse_text)]
        key: String,
        #[arg(help = VALUE_HELP, allow_hyphen_values = true)]
        value: String,
        #[arg(long, help = PROGRAM_CONFIRM_HELP)]
        yes: bool,
    },
    #[command(about = UNSET_ABOUT)]
    Unset {
        #[arg(help = KEY_HELP, value_parser = crate::parse_text)]
        key: String,
    },
}

#[derive(Serialize)]
struct Entry {
    key: String,
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

pub fn run(command: ConfigCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let repository = local.repository_path()?;
    match command {
        ConfigCommand::Get { key } => {
            let value = engine_git::local_config_value(repository, &key)?;
            let found = value.is_some();
            let text = value.iter().map(|value| format!("{value}\n")).collect();
            let source = engine_git::included_local_value_source(repository, &key)?;
            settled(GET_COMMAND, "get", Entry { key, value, source }, text, found)
        }
        ConfigCommand::Set { key, value, yes } => {
            guarded(local, || engine_git::set_local_config_value(repository, &key, &value, yes))?;
            let entry = Entry { key, value: Some(value), source: None };
            settled(SET_COMMAND, "set", entry, String::new(), true)
        }
        ConfigCommand::Unset { key } => {
            let removed =
                guarded(local, || engine_git::unset_local_config_value(repository, &key))?;
            let entry = Entry { key, value: None, source: None };
            settled(UNSET_COMMAND, "unset", entry, String::new(), removed)
        }
    }
}

fn guarded<T>(
    local: &Local,
    change: impl FnOnce() -> Result<T, shared_errors::Error>,
) -> Result<T, Failure> {
    let _guard = local.mutation_gate().try_acquire(local.admission()?)?;
    Ok(change()?)
}

fn settled(
    command: &'static str,
    operation: &'static str,
    entry: Entry,
    text: String,
    found: bool,
) -> Result<Output, Failure> {
    let output = Output::new(command, &OperationResult { operation, data: entry }, text)?;
    if found { Ok(output) } else { Ok(output.with_exit_status(EXIT_GIT_CONFIG_UNSET)) }
}
